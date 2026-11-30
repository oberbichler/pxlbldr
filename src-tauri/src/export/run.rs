//! Verified export run: pull → verify → no-clobber rename → read-back → manifest.
use super::plan::{PlannedFile, split_ext};
use crate::device::{Device, DeviceError, RemoteFileInfo};
use sha2::{Digest, Sha256};
use std::io::{ErrorKind, Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::{OnceCell, watch};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileOutcome {
    Verified {
        /// Path on the phone that was pulled and verified (trash re-hashes exactly this).
        remote_path: String,
        rel_target: PathBuf,
        sha256: String,
        size: u64,
    },
    Failed {
        reason: String,
    },
}

#[derive(Debug, Clone)]
pub struct ExportReport {
    pub export_id: String,
    pub export_dir: PathBuf,
    pub results: Vec<(u64, FileOutcome)>,
    pub cancelled: bool,
    /// True when the run stopped after `MAX_CONSECUTIVE_DISCONNECTS` lost-connection failures in
    /// a row; the files not attempted are reported as `Failed` with `CONNECTION_LOST`.
    pub connection_lost: bool,
    /// True when `manifest.jsonl` was put in place (and its directory synced) at the end.
    pub manifest_finalized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub done: usize,
    pub total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub current: String,
}

/// Results of exporting one file that passed all checks.
struct Done {
    rel_target: PathBuf,
    sha256: String,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestLine<'a> {
    item_id: u64,
    remote_path: &'a str,
    rel_target: &'a str,
    sha256: &'a str,
    size: u64,
    mtime_s: i64,
    verified_at: String,
}

const MANIFEST_PARTIAL: &str = "manifest.jsonl.partial";
const MANIFEST: &str = "manifest.jsonl";
/// How many `_N` suffixes to try when the final name already exists at rename time.
const MAX_SUFFIX: u32 = 100;
/// Failure reason for a lost adb connection (also used for files skipped after the run stops).
pub const CONNECTION_LOST: &str = "Verbindung zum Handy verloren";
/// After this many lost-connection failures in a row the run stops (no further adb calls).
pub const MAX_CONSECUTIVE_DISCONNECTS: usize = 5;
/// Failure reason of the file that was being copied when the user cancelled.
pub const CANCELLED: &str = "Abgebrochen";
/// Minimum time between two in-file byte progress events.
const BYTE_PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
/// Files exported at the same time. Per small file the phone side dominates (shell and pull
/// start-up); running several overlaps that latency. Big files are bandwidth-bound anyway.
pub const EXPORT_CONCURRENCY: usize = 4;
/// Files per `stat_hash_many` shell call (keeps the command well below adb's limits).
const HASH_BATCH: usize = 32;
/// Listed bytes per `stat_hash_many` call: a big video is hashed on its own so the small files
/// next to it do not wait for it.
const HASH_BATCH_BYTES: u64 = 256 << 20;

fn device_reason(e: &DeviceError) -> String {
    match e {
        DeviceError::Disconnected => CONNECTION_LOST.to_string(),
        DeviceError::Cancelled => CANCELLED.to_string(),
        other => format!("Kopieren fehlgeschlagen: {other}"),
    }
}

/// `sync_all` (F_FULLFSYNC on macOS) / `fsync` not supported by the filesystem (e.g. some
/// network shares answer ENOTSUP or EINVAL).
fn sync_unsupported(e: &std::io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::ENOTSUP | libc::EOPNOTSUPP | libc::EINVAL)
    )
}

/// Decision for `sync_file`: `full` is the result of `sync_all`. If the filesystem does not
/// support it, try plain `fsync`; if that is unsupported too, accept — the read-back hash
/// from the final location still proves the content. Any other error is returned.
fn sync_with_fallback(
    full: std::io::Result<()>,
    fsync: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<()> {
    match full {
        Err(e) if sync_unsupported(&e) => match fsync() {
            Err(e) if sync_unsupported(&e) => Ok(()),
            other => other,
        },
        other => other,
    }
}

/// Flush `f` to stable storage, falling back to `fsync` where F_FULLFSYNC is unsupported.
fn sync_file(f: &std::fs::File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    sync_with_fallback(f.sync_all(), || {
        // SAFETY: `f` owns a valid open file descriptor for the duration of the call.
        if unsafe { libc::fsync(f.as_raw_fd()) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    })
}

/// Test-only seam: runs right after a file was renamed into place, before the read-back.
#[cfg(test)]
mod hooks {
    use std::cell::RefCell;
    use std::path::Path;
    type Hook = Box<dyn Fn(&Path)>;
    thread_local! {
        pub static AFTER_RENAME: RefCell<Option<Hook>> = RefCell::new(None);
    }
    pub fn after_rename(p: &Path) {
        AFTER_RENAME.with(|h| {
            if let Some(f) = h.borrow().as_ref() {
                f(p)
            }
        });
    }
}

fn io_reason(e: &std::io::Error) -> String {
    format!("Kopieren fehlgeschlagen: {e}")
}

/// Removes `p` if present; a missing file is fine.
fn remove_quiet(p: &Path) {
    let _ = std::fs::remove_file(p);
}

/// Streams `path` through SHA-256 (optionally fsyncing first). Returns (size, lowercase hex).
fn hash_file(path: &Path, sync: bool) -> std::io::Result<(u64, String)> {
    let mut f = std::fs::File::open(path)?;
    if sync {
        sync_file(&f)?;
    }
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut size = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        size += n as u64;
    }
    Ok((size, hex::encode(hasher.finalize())))
}

/// Runs a device operation, giving up as soon as `cancel` is set: the future is dropped,
/// which closes its adb connection (server backend) or kills the adb process (CLI backend).
async fn until_cancelled<T>(
    cancel: &AtomicBool,
    op: impl Future<Output = Result<T, DeviceError>>,
) -> Result<T, DeviceError> {
    let watch = async {
        while !cancel.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::select! {
        biased;
        r = op => r,
        () = watch => Err(DeviceError::Cancelled),
    }
}

async fn hash_file_async(path: PathBuf, sync: bool) -> std::io::Result<(u64, String)> {
    tokio::task::spawn_blocking(move || hash_file(&path, sync))
        .await
        .map_err(std::io::Error::other)?
}

/// Serializes the final no-clobber renames of all files running at once: the fallback for
/// filesystems without RENAME_EXCL checks and renames in two steps, so two files of this
/// process must never interleave there (one could otherwise replace the other).
static RENAME_LOCK: Mutex<()> = Mutex::new(());

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Pull → verify size+sha256 → set mtime → no-clobber rename (with `_N` retry) → read back.
async fn export_one<D: Device>(
    dev: &D,
    f: &PlannedFile,
    info: &RemoteFileInfo,
    export_dir: &Path,
    on_bytes: &(dyn Fn(u64) + Sync),
    cancel: &AtomicBool,
) -> Result<Done, String> {
    let rel_dir = f.rel_target.parent().unwrap_or(Path::new(""));
    let name = f
        .rel_target
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Kopieren fehlgeschlagen: ungültiger Dateiname".to_string())?;
    let dir = export_dir.join(rel_dir);
    std::fs::create_dir_all(&dir).map_err(|e| io_reason(&e))?;
    // Item id makes the temp name unique per run; create_new guarantees we never take over
    // (and later delete) a file that is already there, e.g. a verified file named like this.
    let partial = dir.join(format!(".{name}.{}.partial", f.item_id));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
    {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            return Err("Temporäre Datei existiert bereits".to_string());
        }
        Err(e) => return Err(io_reason(&e)),
    }

    let pulled = until_cancelled(
        cancel,
        dev.pull_with(&f.remote_path, &partial, on_bytes, cancel),
    )
    .await;
    if let Err(e) = pulled {
        remove_quiet(&partial);
        return Err(device_reason(&e));
    }
    let checked = async {
        let (size, sha) = hash_file_async(partial.clone(), true)
            .await
            .map_err(|e| io_reason(&e))?;
        if size != info.size {
            return Err("Größe stimmt nicht überein".to_string());
        }
        if sha != info.sha256 {
            return Err("Prüfsumme stimmt nicht überein".to_string());
        }
        crate::fsutil::set_mtime_secs(&partial, info.mtime_s).map_err(|e| io_reason(&e))
    }
    .await;
    if let Err(reason) = checked {
        remove_quiet(&partial);
        return Err(reason);
    }

    let (stem, ext) = split_ext(name);
    let placed = {
        let _serial = lock(&RENAME_LOCK);
        let mut placed = Ok(None);
        for n in 0..=MAX_SUFFIX {
            let candidate = if n == 0 {
                name.to_string()
            } else {
                format!("{stem}_{n}{ext}")
            };
            match rename_no_clobber(&partial, &dir.join(&candidate)) {
                Ok(()) => {
                    placed = Ok(Some(candidate));
                    break;
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    placed = Err(e);
                    break;
                }
            }
        }
        placed
    };
    let final_name = match placed {
        Ok(Some(n)) => n,
        Ok(None) => {
            remove_quiet(&partial);
            return Err("Zieldatei existiert bereits".to_string());
        }
        Err(e) => {
            remove_quiet(&partial);
            return Err(io_reason(&e));
        }
    };
    let final_abs = dir.join(&final_name);
    #[cfg(test)]
    hooks::after_rename(&final_abs);

    // From here on the final file is ours; any failure removes it again.
    let verified = async {
        // Make the new directory entry durable.
        sync_dir_async(dir.clone())
            .await
            .map_err(|e| io_reason(&e))?;
        // Read back from the final location: only this proves the copy is intact.
        let (size, sha) = hash_file_async(final_abs.clone(), false)
            .await
            .map_err(|e| io_reason(&e))?;
        if size != info.size || sha != info.sha256 {
            return Err("Prüfsumme nach dem Kopieren stimmt nicht überein".to_string());
        }
        if !mtime_matches(&final_abs, info.mtime_s).map_err(|e| io_reason(&e))? {
            return Err("Zeitstempel stimmt nicht überein".to_string());
        }
        Ok(sha)
    }
    .await;
    match verified {
        Ok(sha) => Ok(Done {
            rel_target: rel_dir.join(final_name),
            sha256: sha,
        }),
        Err(reason) => {
            remove_quiet(&final_abs);
            Err(reason)
        }
    }
}

/// fsync a directory so renames/creations inside it survive a crash.
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    sync_file(&std::fs::File::open(dir)?)
}

