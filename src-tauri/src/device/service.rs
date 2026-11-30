//! Device services shared by every transport that can open adb service streams: the adb
//! SERVER socket (`server.rs`, one TCP connection per service after `host:transport:<serial>`)
//! and direct USB (`usb/`, one multiplexed OPEN/WRTE/CLSE stream per service).
//!
//! Everything above "open a byte stream to service X" lives here exactly once:
//! - `shell,v2,raw:<cmd>`: shell protocol v2 packets `[id u8][len u32 LE][data]`
//!   (1 stdout, 2 stderr, 3 exit code). Same as `adb shell -T`: no pty, binary-safe,
//!   separate stdout/stderr and the exit code. Without `shell_v2`: `shell:<cmd>`.
//! - `sync:`: file transfer. `STA2`/`STAT` give mode/size/mtime, `RECV` streams `DATA`
//!   chunks (≤ 64 KiB) until `DONE` (or `FAIL` + message).
//!
//! The device commands, quoting and error classification come from `common`, so every
//! transport behaves identically to the adb CLI backend (`AdbDevice`).
use super::common::{
    STORAGE_CMD, TRASH_PARALLEL, check_content_output, classify, is_trashed_cmd, list_media_cmd,
    media_thumbnail_cmd, parse_df, parse_is_trashed, parse_media_listing, parse_remaining,
    parse_stat_hash, parse_stat_hash_many, read_head_cmd, remaining_cmd, stat_hash_cmd,
    stat_hash_many_cmd, trash_cmd, validate_media_thumb,
};
use super::{Device, DeviceError, RawMedia, RemoteFileInfo, StorageInfo};
use futures_util::{StreamExt, stream};
use std::collections::HashSet;
use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Max payload of one sync `DATA` packet.
pub(crate) const SYNC_DATA_MAX: usize = 64 * 1024;
/// Max remote path length the sync service accepts.
const SYNC_MAX_PATH: usize = 1024;
/// Sanity limit for one shell-protocol packet (adbd sends ≤ 256 KiB).
const SHELL_PACKET_MAX: usize = 16 << 20;

const SHELL_STDOUT: u8 = 1;
const SHELL_STDERR: u8 = 2;
const SHELL_EXIT: u8 = 3;
pub(crate) const SHELL_CLOSE_STDIN: u8 = 4;

/// Stream I/O error: a dropped connection (server gone, transport closed because the phone
/// was unplugged) is `Disconnected`.
pub(crate) fn io_err(e: std::io::Error) -> DeviceError {
    use std::io::ErrorKind::*;
    match e.kind() {
        UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe => {
            DeviceError::Disconnected
        }
        _ => DeviceError::Io(e),
    }
}

/// Something that can open adb service streams on ONE device.
pub trait Transport: Send + Sync {
    type Stream: AsyncRead + AsyncWrite + Unpin + Send;

    /// Opens `service` (e.g. `shell,v2,raw:ls`, `sync:`) and returns its byte stream once the
    /// device accepted it.
    fn open(&self, service: &str)
    -> impl Future<Output = Result<Self::Stream, DeviceError>> + Send;

    /// Whether the device advertises adb feature `name` (`shell_v2`, `stat_v2`, …).
    fn has_feature(&self, name: &str) -> impl Future<Output = Result<bool, DeviceError>> + Send;
}

/// Output of one shell-protocol-v2 session. `exit` is `None` when the stream ended without
/// an exit packet (connection lost).
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ShellOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit: Option<u8>,
}

/// Fills `buf` completely; `Ok(false)` if the stream ended before the first byte.
async fn read_exact_or_eof<R: AsyncRead + Unpin>(
    r: &mut R,
    buf: &mut [u8],
) -> Result<bool, DeviceError> {
    let mut got = 0;
    while got < buf.len() {
        let n = r.read(&mut buf[got..]).await.map_err(io_err)?;
        if n == 0 {
            return if got == 0 {
                Ok(false)
            } else {
                Err(DeviceError::Disconnected)
            };
        }
        got += n;
    }
    Ok(true)
}

