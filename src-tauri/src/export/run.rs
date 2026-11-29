//! Verified export run: pull → verify → no-clobber rename → read-back → manifest.
use super::plan::{PlannedFile, split_ext};
use crate::device::{Device, DeviceError, RemoteFileInfo};
use filetime::FileTime;
use sha2::{Digest, Sha256};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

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
        filetime::set_file_mtime(&partial, FileTime::from_unix_time(info.mtime_s, 0))
            .map_err(|e| io_reason(&e))
    }
    .await;
    if let Err(reason) = checked {
        remove_quiet(&partial);
        return Err(reason);
    }

    let (stem, ext) = split_ext(name);
    let mut placed = None;
    for n in 0..=MAX_SUFFIX {
        let candidate = if n == 0 {
            name.to_string()
        } else {
            format!("{stem}_{n}{ext}")
        };
        match rename_no_clobber(&partial, &dir.join(&candidate)) {
            Ok(()) => {
                placed = Some(candidate);
                break;
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => {
                remove_quiet(&partial);
                return Err(io_reason(&e));
            }
        }
    }
    let Some(final_name) = placed else {
        remove_quiet(&partial);
        return Err("Zieldatei existiert bereits".to_string());
    };
    let final_abs = dir.join(&final_name);
    #[cfg(test)]
    hooks::after_rename(&final_abs);

    // From here on the final file is ours; any failure removes it again.
    let verified = async {
        // Make the new directory entry durable.
        sync_dir(&dir).map_err(|e| io_reason(&e))?;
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

/// Local mtime within ±2 s of the remote mtime (FAT/exFAT have 2 s resolution).
fn mtime_matches(p: &Path, mtime_s: i64) -> std::io::Result<bool> {
    let local = FileTime::from_last_modification_time(&std::fs::symlink_metadata(p)?);
    Ok((local.unix_seconds() - mtime_s).abs() <= 2)
}

fn append_manifest(
    manifest: &mut std::fs::File,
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
    manifest.write_all(&buf)?;
    sync_file(manifest)
}

/// Exports `files` into `export_dir`. `on_progress` gets an event at the start, after every
/// file and — at most every 100 ms — while a file is being copied (`bytes_done` then
/// includes the bytes of the current file so far). Cancelling stops before the next file, or
/// aborts the current copy: that file is reported `Failed` (`CANCELLED`), its partial removed.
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
        BYTE_PROGRESS_INTERVAL,
        on_progress,
    )
    .await
}

async fn run_export_with<D: Device>(
    dev: &D,
    files: Vec<PlannedFile>,
    export_dir: &Path,
    cancel: &AtomicBool,
    byte_interval: Duration,
    on_progress: impl FnMut(Progress) + Send,
) -> ExportReport {
    // Shared with the in-file byte callback (which must be `Fn + Sync`).
    let on_progress = Mutex::new(on_progress);
    let emit = |p: Progress| (on_progress.lock().unwrap_or_else(|e| e.into_inner()))(p);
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
    let mut progress = Progress {
        done: 0,
        total: files.len(),
        bytes_done: 0,
        bytes_total: files.iter().map(|f| f.size).sum(),
        current: String::new(),
    };
    emit(progress.clone());

    let manifest_partial = export_dir.join(MANIFEST_PARTIAL);
    let mut manifest = match std::fs::OpenOptions::new()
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

    let mut disconnects = 0usize;
    for f in &files {
        if cancel.load(Ordering::SeqCst) {
            report.cancelled = true;
            break;
        }
        if disconnects >= MAX_CONSECUTIVE_DISCONNECTS {
            // The phone is gone: do not call adb thousands more times. Every file not
            // attempted is reported as failed (nothing of it was copied).
            report.connection_lost = true;
            report.results.push((
                f.item_id,
                FileOutcome::Failed {
                    reason: CONNECTION_LOST.to_string(),
                },
            ));
            progress.done += 1;
            progress.bytes_done += f.size;
            continue;
        }
        let base = progress.bytes_done;
        let last_emit = Mutex::new(Instant::now());
        let on_bytes = |n: u64| {
            {
                let mut last = last_emit.lock().unwrap_or_else(|e| e.into_inner());
                if last.elapsed() < byte_interval {
                    return;
                }
                *last = Instant::now();
            }
            emit(Progress {
                bytes_done: base + n.min(f.size),
                current: f.remote_path.clone(),
                ..progress.clone()
            });
        };
        let outcome = match until_cancelled(cancel, dev.stat_hash(&f.remote_path)).await {
            Err(e) => FileOutcome::Failed {
                reason: device_reason(&e),
            },
            Ok(info) => match export_one(dev, f, &info, export_dir, &on_bytes, cancel).await {
                Err(reason) => FileOutcome::Failed { reason },
                Ok(done) => match append_manifest(&mut manifest, f, &done, &info) {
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
            },
        };
        let aborted = matches!(&outcome, FileOutcome::Failed { reason } if reason == CANCELLED);
        match &outcome {
            FileOutcome::Failed { reason } if reason == CONNECTION_LOST => disconnects += 1,
            _ => disconnects = 0,
        }
        report.results.push((f.item_id, outcome));
        progress.done += 1;
        progress.bytes_done += f.size;
        progress.current = f.remote_path.clone();
        emit(progress.clone());
        if aborted {
            report.cancelled = true;
            break;
        }
    }
    if report.connection_lost {
        emit(progress.clone());
    }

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

    fn mtime_of(p: &Path) -> i64 {
        filetime::FileTime::from_last_modification_time(&std::fs::metadata(p).unwrap())
            .unix_seconds()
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
        let lines = manifest_lines(&dir);
        assert_eq!(lines.len(), 3);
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

        assert_eq!(progress.len(), 4);
        assert_eq!(progress[0].done, 0);
        assert_eq!(progress[0].total, 3);
        // Total known up front, constant during the run; done grows per file.
        assert!(progress.iter().all(|p| p.bytes_total == 30_000));
        let done: Vec<u64> = progress.iter().map(|p| p.bytes_done).collect();
        assert_eq!(done, vec![0, 10_000, 20_000, 30_000]);
        assert!(!r.connection_lost);
        let last = progress.last().unwrap();
        assert_eq!(last.done, 3);
        assert_eq!(last.bytes_done, 30_000);
        assert_eq!(last.bytes_total, 30_000);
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
        let r = run_export(&d, plans, &dir, &cancel, |p| {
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
        let r = run_export_with(&d, plans, &dir, &cancel, Duration::ZERO, |p| {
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
        // Cancel while the second file is half copied.
        let r = run_export_with(&d, plans, &dir, &cancel, Duration::ZERO, |p| {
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
        assert_eq!(r.results.len(), 1);
        assert!(matches!(&r.results[0].1, FileOutcome::Failed { reason } if reason == CANCELLED));
        assert!(partials(&dir).is_empty());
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
        assert_eq!(
            manifest_lines(&dir)[0]["relTarget"],
            "2026/2026-11-29/IMG_1_2.jpg"
        );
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
        let r = run(&d, plans, &dir).await;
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
        filetime::set_file_mtime(&p, filetime::FileTime::from_unix_time(MTIME, 0)).unwrap();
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
        let r = run(&d, plans, &dir).await;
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
}