/// `sync_dir` on a blocking thread (F_FULLFSYNC takes milliseconds; other files keep going).
async fn sync_dir_async(dir: PathBuf) -> std::io::Result<()> {
    tokio::task::spawn_blocking(move || sync_dir(&dir))
        .await
        .map_err(std::io::Error::other)?
}

/// Local mtime within ±2 s of the remote mtime (FAT/exFAT have 2 s resolution).
fn mtime_matches(p: &Path, mtime_s: i64) -> std::io::Result<bool> {
    let local = crate::fsutil::mtime_secs(&std::fs::symlink_metadata(p)?)?;
    Ok((local - mtime_s).abs() <= 2)
}

/// Appends one line for a verified file and syncs the manifest before returning. Lines of
/// files finishing at the same time are serialized by the lock (one whole line each).
async fn append_manifest(
    manifest: &Arc<Mutex<std::fs::File>>,
    f: &PlannedFile,
    done: &Done,
    info: &RemoteFileInfo,
) -> std::io::Result<()> {
    let line = ManifestLine {
        item_id: f.item_id,
        remote_path: &f.remote_path,
        rel_target: &done.rel_target.to_string_lossy(),
        sha256: &done.sha256,
        size: info.size,
        mtime_s: info.mtime_s,
        verified_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    };
    let mut buf = serde_json::to_vec(&line).map_err(std::io::Error::other)?;
    buf.push(b'\n');
    let manifest = Arc::clone(manifest);
    tokio::task::spawn_blocking(move || {
        let mut m = lock(&manifest);
        m.write_all(&buf)?;
        sync_file(&m)
    })
    .await
    .map_err(std::io::Error::other)?
}

/// Exports `files` into `export_dir`, up to `EXPORT_CONCURRENCY` files at a time. Phone
/// hashes are fetched ahead in batches (`stat_hash_many`). `on_progress` gets an event at the
/// start, after every file and — at most every 100 ms — while files are being copied
/// (`bytes_done` then includes the bytes of all running files so far). Cancelling starts no
/// further file and aborts the running copies: those files are reported `Failed`
/// (`CANCELLED`), their partials removed; files not started are not in `results`.
/// `results` are in the order of `files`.
pub async fn run_export<D: Device>(
    dev: &D,
    files: Vec<PlannedFile>,
    export_dir: &Path,
    cancel: &AtomicBool,
    on_progress: impl FnMut(Progress) + Send,
) -> ExportReport {
    run_export_with(
        dev,
        files,
        export_dir,
        cancel,
        Tuning {
            concurrency: EXPORT_CONCURRENCY,
            byte_interval: BYTE_PROGRESS_INTERVAL,
        },
        on_progress,
    )
    .await
}

/// `run_export` with an explicit number of files at a time (for speed comparisons).
#[doc(hidden)]
pub async fn run_export_concurrency<D: Device>(
    dev: &D,
    files: Vec<PlannedFile>,
    export_dir: &Path,
    cancel: &AtomicBool,
    concurrency: usize,
    on_progress: impl FnMut(Progress) + Send,
) -> ExportReport {
    run_export_with(
        dev,
        files,
        export_dir,
        cancel,
        Tuning {
            concurrency,
            byte_interval: BYTE_PROGRESS_INTERVAL,
        },
        on_progress,
    )
    .await
}

#[derive(Debug, Clone, Copy)]
struct Tuning {
    /// Files exported at the same time (at least 1).
    concurrency: usize,
    /// Minimum time between two byte progress events.
    byte_interval: Duration,
}

/// Progress bookkeeping shared by all running files (and their byte callbacks).
struct Meter<F> {
    on_progress: F,
    /// Last emitted state; `bytes_done` only ever grows.
    progress: Progress,
    /// Sum of the listed sizes of finished files.
    finished_bytes: u64,
    /// Running files: (index, bytes copied so far, capped at the listed size).
    running: Vec<(usize, u64)>,
    /// Time of the last event of any kind (byte events are throttled against it).
    last_emit: Instant,
}

impl<F: FnMut(Progress)> Meter<F> {
    fn emit(&mut self, current: &str) {
        let now = self.finished_bytes + self.running.iter().map(|r| r.1).sum::<u64>();
        let p = &mut self.progress;
        p.bytes_done = p.bytes_done.max(now).min(p.bytes_total);
        p.current = current.to_string();
        (self.on_progress)(p.clone());
        self.last_emit = Instant::now();
    }

    fn start(&mut self, i: usize) {
        self.running.push((i, 0));
    }

    fn bytes(&mut self, i: usize, n: u64, f: &PlannedFile, interval: Duration) {
        if let Some(r) = self.running.iter_mut().find(|r| r.0 == i) {
            r.1 = r.1.max(n.min(f.size));
        }
        if self.last_emit.elapsed() < interval {
            return;
        }
        self.emit(&f.remote_path);
    }

    /// File `i` is done (whatever the outcome): its full listed size counts as done.
    fn finish(&mut self, i: usize, f: &PlannedFile) {
        self.running.retain(|r| r.0 != i);
        self.finished_bytes += f.size;
        self.progress.done += 1;
        self.emit(&f.remote_path);
    }
}

/// Which file starts next, and why starting stopped.
struct Sched {
    next: usize,
    /// Lost-connection results in a row (in completion order).
    disconnects: usize,
    cancelled: bool,
    cut_off: bool,
    /// One slot per planned file; `None` = not started.
    results: Vec<Option<FileOutcome>>,
}

/// Phone hashes, fetched in batches of up to `HASH_BATCH` files / `HASH_BATCH_BYTES`.
struct Hashes {
    batches: Vec<Range<usize>>,
    /// Per batch, once fetched: per file the info, or `None` if the batch had no usable
    /// result for it (then that file asks the phone on its own).
    cells: Vec<OnceCell<Vec<Option<RemoteFileInfo>>>>,
    batch_of: Vec<usize>,
}

impl Hashes {
    fn new(files: &[PlannedFile]) -> Self {
        let mut batches = Vec::new();
        let mut start = 0;
        let mut bytes = 0u64;
        for (i, f) in files.iter().enumerate() {
            // A large file gets a batch of its own so it does not hold up small ones.
            if i > start && (i - start >= HASH_BATCH || bytes + f.size > HASH_BATCH_BYTES) {
                batches.push(start..i);
                start = i;
                bytes = 0;
            }
            bytes += f.size;
        }
        if start < files.len() {
            batches.push(start..files.len());
        }
        let mut batch_of = vec![0; files.len()];
        for (k, r) in batches.iter().enumerate() {
            batch_of[r.clone()].fill(k);
        }
        Hashes {
            cells: batches.iter().map(|_| OnceCell::new()).collect(),
            batches,
            batch_of,
        }
    }
}