/// Demultiplexes shell protocol v2 packets until the exit packet (or EOF).
pub(crate) async fn read_shell_v2<R: AsyncRead + Unpin>(
    r: &mut R,
) -> Result<ShellOutput, DeviceError> {
    let mut out = ShellOutput::default();
    let mut hdr = [0u8; 5];
    loop {
        if !read_exact_or_eof(r, &mut hdr).await? {
            return Ok(out);
        }
        let len = u32::from_le_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]) as usize;
        if len > SHELL_PACKET_MAX {
            return Err(DeviceError::Parse(format!("shell packet too large: {len}")));
        }
        let mut data = vec![0u8; len];
        r.read_exact(&mut data).await.map_err(io_err)?;
        match hdr[0] {
            SHELL_STDOUT => out.stdout.extend_from_slice(&data),
            SHELL_STDERR => out.stderr.extend_from_slice(&data),
            SHELL_EXIT => {
                out.exit = Some(data.first().copied().unwrap_or(0));
                return Ok(out);
            }
            _ => {} // window size etc.: not sent by adbd for raw sessions
        }
    }
}

/// `<id><u32 LE len><data>`.
pub(crate) fn sync_packet(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(8 + data.len());
    v.extend_from_slice(id);
    v.extend_from_slice(&(data.len() as u32).to_le_bytes());
    v.extend_from_slice(data);
    v
}

/// Remote file attributes from `STAT` / `STA2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SyncStat {
    pub mode: u32,
    pub size: u64,
    pub mtime: i64,
}

pub(crate) const S_IFMT: u32 = 0o170000;
pub(crate) const S_IFREG: u32 = 0o100000;

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("4 bytes"))
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().expect("8 bytes"))
}

async fn read_sync_fail<R: AsyncRead + Unpin>(r: &mut R, len: u32) -> DeviceError {
    let mut msg = vec![0u8; (len as usize).min(SYNC_DATA_MAX)];
    match r.read_exact(&mut msg).await {
        Ok(_) => DeviceError::Command(String::from_utf8_lossy(&msg).trim().to_string()),
        Err(e) => io_err(e),
    }
}

/// `STA2` (with the `stat_v2` feature: 64-bit size) or `STAT`. A missing file is a
/// `Command` error with the CLI's wording.
pub(crate) async fn sync_stat<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    path: &str,
    v2: bool,
) -> Result<SyncStat, DeviceError> {
    let id: &[u8; 4] = if v2 { b"STA2" } else { b"STAT" };
    s.write_all(&sync_packet(id, path.as_bytes()))
        .await
        .map_err(io_err)?;
    let mut hdr = [0u8; 8];
    s.read_exact(&mut hdr).await.map_err(io_err)?;
    if &hdr[..4] == b"FAIL" {
        return Err(read_sync_fail(s, u32_at(&hdr, 4)).await);
    }
    if &hdr[..4] != id {
        return Err(DeviceError::Parse(format!(
            "unexpected sync stat reply: {:?}",
            String::from_utf8_lossy(&hdr[..4])
        )));
    }
    // Same wording as `adb pull` ("adb: error: failed to stat remote object …").
    let missing = || {
        DeviceError::Command(format!(
            "failed to stat remote object '{path}': No such file or directory"
        ))
    };
    if v2 {
        // id, error u32, dev u64, ino u64, mode u32, nlink u32, uid u32, gid u32, size u64,
        // atime i64, mtime i64, ctime i64 (72 bytes in total).
        let mut rest = [0u8; 64];
        s.read_exact(&mut rest).await.map_err(io_err)?;
        let mut b = hdr.to_vec();
        b.extend_from_slice(&rest);
        match u32_at(&b, 4) {
            0 => {}
            2 => return Err(missing()), // ENOENT
            errno => {
                return Err(DeviceError::Command(format!(
                    "failed to stat remote object '{path}': errno {errno}"
                )));
            }
        }
        Ok(SyncStat {
            mode: u32_at(&b, 24),
            size: u64_at(&b, 40),
            mtime: u64_at(&b, 56) as i64,
        })
    } else {
        // id, mode u32, size u32, mtime u32 (16 bytes); all zero ⇒ does not exist.
        let mut rest = [0u8; 8];
        s.read_exact(&mut rest).await.map_err(io_err)?;
        let (mode, size, mtime) = (u32_at(&hdr, 4), u32_at(&rest, 0), u32_at(&rest, 4));
        if mode == 0 && size == 0 && mtime == 0 {
            return Err(missing());
        }
        Ok(SyncStat {
            mode,
            size: size.into(),
            mtime: mtime.into(),
        })
    }
}