struct Run<'a, D, F> {
    dev: &'a D,
    files: &'a [PlannedFile],
    export_dir: &'a Path,
    cancel: &'a AtomicBool,
    byte_interval: Duration,
    sched: Mutex<Sched>,
    meter: Mutex<Meter<F>>,
    manifest: Arc<Mutex<std::fs::File>>,
    hashes: Hashes,
    /// Index of the next file to start (lets the hash prefetch stay one batch ahead).
    started: watch::Sender<usize>,
}

impl<D: Device, F: FnMut(Progress) + Send> Run<'_, D, F> {
    /// Batch `k` of phone hashes; the first caller fetches it, others wait for that result.
    async fn batch(&self, k: usize) -> &[Option<RemoteFileInfo>] {
        self.hashes.cells[k]
            .get_or_init(|| async {
                let range = self.hashes.batches[k].clone();
                let paths: Vec<&str> = self.files[range.clone()]
                    .iter()
                    .map(|f| f.remote_path.as_str())
                    .collect();
                let mut got: Vec<Option<RemoteFileInfo>> = self
                    .dev
                    .stat_hash_many(&paths)
                    .await
                    .into_iter()
                    .map(Result::ok)
                    .collect();
                // A backend answering with the wrong count: ask per file instead.
                if got.len() != range.len() {
                    got = vec![None; range.len()];
                }
                got
            })
            .await
    }

    /// Phone size, mtime and sha256 of file `i`: from its batch, else asked on its own (a
    /// failure for one path in a batch must only fail that file, with its own reason).
    async fn info(&self, i: usize) -> Result<RemoteFileInfo, DeviceError> {
        let k = self.hashes.batch_of[i];
        let start = self.hashes.batches[k].start;
        let pre = until_cancelled(self.cancel, async {
            Ok(self.batch(k).await[i - start].clone())
        })
        .await?;
        match pre {
            Some(info) => Ok(info),
            None => {
                until_cancelled(self.cancel, self.dev.stat_hash(&self.files[i].remote_path)).await
            }
        }
    }

    /// Fetches hash batches ahead of the files being started (at most one batch ahead).
    async fn prefetch(&self) {
        let mut started = self.started.subscribe();
        for k in 0..self.hashes.batches.len() {
            let need = k
                .checked_sub(1)
                .map_or(0, |prev| self.hashes.batches[prev].start);
            if started.wait_for(|&n| n >= need).await.is_err() {
                return;
            }
            let stopped = {
                let s = lock(&self.sched);
                s.cancelled || s.cut_off
            };
            if stopped || self.cancel.load(Ordering::SeqCst) {
                return;
            }
            let _ = until_cancelled(self.cancel, async {
                self.batch(k).await;
                Ok(())
            })
            .await;
        }
    }

    async fn export_file(&self, i: usize) -> FileOutcome {
        let f = &self.files[i];
        let info = match self.info(i).await {
            Ok(info) => info,
            Err(e) => {
                return FileOutcome::Failed {
                    reason: device_reason(&e),
                };
            }
        };
        let on_bytes = |n: u64| lock(&self.meter).bytes(i, n, f, self.byte_interval);
        match export_one(self.dev, f, &info, self.export_dir, &on_bytes, self.cancel).await {
            Err(reason) => FileOutcome::Failed { reason },
            Ok(done) => match append_manifest(&self.manifest, f, &done, &info).await {
                Ok(()) => FileOutcome::Verified {
                    remote_path: f.remote_path.clone(),
                    rel_target: done.rel_target,
                    sha256: done.sha256,
                    size: info.size,
                },
                Err(e) => FileOutcome::Failed {
                    reason: format!("Manifest konnte nicht geschrieben werden: {e}"),
                },
            },
        }
    }

    /// One worker: starts the next file until there is none, the user cancelled or the
    /// connection is considered lost.
    async fn lane(&self) {
        loop {
            let i = {
                let mut s = lock(&self.sched);
                if s.next >= self.files.len() || s.cancelled || s.cut_off {
                    break;
                }
                if self.cancel.load(Ordering::SeqCst) {
                    s.cancelled = true;
                    break;
                }
                if s.disconnects >= MAX_CONSECUTIVE_DISCONNECTS {
                    // The phone is gone: do not call adb thousands more times.
                    s.cut_off = true;
                    break;
                }
                s.next += 1;
                s.next - 1
            };
            self.started.send_modify(|n| *n = (*n).max(i + 1));
            lock(&self.meter).start(i);
            let outcome = self.export_file(i).await;
            {
                let mut s = lock(&self.sched);
                match &outcome {
                    FileOutcome::Failed { reason } if reason == CONNECTION_LOST => {
                        s.disconnects += 1
                    }
                    FileOutcome::Failed { reason } if reason == CANCELLED => s.cancelled = true,
                    _ => s.disconnects = 0,
                }
                s.results[i] = Some(outcome);
            }
            lock(&self.meter).finish(i, &self.files[i]);
        }
    }
}

async fn run_export_with<D: Device>(
    dev: &D,
    files: Vec<PlannedFile>,
    export_dir: &Path,
    cancel: &AtomicBool,
    tuning: Tuning,
    on_progress: impl FnMut(Progress) + Send,
) -> ExportReport {
    let mut report = ExportReport {
        export_id: export_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        export_dir: export_dir.to_path_buf(),
        results: Vec::with_capacity(files.len()),
        cancelled: false,
        connection_lost: false,
        manifest_finalized: false,
    };
    // Total from the listed sizes, known up front so the progress bar is meaningful.
    let mut meter = Meter {
        on_progress,
        progress: Progress {
            done: 0,
            total: files.len(),
            bytes_done: 0,
            bytes_total: files.iter().map(|f| f.size).sum(),
            current: String::new(),
        },
        finished_bytes: 0,
        running: Vec::new(),
        last_emit: Instant::now(),
    };
    meter.emit("");

    let manifest_partial = export_dir.join(MANIFEST_PARTIAL);
    let manifest = match std::fs::OpenOptions::new()
        .create_new(true)
        .append(true)
        .open(&manifest_partial)
    {
        Ok(m) => m,
        Err(e) => {
            let reason = format!("Manifest konnte nicht angelegt werden: {e}");
            report.results = files
                .iter()
                .map(|f| {
                    (
                        f.item_id,
                        FileOutcome::Failed {
                            reason: reason.clone(),
                        },
                    )
                })
                .collect();
            return report;
        }
    };

    let run = Run {
        dev,
        files: &files,
        export_dir,
        cancel,
        byte_interval: tuning.byte_interval,
        sched: Mutex::new(Sched {
            next: 0,
            disconnects: 0,
            cancelled: false,
            cut_off: false,
            results: vec![None; files.len()],
        }),
        meter: Mutex::new(meter),
        manifest: Arc::new(Mutex::new(manifest)),
        hashes: Hashes::new(&files),
        started: watch::Sender::new(0),
    };
    let lanes = futures_util::future::join_all((0..tuning.concurrency.max(1)).map(|_| run.lane()));
    let prefetch = async {
        run.prefetch().await;
        std::future::pending::<()>().await
    };
    // The prefetch never finishes on its own; it is dropped once every lane is done.
    tokio::select! {
        biased;
        _ = lanes => {}
        () = prefetch => {}
    }

    let Run {
        sched,
        meter,
        manifest,
        ..
    } = run;
    let sched = sched.into_inner().unwrap_or_else(|e| e.into_inner());
    let mut meter = meter.into_inner().unwrap_or_else(|e| e.into_inner());
    // A cancel while files were still running marks the run cancelled even when those files
    // got past their copy and finished (a cancelled export is never trashed).
    report.cancelled = sched.cancelled || cancel.load(Ordering::SeqCst);
    for (f, outcome) in files.iter().zip(sched.results) {
        match outcome {
            Some(o) => report.results.push((f.item_id, o)),
            // Not started after the connection was lost: nothing of it was copied.
            None if sched.cut_off => {
                report.connection_lost = true;
                report.results.push((
                    f.item_id,
                    FileOutcome::Failed {
                        reason: CONNECTION_LOST.to_string(),
                    },
                ));
                meter.progress.done += 1;
                meter.finished_bytes += f.size;
            }
            // Not started because the user cancelled.
            None => {}
        }
    }
    if report.connection_lost {
        let current = meter.progress.current.clone();
        meter.emit(&current);
    }

    // All appends have completed (each awaited); this closes the manifest file.
    drop(manifest);
    // Every line is already synced; on failure the `.partial` stays readable and the caller
    // sees `manifest_finalized == false`.
    report.manifest_finalized = rename_no_clobber(&manifest_partial, &export_dir.join(MANIFEST))
        .and_then(|()| sync_dir(export_dir))
        .is_ok();
    report
}

/// Renames `from` to `to`, failing with `AlreadyExists` instead of replacing `to`.
pub fn rename_no_clobber(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let f = CString::new(from.as_os_str().as_bytes())?;
        let t = CString::new(to.as_os_str().as_bytes())?;
        // SAFETY: both pointers are valid NUL-terminated C strings for the duration of the call.
        let rc = unsafe { libc::renamex_np(f.as_ptr(), t.as_ptr(), libc::RENAME_EXCL) };
        if rc == 0 {
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        match e.raw_os_error() {
            // Filesystem without RENAME_EXCL support (SMB, exFAT, ...): fall back.
            Some(libc::ENOTSUP | libc::EOPNOTSUPP | libc::EINVAL) => {}
            _ => return Err(e),
        }
    }
    rename_checked(from, to)
}

/// Non-atomic fallback: refuse if anything (even a dangling symlink) is at `to`, else rename.
fn rename_checked(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(to) {
        Ok(_) => Err(std::io::Error::new(
            ErrorKind::AlreadyExists,
            format!("{} existiert bereits", to.display()),
        )),
        Err(e) if e.kind() == ErrorKind::NotFound => std::fs::rename(from, to),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::fake::{FakeDevice, media};
    use std::collections::{HashMap, HashSet};

    const MTIME: i64 = 1_732_870_000;

    fn planned(id: u64, remote: &str, rel: &str) -> PlannedFile {
        PlannedFile {
            item_id: id,
            remote_path: remote.to_string(),
            rel_target: PathBuf::from(rel),
            size: 10_000,
        }
    }

    fn bytes(n: u8) -> Vec<u8> {
        (0..10_000u32).map(|i| (i as u8).wrapping_mul(n)).collect()
    }

    /// Device with files 1..=3 at `DCIM/Camera/IMG_<i>.jpg`, plans for them.
    fn setup() -> (FakeDevice, Vec<PlannedFile>) {
        let d = FakeDevice::new();
        let mut plans = Vec::new();
        for i in 1..=3u64 {
            let remote = format!("DCIM/Camera/IMG_{i}.jpg");
            d.add(media(i, &remote), bytes(i as u8 + 1), MTIME + i as i64);
            plans.push(planned(i, &remote, &format!("2026/2026-11-29/IMG_{i}.jpg")));
        }
        (d, plans)
    }

    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else {
                out.push(p);
            }
        }
    }

    fn partials(dir: &Path) -> Vec<PathBuf> {
        let mut all = Vec::new();
        walk(dir, &mut all);
        all.into_iter()
            .filter(|p| p.to_string_lossy().ends_with(".partial"))
            .collect()
    }

    fn manifest_lines(dir: &Path) -> Vec<serde_json::Value> {
        std::fs::read_to_string(dir.join("manifest.jsonl"))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn export_dir(tmp: &tempfile::TempDir) -> PathBuf {
        let d = tmp.path().join("pxlbldr-Export 2026-11-29 14-32");
        std::fs::create_dir(&d).unwrap();
        d
    }

    async fn run(d: &FakeDevice, plans: Vec<PlannedFile>, dir: &Path) -> ExportReport {
        let cancel = AtomicBool::new(false);
        run_export(d, plans, dir, &cancel, |_| {}).await
    }

    /// One file at a time (the order-dependent scenarios of the sequential export).
    fn seq() -> Tuning {
        Tuning {
            concurrency: 1,
            byte_interval: BYTE_PROGRESS_INTERVAL,
        }
    }

    async fn run_seq(d: &FakeDevice, plans: Vec<PlannedFile>, dir: &Path) -> ExportReport {
        let cancel = AtomicBool::new(false);
        run_export_with(d, plans, dir, &cancel, seq(), |_| {}).await
    }

    /// Byte progress on every chunk.
    fn fast(concurrency: usize) -> Tuning {
        Tuning {
            concurrency,
            byte_interval: Duration::ZERO,
        }
    }

    fn mtime_of(p: &Path) -> i64 {
        crate::fsutil::mtime_secs(&std::fs::metadata(p).unwrap()).unwrap()
    }

    #[tokio::test]
    async fn happy_path_three_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let (d, plans) = setup();
        let mut progress = Vec::new();
        let cancel = AtomicBool::new(false);
        let r = run_export(&d, plans, &dir, &cancel, |p| progress.push(p)).await;

        assert_eq!(r.export_id, "pxlbldr-Export 2026-11-29 14-32");
        assert_eq!(r.export_dir, dir);
        assert!(!r.cancelled);
        assert_eq!(r.results.len(), 3);
        for (i, (id, outcome)) in r.results.iter().enumerate() {
            let n = i as u64 + 1;
            assert_eq!(*id, n);
            let want = bytes(n as u8 + 1);
            let rel = PathBuf::from(format!("2026/2026-11-29/IMG_{n}.jpg"));
            assert_eq!(
                outcome,
                &FileOutcome::Verified {
                    remote_path: format!("DCIM/Camera/IMG_{n}.jpg"),
                    rel_target: rel.clone(),
                    sha256: hex::encode(Sha256::digest(&want)),
                    size: want.len() as u64,
                }
            );
            assert_eq!(std::fs::read(dir.join(&rel)).unwrap(), want);
            assert_eq!(mtime_of(&dir.join(&rel)), MTIME + n as i64);
        }
        let mut lines = manifest_lines(&dir);
        assert_eq!(lines.len(), 3);
        // Lines are in completion order, which may differ from the plan with concurrency.
        lines.sort_by_key(|l| l["itemId"].as_u64());
        let l = &lines[0];
        assert_eq!(l["itemId"], 1);
        assert_eq!(l["remotePath"], "DCIM/Camera/IMG_1.jpg");
        assert_eq!(l["relTarget"], "2026/2026-11-29/IMG_1.jpg");
        assert_eq!(l["sha256"], hex::encode(Sha256::digest(bytes(2))));
        assert_eq!(l["size"], 10_000);
        assert_eq!(l["mtimeS"], MTIME + 1);
        let at = l["verifiedAt"].as_str().unwrap();
        assert!(chrono::DateTime::parse_from_rfc3339(at).is_ok(), "{at}");
        assert!(at.ends_with('Z'), "{at}");
        assert!(partials(&dir).is_empty());
        assert!(!dir.join("manifest.jsonl.partial").exists());
        assert!(r.manifest_finalized);

        assert_eq!(progress[0].done, 0);
        assert_eq!(progress[0].bytes_done, 0);
        assert_eq!(progress[0].total, 3);
        // Total known up front, constant during the run; done and bytes only grow.
        assert!(progress.iter().all(|p| p.bytes_total == 30_000));
        assert!(progress.windows(2).all(|w| w[0].done <= w[1].done));
        assert!(
            progress
                .windows(2)
                .all(|w| w[0].bytes_done <= w[1].bytes_done)
        );
        let mut done: Vec<usize> = progress.iter().map(|p| p.done).collect();
        done.dedup();
        assert_eq!(done, vec![0, 1, 2, 3]);
        assert!(!r.connection_lost);
        let last = progress.last().unwrap();
        assert_eq!(last.done, 3);
        assert_eq!(last.bytes_done, 30_000);
        assert_eq!(last.bytes_total, 30_000);
    }

    /// One file at a time the progress is exactly one step per file.
    #[tokio::test]
    async fn sequential_progress_steps_per_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let (d, plans) = setup();
        let mut progress = Vec::new();
        let cancel = AtomicBool::new(false);
        // No byte events (they depend on timing): only the start and one per file.
        let tuning = Tuning {
            concurrency: 1,
            byte_interval: Duration::from_secs(3600),
        };
        let r = run_export_with(&d, plans, &dir, &cancel, tuning, |p| progress.push(p)).await;
        assert!(all_verified(&r));
        assert_eq!(progress.len(), 4);
        let done: Vec<u64> = progress.iter().map(|p| p.bytes_done).collect();
        assert_eq!(done, vec![0, 10_000, 20_000, 30_000]);
        // Manifest in plan order when files run one at a time.
        let ids: Vec<u64> = manifest_lines(&dir)
            .iter()
            .map(|l| l["itemId"].as_u64().unwrap())
            .collect();
        assert_eq!(ids, vec![1, 2, 3]);
    }

    #[tokio::test]
    async fn corrupt_pull_fails_that_file_only() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let (d, plans) = setup();
        d.corrupt_pull("DCIM/Camera/IMG_2.jpg");
        let r = run(&d, plans, &dir).await;
        assert!(matches!(r.results[0].1, FileOutcome::Verified { .. }));
        assert_eq!(
            r.results[1],
            (
                2,
                FileOutcome::Failed {
                    reason: "Prüfsumme stimmt nicht überein".into()
                }
            )
        );
        assert!(matches!(r.results[2].1, FileOutcome::Verified { .. }));
        assert!(!dir.join("2026/2026-11-29/IMG_2.jpg").exists());
        assert!(partials(&dir).is_empty());
        assert_eq!(manifest_lines(&dir).len(), 2);
    }

    #[tokio::test]
    async fn disconnect_mid_export_fails_item_and_continues() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let (d, plans) = setup();
        d.fail_pull("DCIM/Camera/IMG_2.jpg");
        let r = run(&d, plans, &dir).await;
        assert_eq!(r.results.len(), 3);
        assert!(matches!(r.results[0].1, FileOutcome::Verified { .. }));
        assert_eq!(
            r.results[1].1,
            FileOutcome::Failed {
                reason: "Verbindung zum Handy verloren".into()
            }
        );
        assert!(matches!(r.results[2].1, FileOutcome::Verified { .. }));
        assert!(!dir.join("2026/2026-11-29/IMG_2.jpg").exists());
        assert!(partials(&dir).is_empty());
        assert_eq!(manifest_lines(&dir).len(), 2);
    }

    #[tokio::test]
    async fn special_characters_in_remote_path() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let d = FakeDevice::new();
        let remote = "DCIM/Camera/Oma's Geburtstag $1.jpg";
        d.add(media(9, remote), bytes(5), MTIME);
        let rel = "2026/2026-11-29/Oma's Geburtstag $1.jpg";
        let r = run(&d, vec![planned(9, remote, rel)], &dir).await;
        assert!(
            matches!(&r.results[0].1, FileOutcome::Verified { rel_target, .. } if rel_target == Path::new(rel))
        );
        assert_eq!(std::fs::read(dir.join(rel)).unwrap(), bytes(5));
        assert_eq!(manifest_lines(&dir)[0]["remotePath"], remote);
    }

    #[tokio::test]
    async fn cancel_after_first_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let (d, plans) = setup();
        let cancel = AtomicBool::new(false);
        let r = run_export_with(&d, plans, &dir, &cancel, seq(), |p| {
            if p.done == 1 {
                cancel.store(true, Ordering::SeqCst);
            }
        })
        .await;
        assert!(r.cancelled);
        assert!(r.manifest_finalized);
        assert_eq!(r.results.len(), 1);
        assert!(matches!(r.results[0].1, FileOutcome::Verified { .. }));
        assert_eq!(manifest_lines(&dir).len(), 1);
        assert!(!dir.join("manifest.jsonl.partial").exists());
        assert!(!dir.join("2026/2026-11-29/IMG_2.jpg").exists());
        assert!(partials(&dir).is_empty());
    }

    #[tokio::test]
    async fn byte_progress_within_a_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let (d, plans) = setup();
        let cancel = AtomicBool::new(false);
        let mut progress = Vec::new();
        let r = run_export_with(&d, plans, &dir, &cancel, fast(EXPORT_CONCURRENCY), |p| {
            progress.push(p)
        })
        .await;
        assert!(
            r.results
                .iter()
                .all(|(_, o)| matches!(o, FileOutcome::Verified { .. }))
        );
        let bytes: Vec<u64> = progress.iter().map(|p| p.bytes_done).collect();
        // Monotonic, and intermediate values inside the first file are reported.
        assert!(bytes.windows(2).all(|w| w[0] <= w[1]), "{bytes:?}");
        let chunk = crate::device::fake::PULL_CHUNK as u64;
        assert!(bytes.contains(&chunk), "{bytes:?}");
        assert!(bytes.contains(&(10_000 + 2 * chunk)), "{bytes:?}");
        let mid = progress.iter().find(|p| p.bytes_done == chunk).unwrap();
        assert_eq!(mid.done, 0);
        assert_eq!(mid.current, "DCIM/Camera/IMG_1.jpg");
        assert_eq!(progress.last().unwrap().bytes_done, 30_000);
    }

    #[tokio::test]
    async fn cancel_mid_file_aborts_copy_and_removes_partial() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let (d, plans) = setup();
        let cancel = AtomicBool::new(false);
        let mut progress = Vec::new();
        // Cancel while the second file is half copied (one file at a time).
        let r = run_export_with(&d, plans, &dir, &cancel, fast(1), |p| {
            if p.bytes_done >= 15_000 {
                cancel.store(true, Ordering::SeqCst);
            }
            progress.push(p);
        })
        .await;
        assert!(r.cancelled);
        assert_eq!(r.results.len(), 2);
        assert!(matches!(r.results[0].1, FileOutcome::Verified { .. }));
        assert_eq!(
            r.results[1],
            (
                2,
                FileOutcome::Failed {
                    reason: CANCELLED.to_string()
                }
            )
        );
        assert!(partials(&dir).is_empty());
        assert!(!dir.join("2026/2026-11-29/IMG_2.jpg").exists());
        assert!(!dir.join("2026/2026-11-29/IMG_3.jpg").exists());
        assert!(r.manifest_finalized);
        assert_eq!(manifest_lines(&dir).len(), 1);
        // The copy stopped right after the chunk that crossed 15 000 bytes.
        let max_mid = progress
            .iter()
            .filter(|p| p.done == 1)
            .map(|p| p.bytes_done)
            .max()
            .unwrap();
        assert_eq!(max_mid, 15_000);
        assert_eq!(progress.last().unwrap().done, 2);
    }

    /// A transport without streaming (default `pull_with`) is still interrupted on cancel.
    #[tokio::test]
    async fn cancel_interrupts_a_blocking_device_call() {
        struct Slow(FakeDevice);
        impl Device for Slow {
            async fn list_media(&self) -> Result<Vec<crate::device::RawMedia>, DeviceError> {
                self.0.list_media().await
            }
            async fn read_head(&self, p: &str, m: usize) -> Result<Vec<u8>, DeviceError> {
                self.0.read_head(p, m).await
            }
            async fn pull(&self, p: &str, l: &Path) -> Result<(), DeviceError> {
                std::fs::write(l, b"partial")?;
                tokio::time::sleep(Duration::from_secs(3600)).await;
                self.0.pull(p, l).await
            }
            async fn stat_hash(&self, p: &str) -> Result<RemoteFileInfo, DeviceError> {
                self.0.stat_hash(p).await
            }
            async fn media_thumbnail(&self, id: u64, v: bool) -> Result<Vec<u8>, DeviceError> {
                self.0.media_thumbnail(id, v).await
            }
            async fn trash(&self, id: u64) -> Result<(), DeviceError> {
                self.0.trash(id).await
            }
            async fn is_trashed(&self, id: u64) -> Result<bool, DeviceError> {
                self.0.is_trashed(id).await
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let (d, plans) = setup();
        let d = Slow(d);
        let cancel = AtomicBool::new(false);
        let r = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(run_export(&d, plans, &dir, &cancel, |_| {}), async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                cancel.store(true, Ordering::SeqCst);
            })
            .0
        })
        .await
        .expect("cancel must interrupt the pull");
        assert!(r.cancelled);
        // All three were running at once: every one is interrupted and reported.
        assert_eq!(r.results.len(), 3);
        for (_, o) in &r.results {
            assert!(matches!(o, FileOutcome::Failed { reason } if reason == CANCELLED));
        }
        assert!(partials(&dir).is_empty());
        assert_eq!(manifest_lines(&dir).len(), 0);
    }

    #[tokio::test]
    async fn existing_target_is_never_overwritten() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let (d, plans) = setup();
        let day = dir.join("2026/2026-11-29");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(day.join("IMG_1.jpg"), b"precious").unwrap();
        std::fs::write(day.join("IMG_1_1.jpg"), b"also precious").unwrap();
        let r = run(&d, plans, &dir).await;
        let want = PathBuf::from("2026/2026-11-29/IMG_1_2.jpg");
        assert!(
            matches!(&r.results[0].1, FileOutcome::Verified { rel_target, .. } if *rel_target == want),
            "{:?}",
            r.results[0]
        );
        assert_eq!(std::fs::read(day.join("IMG_1.jpg")).unwrap(), b"precious");
        assert_eq!(
            std::fs::read(day.join("IMG_1_1.jpg")).unwrap(),
            b"also precious"
        );
        assert_eq!(std::fs::read(dir.join(&want)).unwrap(), bytes(2));
        let lines = manifest_lines(&dir);
        let line = lines.iter().find(|l| l["itemId"] == 1).unwrap();
        assert_eq!(line["relTarget"], "2026/2026-11-29/IMG_1_2.jpg");
        assert!(partials(&dir).is_empty());
    }

    #[tokio::test]
    async fn missing_remote_file_fails_with_reason() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let d = FakeDevice::new();
        let r = run(
            &d,
            vec![planned(1, "DCIM/gone.jpg", "2026/x/gone.jpg")],
            &dir,
        )
        .await;
        match &r.results[0].1 {
            FileOutcome::Failed { reason } => {
                assert!(reason.starts_with("Kopieren fehlgeschlagen: "), "{reason}")
            }
            o => panic!("{o:?}"),
        }
        assert_eq!(manifest_lines(&dir).len(), 0);
    }

    #[test]
    fn rename_no_clobber_refuses_existing_target() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        std::fs::write(&a, b"new").unwrap();
        std::fs::write(&b, b"old").unwrap();
        let e = rename_no_clobber(&a, &b).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&b).unwrap(), b"old");
        assert!(a.exists());
        let c = tmp.path().join("c");
        rename_no_clobber(&a, &c).unwrap();
        assert!(!a.exists());
        assert_eq!(std::fs::read(&c).unwrap(), b"new");
    }

    #[test]
    fn fallback_rename_refuses_existing_target_and_dangling_symlink() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        std::fs::write(&a, b"new").unwrap();
        std::os::unix::fs::symlink(tmp.path().join("nowhere"), &b).unwrap();
        let e = rename_checked(&a, &b).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
        let c = tmp.path().join("c");
        rename_checked(&a, &c).unwrap();
        assert_eq!(std::fs::read(&c).unwrap(), b"new");
    }

    #[tokio::test]
    async fn file_named_like_a_partial_is_never_touched() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let d = FakeDevice::new();
        // Phone files whose literal names look like temp files of later items.
        let lit_a = "DCIM/x/.IMG_2.jpg.partial";
        let lit_b = "DCIM/x/.IMG_2.jpg.2.partial";
        d.add(media(1, lit_a), bytes(3), MTIME);
        d.add(media(3, lit_b), bytes(4), MTIME);
        d.add(media(2, "DCIM/x/IMG_2.jpg"), bytes(5), MTIME);
        let day = "2026/2026-11-29";
        let plans = vec![
            planned(1, lit_a, &format!("{day}/.IMG_2.jpg.partial")),
            planned(3, lit_b, &format!("{day}/.IMG_2.jpg.2.partial")),
            planned(2, "DCIM/x/IMG_2.jpg", &format!("{day}/IMG_2.jpg")),
        ];
        // Items 1 and 3 must be placed before item 2 starts: one file at a time.
        let r = run_seq(&d, plans, &dir).await;
        assert!(matches!(r.results[0].1, FileOutcome::Verified { .. }));
        assert!(matches!(r.results[1].1, FileOutcome::Verified { .. }));
        let a = dir.join(day).join(".IMG_2.jpg.partial");
        let b = dir.join(day).join(".IMG_2.jpg.2.partial");
        assert_eq!(std::fs::read(&a).unwrap(), bytes(3));
        assert_eq!(std::fs::read(&b).unwrap(), bytes(4));
        // Item 2's temp name is taken by a verified file: fail, never delete.
        assert_eq!(
            r.results[2].1,
            FileOutcome::Failed {
                reason: "Temporäre Datei existiert bereits".into()
            }
        );
        assert!(!dir.join(day).join("IMG_2.jpg").exists());
    }

    #[tokio::test]
    async fn existing_manifest_is_not_overwritten_and_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        std::fs::write(dir.join("manifest.jsonl"), b"old").unwrap();
        let (d, plans) = setup();
        let r = run(&d, plans, &dir).await;
        assert!(!r.manifest_finalized);
        assert_eq!(std::fs::read(dir.join("manifest.jsonl")).unwrap(), b"old");
        assert!(dir.join("manifest.jsonl.partial").exists());
    }

    #[test]
    fn mtime_check_tolerates_two_seconds_only() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("f");
        std::fs::write(&p, b"x").unwrap();
        crate::fsutil::set_mtime_secs(&p, MTIME).unwrap();
        assert!(mtime_matches(&p, MTIME).unwrap());
        assert!(mtime_matches(&p, MTIME + 2).unwrap());
        assert!(mtime_matches(&p, MTIME - 2).unwrap());
        assert!(!mtime_matches(&p, MTIME + 3).unwrap());
        assert!(!mtime_matches(&p, MTIME - 1000).unwrap());
    }

    #[tokio::test]
    async fn stops_after_five_consecutive_disconnects() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let d = FakeDevice::new();
        let mut plans = Vec::new();
        for i in 1..=8u64 {
            let remote = format!("DCIM/Camera/IMG_{i}.jpg");
            // Files 6..=8 do not exist on the fake: if adb were still asked, their reason
            // would be "Kopieren fehlgeschlagen: no such file" instead of CONNECTION_LOST.
            if i <= 5 {
                d.add(media(i, &remote), bytes(i as u8), MTIME);
                d.fail_pull(&remote);
            }
            plans.push(planned(i, &remote, &format!("2026/2026-11-29/IMG_{i}.jpg")));
        }
        let mut progress = Vec::new();
        let cancel = AtomicBool::new(false);
        let r = run_export(&d, plans, &dir, &cancel, |p| progress.push(p)).await;
        assert!(r.connection_lost);
        assert!(!r.cancelled);
        assert_eq!(r.results.len(), 8);
        for (_, o) in &r.results {
            assert_eq!(
                o,
                &FileOutcome::Failed {
                    reason: CONNECTION_LOST.into()
                }
            );
        }
        let last = progress.last().unwrap();
        assert_eq!(last.done, 8);
        assert_eq!(last.bytes_done, last.bytes_total);
        assert!(r.manifest_finalized);
        assert!(partials(&dir).is_empty());
    }

    #[tokio::test]
    async fn success_resets_disconnect_counter() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let d = FakeDevice::new();
        let mut plans = Vec::new();
        for i in 1..=9u64 {
            let remote = format!("DCIM/Camera/IMG_{i}.jpg");
            d.add(media(i, &remote), bytes(i as u8), MTIME);
            if i != 5 {
                d.fail_pull(&remote);
            }
            plans.push(planned(i, &remote, &format!("2026/2026-11-29/IMG_{i}.jpg")));
        }
        // "In a row" is in completion order; one at a time that is the plan order.
        let r = run_seq(&d, plans, &dir).await;
        assert!(!r.connection_lost);
        assert!(matches!(r.results[4].1, FileOutcome::Verified { .. }));
        assert_eq!(r.results.len(), 9);
    }

    #[tokio::test]
    async fn read_back_mismatch_removes_file_and_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let (d, plans) = setup();
        // Corrupt item 2's final file between the rename and the read-back.
        hooks::AFTER_RENAME.with(|h| {
            *h.borrow_mut() = Some(Box::new(|p: &Path| {
                if p.ends_with("IMG_2.jpg") {
                    let mut b = std::fs::read(p).unwrap();
                    b[0] ^= 0xFF;
                    std::fs::write(p, b).unwrap();
                }
            }))
        });
        let r = run(&d, plans, &dir).await;
        hooks::AFTER_RENAME.with(|h| *h.borrow_mut() = None);
        assert!(matches!(r.results[0].1, FileOutcome::Verified { .. }));
        assert_eq!(
            r.results[1].1,
            FileOutcome::Failed {
                reason: "Prüfsumme nach dem Kopieren stimmt nicht überein".into()
            }
        );
        assert!(matches!(r.results[2].1, FileOutcome::Verified { .. }));
        assert!(!dir.join("2026/2026-11-29/IMG_2.jpg").exists());
        let lines = manifest_lines(&dir);
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|l| l["itemId"] != 2));
    }

    #[test]
    fn sync_fallback_decisions() {
        use std::io::Error;
        let os = Error::from_raw_os_error;
        let called = std::cell::Cell::new(false);
        // Full sync works: fsync is not called.
        assert!(
            sync_with_fallback(Ok(()), || {
                called.set(true);
                Ok(())
            })
            .is_ok()
        );
        assert!(!called.get());
        // Real I/O error from full sync: returned, no fallback.
        let e = sync_with_fallback(Err(os(libc::EIO)), || {
            called.set(true);
            Ok(())
        })
        .unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::EIO));
        assert!(!called.get());
        for unsupported in [libc::ENOTSUP, libc::EOPNOTSUPP, libc::EINVAL] {
            // Unsupported → fsync is tried; its success counts.
            called.set(false);
            assert!(
                sync_with_fallback(Err(os(unsupported)), || {
                    called.set(true);
                    Ok(())
                })
                .is_ok()
            );
            assert!(called.get());
            // fsync unsupported too → accepted (read-back hash still verifies content).
            assert!(sync_with_fallback(Err(os(unsupported)), || Err(os(unsupported))).is_ok());
            // fsync fails for real → error.
            let e = sync_with_fallback(Err(os(unsupported)), || Err(os(libc::EIO))).unwrap_err();
            assert_eq!(e.raw_os_error(), Some(libc::EIO));
        }
    }

    #[test]
    fn run_export_future_is_send() {
        fn assert_send<T: Send>(_: T) {}
        let d = FakeDevice::new();
        let cancel = AtomicBool::new(false);
        assert_send(run_export(&d, Vec::new(), Path::new("/x"), &cancel, |_| {}));
    }

    // ---- Concurrency ----

    /// Device with `n` files (`IMG_<i>.jpg`, distinct content), plans for them; file `i` is
    /// pulled with `delay(i)` before each chunk.
    fn many(n: u64, delay: impl Fn(u64) -> Duration) -> (FakeDevice, Vec<PlannedFile>) {
        let d = FakeDevice::new();
        let mut plans = Vec::new();
        for i in 1..=n {
            let remote = format!("DCIM/Camera/IMG_{i}.jpg");
            d.add(media(i, &remote), bytes(i as u8 + 1), MTIME + i as i64);
            d.delay_pull(&remote, delay(i));
            plans.push(planned(i, &remote, &format!("2026/2026-11-29/IMG_{i}.jpg")));
        }
        (d, plans)
    }

    /// Invariants of every run: results in plan order and each planned file at most once;
    /// every `Verified` file is on disk with the phone's exact bytes and mtime and its own
    /// target; no partials; the manifest holds exactly the verified files, each once, with
    /// the same target and hash.
    async fn check_consistent(d: &FakeDevice, plans: &[PlannedFile], r: &ExportReport) {
        let dir = &r.export_dir;
        let mut plan_ids = plans.iter().map(|p| p.item_id);
        for (id, _) in &r.results {
            assert!(
                plan_ids.any(|p| p == *id),
                "results not in plan order: {r:?}"
            );
        }
        let mut verified = HashMap::new();
        let mut targets = HashSet::new();
        for (id, o) in &r.results {
            let plan = plans.iter().find(|p| p.item_id == *id).unwrap();
            if let FileOutcome::Verified {
                remote_path,
                rel_target,
                sha256,
                size,
            } = o
            {
                let phone = d.read_head(&plan.remote_path, usize::MAX).await.unwrap();
                assert_eq!(remote_path, &plan.remote_path);
                assert_eq!(std::fs::read(dir.join(rel_target)).unwrap(), phone);
                assert_eq!(*sha256, hex::encode(Sha256::digest(&phone)));
                assert_eq!(*size, phone.len() as u64);
                // (Not `stat_hash`: tests count those calls.)
                let listed = d.list_media().await.unwrap();
                let m = listed.iter().find(|m| m.path == plan.remote_path).unwrap();
                assert_eq!(mtime_of(&dir.join(rel_target)), m.modified_s);
                assert!(
                    targets.insert(rel_target.clone()),
                    "target twice: {rel_target:?}"
                );
                verified.insert(*id, (rel_target.clone(), sha256.clone()));
            }
        }
        // A failed file left no final file (unless another verified file owns that name).
        for (id, o) in &r.results {
            let plan = plans.iter().find(|p| p.item_id == *id).unwrap();
            if matches!(o, FileOutcome::Failed { .. }) {
                assert!(
                    !dir.join(&plan.rel_target).exists() || targets.contains(&plan.rel_target),
                    "failed file {id} left a final file"
                );
            }
        }
        assert!(partials(dir).is_empty(), "{:?}", partials(dir));
        assert!(r.manifest_finalized);
        let lines = manifest_lines(dir);
        assert_eq!(lines.len(), verified.len(), "{lines:?}");
        let mut seen = HashSet::new();
        for l in &lines {
            let id = l["itemId"].as_u64().unwrap();
            assert!(seen.insert(id), "manifest line twice for {id}");
            let (rel, sha) = &verified[&id];
            assert_eq!(l["relTarget"], rel.to_string_lossy().as_ref());
            assert_eq!(l["sha256"], sha.as_str());
        }
    }

    fn reason_of(r: &ExportReport, id: u64) -> &str {
        match &r.results.iter().find(|(i, _)| *i == id).unwrap().1 {
            FileOutcome::Failed { reason } => reason,
            o => panic!("{id}: {o:?}"),
        }
    }

    fn all_verified(r: &ExportReport) -> bool {
        r.results
            .iter()
            .all(|(_, o)| matches!(o, FileOutcome::Verified { .. }))
    }

    #[tokio::test]
    async fn out_of_order_completion_keeps_results_and_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        // Earlier files are slower: they finish after later ones.
        let (d, plans) = many(10, |i| Duration::from_millis(3 * (11 - i)));
        let r = run(&d, plans.clone(), &dir).await;
        let ids: Vec<u64> = r.results.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, (1..=10).collect::<Vec<_>>());
        assert!(all_verified(&r));
        check_consistent(&d, &plans, &r).await;
        let order: Vec<u64> = manifest_lines(&dir)
            .iter()
            .map(|l| l["itemId"].as_u64().unwrap())
            .collect();
        assert_ne!(order, ids, "files should have finished out of order");
        let st = d.stats();
        assert_eq!(st.max_parallel_pulls, EXPORT_CONCURRENCY);
        // All hashes in one batched call, none per file.
        assert_eq!(st.stat_hash_many, 1);
        assert_eq!(st.stat_hash, 0);
        assert!(!r.cancelled && !r.connection_lost);
    }

    #[tokio::test]
    async fn failures_among_concurrent_files_fail_only_those() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let (d, plans) = many(8, |i| Duration::from_millis(i % 3 * 4));
        d.corrupt_pull("DCIM/Camera/IMG_3.jpg");
        d.fail_stat("DCIM/Camera/IMG_5.jpg");
        d.fail_pull("DCIM/Camera/IMG_7.jpg");
        let r = run(&d, plans.clone(), &dir).await;
        assert_eq!(r.results.len(), 8);
        assert_eq!(reason_of(&r, 3), "Prüfsumme stimmt nicht überein");
        assert!(reason_of(&r, 5).starts_with("Kopieren fehlgeschlagen: "));
        assert_eq!(reason_of(&r, 7), CONNECTION_LOST);
        for (id, o) in &r.results {
            if ![3, 5, 7].contains(id) {
                assert!(matches!(o, FileOutcome::Verified { .. }), "{id}: {o:?}");
            }
        }
        for i in [3, 5, 7] {
            assert!(!dir.join(format!("2026/2026-11-29/IMG_{i}.jpg")).exists());
        }
        check_consistent(&d, &plans, &r).await;
        assert_eq!(manifest_lines(&dir).len(), 5);
        // Only the file without a batch result was asked again on its own.
        assert_eq!(d.stats().stat_hash, 1);
    }

    #[tokio::test]
    async fn phone_change_after_prefetch_fails_that_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let (d, plans) = many(6, |_| Duration::from_millis(2));
        // The phone file changes after its hash was fetched (batch prefetch) and before its
        // pull: the pulled bytes do not match the phone hash.
        let cancel = AtomicBool::new(false);
        let changed = AtomicBool::new(false);
        let r = run_export_with(&d, plans.clone(), &dir, &cancel, fast(4), |p| {
            if p.done == 1 && !changed.swap(true, Ordering::SeqCst) {
                d.modify("DCIM/Camera/IMG_6.jpg", bytes(99)[..9_000].to_vec());
                d.modify("DCIM/Camera/IMG_5.jpg", bytes(98));
            }
        })
        .await;
        assert_eq!(reason_of(&r, 6), "Größe stimmt nicht überein");
        assert_eq!(reason_of(&r, 5), "Prüfsumme stimmt nicht überein");
        assert!(!dir.join("2026/2026-11-29/IMG_5.jpg").exists());
        assert!(!dir.join("2026/2026-11-29/IMG_6.jpg").exists());
        check_consistent(&d, &plans, &r).await;
        assert_eq!(manifest_lines(&dir).len(), 4);
    }

    #[tokio::test]
    async fn broken_batch_call_falls_back_to_single_hashes() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let (d, plans) = many(5, |_| Duration::ZERO);
        d.fail_stat_many();
        let r = run(&d, plans.clone(), &dir).await;
        assert!(all_verified(&r));
        check_consistent(&d, &plans, &r).await;
        assert_eq!(d.stats().stat_hash, 5);
    }

    #[test]
    fn hash_batches_by_count_and_bytes() {
        let small = |i: u64| PlannedFile {
            size: 1 << 20,
            ..planned(i, "x", "y")
        };
        let files: Vec<PlannedFile> = (0..70).map(small).collect();
        let h = Hashes::new(&files);
        assert_eq!(h.batches, vec![0..32, 32..64, 64..70]);
        assert_eq!(h.batch_of[31], 0);
        assert_eq!(h.batch_of[32], 1);
        assert_eq!(h.batch_of[69], 2);
        // A big video gets a batch of its own; small files around it are not held up.
        let mut files: Vec<PlannedFile> = (0..6).map(small).collect();
        files[3].size = 2 << 30;
        let h = Hashes::new(&files);
        assert_eq!(h.batches, vec![0..3, 3..4, 4..6]);
        assert!(Hashes::new(&[]).batches.is_empty());
    }

    #[tokio::test]
    async fn many_files_use_one_batch_call_per_32() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let (d, plans) = many(70, |_| Duration::ZERO);
        let r = run(&d, plans.clone(), &dir).await;
        assert_eq!(r.results.len(), 70);
        assert!(all_verified(&r));
        check_consistent(&d, &plans, &r).await;
        assert_eq!(d.stats().stat_hash_many, 3);
        assert_eq!(d.stats().stat_hash, 0);
    }

    #[tokio::test]
    async fn cancel_mid_run_aborts_running_files_and_leaves_no_partials() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let (d, plans) = many(12, |_| Duration::from_millis(5));
        let cancel = AtomicBool::new(false);
        let mut progress = Vec::new();
        let r = run_export_with(&d, plans.clone(), &dir, &cancel, fast(4), |p| {
            if p.bytes_done >= 25_000 {
                cancel.store(true, Ordering::SeqCst);
            }
            progress.push(p);
        })
        .await;
        assert!(r.cancelled);
        let cancelled: Vec<u64> = r
            .results
            .iter()
            .filter(|(_, o)| matches!(o, FileOutcome::Failed { reason } if reason == CANCELLED))
            .map(|(id, _)| *id)
            .collect();
        assert!(!cancelled.is_empty(), "{r:?}");
        // Nothing started after the cancel; started files are each reported once.
        assert!(r.results.len() < 12, "{}", r.results.len());
        assert_eq!(r.results.len(), d.stats().pulls);
        for id in &cancelled {
            assert!(!dir.join(format!("2026/2026-11-29/IMG_{id}.jpg")).exists());
        }
        check_consistent(&d, &plans, &r).await;
        let last = progress.last().unwrap();
        assert_eq!(last.done, r.results.len());
        assert!(last.bytes_done <= last.bytes_total);
    }

    #[tokio::test]
    async fn disconnect_cutoff_with_concurrency() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let (d, plans) = many(20, |_| Duration::ZERO);
        for p in &plans {
            d.fail_pull(&p.remote_path);
        }
        let mut progress = Vec::new();
        let cancel = AtomicBool::new(false);
        let r = run_export(&d, plans.clone(), &dir, &cancel, |p| progress.push(p)).await;
        assert!(r.connection_lost);
        assert!(!r.cancelled);
        assert_eq!(r.results.len(), 20);
        for (_, o) in &r.results {
            assert_eq!(
                o,
                &FileOutcome::Failed {
                    reason: CONNECTION_LOST.into()
                }
            );
        }
        // Only files already running when the 5th failure in a row came in were started.
        let pulls = d.stats().pulls;
        assert!(
            (MAX_CONSECUTIVE_DISCONNECTS..MAX_CONSECUTIVE_DISCONNECTS + EXPORT_CONCURRENCY)
                .contains(&pulls),
            "{pulls}"
        );
        let last = progress.last().unwrap();
        assert_eq!(last.done, 20);
        assert_eq!(last.bytes_done, last.bytes_total);
        check_consistent(&d, &plans, &r).await;
    }

    #[tokio::test]
    async fn progress_is_monotonic_counts_running_files_and_ends_at_totals() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = export_dir(&tmp);
        let (d, plans) = many(12, |i| Duration::from_millis(i % 4 + 1));
        let paths: HashSet<String> = plans.iter().map(|p| p.remote_path.clone()).collect();
        let cancel = AtomicBool::new(false);
        let mut progress: Vec<Progress> = Vec::new();
        let r = run_export_with(&d, plans.clone(), &dir, &cancel, fast(4), |p| {
            progress.push(p)
        })
        .await;
        assert!(all_verified(&r));
        for w in progress.windows(2) {
            assert!(w[0].done <= w[1].done, "{w:?}");
            assert!(w[0].bytes_done <= w[1].bytes_done, "{w:?}");
        }
        for p in &progress {
            assert!(p.done <= p.total && p.bytes_done <= p.bytes_total, "{p:?}");
            assert_eq!((p.total, p.bytes_total), (12, 120_000));
            assert!(p.current.is_empty() || paths.contains(&p.current), "{p:?}");
        }
        // Bytes of several running files count before any file finished.
        assert!(
            progress
                .iter()
                .any(|p| p.done == 0 && p.bytes_done > 10_000),
            "{progress:?}"
        );
        let last = progress.last().unwrap();
        assert_eq!((last.done, last.bytes_done), (12, 120_000));
        check_consistent(&d, &plans, &r).await;
    }

    #[tokio::test]
    async fn concurrent_target_collisions_never_overwrite() {
        // Several orders of completion; every one must keep all files distinct and intact.
        for slow in 1..=4u64 {
            let tmp = tempfile::tempdir().unwrap();
            let dir = export_dir(&tmp);
            let day = dir.join("2026/2026-11-29");
            std::fs::create_dir_all(&day).unwrap();
            std::fs::write(day.join("IMG.jpg"), b"precious").unwrap();
            let d = FakeDevice::new();
            let mut plans = Vec::new();
            // 1 wants IMG.jpg (taken) → IMG_1.jpg, which is 2's own target, and so on.
            let targets = ["IMG.jpg", "IMG_1.jpg", "IMG_2.jpg", "IMG_1_1.jpg"];
            for (i, rel) in (1u64..).zip(targets) {
                let remote = format!("DCIM/a/{i}.jpg");
                d.add(media(i, &remote), bytes(i as u8 + 10), MTIME);
                let ms = if i == slow { 6 } else { 1 };
                d.delay_pull(&remote, Duration::from_millis(ms));
                plans.push(planned(i, &remote, &format!("2026/2026-11-29/{rel}")));
            }
            let r = run(&d, plans.clone(), &dir).await;
            assert_eq!(std::fs::read(day.join("IMG.jpg")).unwrap(), b"precious");
            assert!(all_verified(&r), "{r:?}");
            check_consistent(&d, &plans, &r).await;
            assert_eq!(std::fs::read_dir(&day).unwrap().count(), 5);
        }
    }
}