/// Reads the reply to a `RECV` request into `out`: `DATA` chunks until `DONE`. Reports the
/// running byte count after every chunk and stops with `Cancelled` as soon as `cancel` is set.
pub(crate) async fn sync_recv<S: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    s: &mut S,
    out: &mut W,
    on_bytes: &(dyn Fn(u64) + Sync),
    cancel: &AtomicBool,
) -> Result<u64, DeviceError> {
    let mut total = 0u64;
    let mut buf = vec![0u8; SYNC_DATA_MAX];
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(DeviceError::Cancelled);
        }
        let mut hdr = [0u8; 8];
        s.read_exact(&mut hdr).await.map_err(io_err)?;
        let len = u32_at(&hdr, 4);
        match &hdr[..4] {
            b"DATA" => {
                let len = len as usize;
                if len > SYNC_DATA_MAX {
                    return Err(DeviceError::Parse(format!("sync DATA too large: {len}")));
                }
                s.read_exact(&mut buf[..len]).await.map_err(io_err)?;
                out.write_all(&buf[..len]).await?;
                total += len as u64;
                on_bytes(total);
            }
            b"DONE" => return Ok(total),
            b"FAIL" => return Err(read_sync_fail(s, len).await),
            other => {
                return Err(DeviceError::Parse(format!(
                    "unexpected sync reply: {:?}",
                    String::from_utf8_lossy(other)
                )));
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Device on top of a transport
// ---------------------------------------------------------------------------------------------

/// `Device` implemented once over any service transport.
#[derive(Debug)]
pub struct ServiceDevice<T> {
    pub(crate) t: T,
}

impl<T: Transport> ServiceDevice<T> {
    pub fn from_transport(t: T) -> Self {
        Self { t }
    }

    pub fn transport(&self) -> &T {
        &self.t
    }

    /// Runs `cmd` like `adb shell -T <cmd>`: shell protocol v2 (separate stdout/stderr and
    /// exit code). Without `shell_v2` (old devices) falls back to `shell:`: merged output,
    /// no exit code (reported as 0).
    async fn shell_raw(&self, cmd: &str) -> Result<ShellOutput, DeviceError> {
        let v2 = self.t.has_feature("shell_v2").await?;
        if v2 {
            let mut s = self.t.open(&format!("shell,v2,raw:{cmd}")).await?;
            // Like the CLI with stdin at EOF.
            s.write_all(&[SHELL_CLOSE_STDIN, 0, 0, 0, 0])
                .await
                .map_err(io_err)?;
            read_shell_v2(&mut s).await
        } else {
            let mut s = self.t.open(&format!("shell:{cmd}")).await?;
            let mut stdout = Vec::new();
            s.read_to_end(&mut stdout).await.map_err(io_err)?;
            Ok(ShellOutput {
                stdout,
                stderr: Vec::new(),
                exit: Some(0),
            })
        }
    }

    /// `adb shell` semantics: classified by exit code and stderr. A session without exit
    /// packet means the transport went away.
    async fn run(&self, cmd: &str) -> Result<(Vec<u8>, Vec<u8>), DeviceError> {
        let o = self.shell_raw(cmd).await?;
        let exit = o.exit.ok_or(DeviceError::Disconnected)?;
        classify(exit == 0, &o.stdout, &o.stderr)?;
        Ok((o.stdout, o.stderr))
    }

    async fn shell(&self, cmd: &str) -> Result<(String, String), DeviceError> {
        let (out, err) = self.run(cmd).await?;
        Ok((
            String::from_utf8_lossy(&out).into_owned(),
            String::from_utf8_lossy(&err).into_owned(),
        ))
    }

    /// `content` exits 0 even on failure (usage text on stdout, exceptions on stderr).
    pub(crate) async fn content(&self, cmd: &str) -> Result<String, DeviceError> {
        let (out, err) = self.shell(cmd).await?;
        check_content_output(&out, &err)?;
        Ok(out)
    }
}

impl<T: Transport> Device for ServiceDevice<T> {
    async fn list_media(&self) -> Result<Vec<RawMedia>, DeviceError> {
        parse_media_listing(&self.content(&list_media_cmd()).await?)
    }

    async fn read_head(&self, path: &str, max: usize) -> Result<Vec<u8>, DeviceError> {
        Ok(self.run(&read_head_cmd(path, max)).await?.0)
    }

    async fn pull(&self, path: &str, local: &Path) -> Result<(), DeviceError> {
        self.pull_with(path, local, &|_| {}, &AtomicBool::new(false))
            .await
    }

    /// `adb pull -a` over the sync service: stat (size/mtime), stream `RECV` into `local`
    /// (truncated), then set atime+mtime to the remote mtime.
    async fn pull_with(
        &self,
        path: &str,
        local: &Path,
        on_bytes: &(dyn Fn(u64) + Sync),
        cancel: &AtomicBool,
    ) -> Result<(), DeviceError> {
        if cancel.load(Ordering::SeqCst) {
            return Err(DeviceError::Cancelled);
        }
        if path.len() > SYNC_MAX_PATH {
            return Err(DeviceError::Command(format!(
                "remote path too long: {path}"
            )));
        }
        let v2 = self.t.has_feature("stat_v2").await?;
        let mut s = self.t.open("sync:").await?;
        let st = sync_stat(&mut s, path, v2).await?;
        if st.mode & S_IFMT != S_IFREG {
            return Err(DeviceError::Command(format!(
                "remote object '{path}' is not a regular file"
            )));
        }
        let file = tokio::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(local)
            .await?;
        let mut w = tokio::io::BufWriter::with_capacity(1 << 20, file);
        s.write_all(&sync_packet(b"RECV", path.as_bytes()))
            .await
            .map_err(io_err)?;
        sync_recv(&mut s, &mut w, on_bytes, cancel).await?;
        w.flush().await?;
        let mut file = w.into_inner();
        file.flush().await?;
        drop(file);
        let _ = s.write_all(&sync_packet(b"QUIT", b"")).await;
        crate::fsutil::set_mtime_secs(local, st.mtime)?;
        Ok(())
    }

    async fn stat_hash(&self, path: &str) -> Result<RemoteFileInfo, DeviceError> {
        parse_stat_hash(&self.shell(&stat_hash_cmd(path)).await?.0)
    }

    async fn media_thumbnail(&self, id: u64, video: bool) -> Result<Vec<u8>, DeviceError> {
        // Like `adb exec-out`: the exit code is ignored (`content read` exits 0 even for
        // unknown ids) and the provider's error text (on stderr here, merged into stdout by
        // exec-out) becomes the error message.
        let o = self.shell_raw(&media_thumbnail_cmd(id, video)).await?;
        if o.exit.is_none() {
            return Err(DeviceError::Disconnected);
        }
        let mut out = o.stdout;
        if !out.starts_with(&[0xFF, 0xD8, 0xFF]) {
            out.extend_from_slice(&o.stderr);
        }
        validate_media_thumb(out)
    }

    /// The ONLY write the app ever issues to the phone (moves to recoverable trash).
    async fn trash(&self, id: u64) -> Result<(), DeviceError> {
        self.content(&trash_cmd(id)).await.map(|_| ())
    }

    /// Trashed rows are hidden from shell queries, so "no row" means trashed (or gone).
    async fn is_trashed(&self, id: u64) -> Result<bool, DeviceError> {
        parse_is_trashed(&self.content(&is_trashed_cmd(id)).await?)
    }
    async fn stat_hash_many(&self, paths: &[&str]) -> Vec<Result<RemoteFileInfo, DeviceError>> {
        if paths.is_empty() {
            return Vec::new();
        }
        match self.shell(&stat_hash_many_cmd(paths)).await {
            Ok((out, _)) => parse_stat_hash_many(&out, paths.len()),
            Err(e) => {
                let msg = e.to_string();
                let first = Err(e);
                std::iter::once(first)
                    .chain((1..paths.len()).map(|_| Err(DeviceError::Command(msg.clone()))))
                    .collect()
            }
        }
    }

    /// `trash` for many ids, `TRASH_PARALLEL` at a time (still the only kind of write).
    async fn trash_many(&self, ids: &[u64]) -> Result<(), DeviceError> {
        // One update per id (bulk updates are refused), several at a time.
        let results: Vec<Result<(), DeviceError>> = stream::iter(ids.to_vec())
            .map(|id| self.trash(id))
            .buffer_unordered(TRASH_PARALLEL)
            .collect()
            .await;
        results.into_iter().find(Result::is_err).unwrap_or(Ok(()))
    }

    async fn storage(&self) -> Result<StorageInfo, DeviceError> {
        parse_df(&self.shell(STORAGE_CMD).await?.0)
    }

    async fn remaining(&self, ids: &[u64]) -> Result<HashSet<u64>, DeviceError> {
        match remaining_cmd(ids) {
            Some(cmd) => parse_remaining(&self.content(&cmd).await?),
            None => Ok(HashSet::new()),
        }
    }
}
