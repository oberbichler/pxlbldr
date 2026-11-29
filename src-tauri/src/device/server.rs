//! Device backend that talks to the adb SERVER directly over its TCP socket (localhost:5037)
//! instead of spawning the `adb` CLI for every call.
//!
//! Protocol (AOSP `packages/modules/adb`: OVERVIEW.TXT, SERVICES.TXT, SYNC.TXT):
//! - Request: 4 hex ASCII digits (payload length) + payload. Reply: `OKAY`, or `FAIL` + 4 hex
//!   digits + message.
//! - `host:version`, `host:devices-l`, `host-serial:<serial>:features` answer OKAY + hex-length
//!   string.
//! - `host:transport:<serial>` switches the connection to the device; the next request on the
//!   same connection is a device service:
//!   - `shell,v2,raw:<cmd>`: shell protocol v2 packets `[id u8][len u32 LE][data]`
//!     (1 stdout, 2 stderr, 3 exit code). Same as `adb shell -T`: no pty, binary-safe,
//!     separate stdout/stderr and the exit code.
//!   - `sync:`: file transfer. `STA2`/`STAT` give mode/size/mtime, `RECV` streams `DATA`
//!     chunks (≤ 64 KiB) until `DONE` (or `FAIL` + message).
//!
//! Semantics are identical to `AdbDevice` (the CLI backend): the same device commands (see
//! `common`), the same quoting and the same error classification.
use super::adb::{parse_devices, start_server};
use super::common::{
    check_content_output, classify, is_trashed_cmd, list_media_cmd, media_thumbnail_cmd,
    parse_is_trashed, parse_media_listing, parse_stat_hash, read_head_cmd, stat_hash_cmd,
    trash_cmd, validate_media_thumb,
};
use super::{Device, DeviceError, DeviceInfo, RawMedia, RemoteFileInfo};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

pub const DEFAULT_PORT: u16 = 5037;
/// Max payload of one sync `DATA` packet.
const SYNC_DATA_MAX: usize = 64 * 1024;
/// Max remote path length the sync service accepts.
const SYNC_MAX_PATH: usize = 1024;
/// Sanity limit for one shell-protocol packet (adbd sends ≤ 256 KiB).
const SHELL_PACKET_MAX: usize = 16 << 20;

const SHELL_STDOUT: u8 = 1;
const SHELL_STDERR: u8 = 2;
const SHELL_EXIT: u8 = 3;
const SHELL_CLOSE_STDIN: u8 = 4;

/// Port of the adb server (`ANDROID_ADB_SERVER_PORT`, like the CLI; default 5037).
pub fn server_port() -> u16 {
    std::env::var("ANDROID_ADB_SERVER_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(DEFAULT_PORT)
}

/// Socket I/O error: a dropped connection (server gone, transport closed because the phone
/// was unplugged) is `Disconnected`.
fn io_err(e: std::io::Error) -> DeviceError {
    use std::io::ErrorKind::*;
    match e.kind() {
        UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe => {
            DeviceError::Disconnected
        }
        _ => DeviceError::Io(e),
    }
}

// ---------------------------------------------------------------------------------------------
// Framing
// ---------------------------------------------------------------------------------------------

/// `<4 hex digits length><payload>`.
pub(crate) fn encode_request(payload: &str) -> Result<Vec<u8>, DeviceError> {
    if payload.len() > 0xFFFF {
        return Err(DeviceError::Command(format!(
            "adb request too long ({} bytes)",
            payload.len()
        )));
    }
    let mut v = format!("{:04x}", payload.len()).into_bytes();
    v.extend_from_slice(payload.as_bytes());
    Ok(v)
}

/// A `FAIL` message from the server, classified exactly like CLI stderr
/// (`device '…' not found` / `device offline` / `no devices` ⇒ `Disconnected`).
pub(crate) fn fail_error(msg: &str) -> DeviceError {
    classify(false, b"", msg.as_bytes())
        .err()
        .unwrap_or_else(|| DeviceError::Command(msg.to_string()))
}

/// Reads `<4 hex digits length><data>`.
pub(crate) async fn read_hex_block<R: AsyncRead + Unpin>(r: &mut R) -> Result<String, DeviceError> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await.map_err(io_err)?;
    let n = std::str::from_utf8(&len)
        .ok()
        .and_then(|s| usize::from_str_radix(s, 16).ok())
        .ok_or_else(|| DeviceError::Parse(format!("bad adb length prefix: {len:?}")))?;
    let mut buf = vec![0u8; n];
    r.read_exact(&mut buf).await.map_err(io_err)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Reads `OKAY` or `FAIL<hex len><msg>`.
pub(crate) async fn read_status<R: AsyncRead + Unpin>(r: &mut R) -> Result<(), DeviceError> {
    let mut st = [0u8; 4];
    r.read_exact(&mut st).await.map_err(io_err)?;
    match &st {
        b"OKAY" => Ok(()),
        b"FAIL" => Err(fail_error(&read_hex_block(r).await?)),
        other => Err(DeviceError::Parse(format!(
            "unexpected adb server reply: {:?}",
            String::from_utf8_lossy(other)
        ))),
    }
}

/// Sends one request and waits for its status.
pub(crate) async fn request<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    payload: &str,
) -> Result<(), DeviceError> {
    s.write_all(&encode_request(payload)?)
        .await
        .map_err(io_err)?;
    read_status(s).await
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

const S_IFMT: u32 = 0o170000;
const S_IFREG: u32 = 0o100000;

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
// Connection
// ---------------------------------------------------------------------------------------------

/// Serializes `adb start-server` attempts (thumbnail requests run in parallel).
static START_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn try_connect(port: u16) -> std::io::Result<TcpStream> {
    let s = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    s.set_nodelay(true)?;
    Ok(s)
}

/// Connects to the adb server; if it is not running, starts it once with `adb start-server`
/// (when an adb binary is known). Neither server nor binary ⇒ `AdbNotFound`.
pub(crate) async fn connect(port: u16, adb: Option<&Path>) -> Result<TcpStream, DeviceError> {
    if let Ok(s) = try_connect(port).await {
        return Ok(s);
    }
    let _guard = START_LOCK.lock().await;
    // Another task may have started it meanwhile.
    if let Ok(s) = try_connect(port).await {
        return Ok(s);
    }
    let Some(adb) = adb else {
        return Err(DeviceError::AdbNotFound);
    };
    start_server(adb).await?;
    try_connect(port).await.map_err(DeviceError::Io)
}

/// One `host:` request answered with a hex-length string.
async fn host_query(port: u16, adb: Option<&Path>, req: &str) -> Result<String, DeviceError> {
    let mut s = connect(port, adb).await?;
    request(&mut s, req).await?;
    read_hex_block(&mut s).await
}

/// `host:version` (the server's protocol version, e.g. 41).
pub async fn server_version(port: u16, adb: Option<&Path>) -> Result<u32, DeviceError> {
    let v = host_query(port, adb, "host:version").await?;
    u32::from_str_radix(v.trim(), 16)
        .map_err(|_| DeviceError::Parse(format!("bad host:version reply: {v:?}")))
}

/// `host:devices-l` (same text as `adb devices -l`).
pub async fn list_devices(port: u16, adb: Option<&Path>) -> Result<Vec<DeviceInfo>, DeviceError> {
    Ok(parse_devices(
        &host_query(port, adb, "host:devices-l").await?,
    ))
}

// ---------------------------------------------------------------------------------------------
// Device
// ---------------------------------------------------------------------------------------------

/// Device backend over the adb server socket. Cheap to create; every operation uses its own
/// connection (so parallel thumbnail reads do not block each other).
#[derive(Debug)]
pub struct AdbServerDevice {
    pub serial: String,
    pub port: u16,
    /// adb binary used only to start the server if it is not running.
    pub adb: Option<PathBuf>,
    features: tokio::sync::OnceCell<Vec<String>>,
}

impl AdbServerDevice {
    pub fn new(serial: impl Into<String>, port: u16, adb: Option<PathBuf>) -> Self {
        Self {
            serial: serial.into(),
            port,
            adb,
            features: tokio::sync::OnceCell::new(),
        }
    }

    async fn has_feature(&self, name: &str) -> Result<bool, DeviceError> {
        let features = self
            .features
            .get_or_try_init(|| async {
                let req = format!("host-serial:{}:features", self.serial);
                let f = host_query(self.port, self.adb.as_deref(), &req).await?;
                Ok::<_, DeviceError>(f.split(',').map(|s| s.trim().to_string()).collect())
            })
            .await?;
        Ok(features.iter().any(|f| f == name))
    }

    /// A connection switched to this device's transport.
    async fn transport(&self) -> Result<TcpStream, DeviceError> {
        let mut s = connect(self.port, self.adb.as_deref()).await?;
        request(&mut s, &format!("host:transport:{}", self.serial)).await?;
        Ok(s)
    }

    /// Runs `cmd` like `adb shell -T <cmd>`: shell protocol v2 (separate stdout/stderr and
    /// exit code). Without `shell_v2` (old devices) falls back to `shell:`: merged output,
    /// no exit code (reported as 0).
    async fn shell_raw(&self, cmd: &str) -> Result<ShellOutput, DeviceError> {
        let v2 = self.has_feature("shell_v2").await?;
        let mut s = self.transport().await?;
        if v2 {
            request(&mut s, &format!("shell,v2,raw:{cmd}")).await?;
            // Like the CLI with stdin at EOF.
            s.write_all(&[SHELL_CLOSE_STDIN, 0, 0, 0, 0])
                .await
                .map_err(io_err)?;
            read_shell_v2(&mut s).await
        } else {
            request(&mut s, &format!("shell:{cmd}")).await?;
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

impl Device for AdbServerDevice {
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
        let v2 = self.has_feature("stat_v2").await?;
        let mut s = self.transport().await?;
        request(&mut s, "sync:").await?;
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
        let t = filetime::FileTime::from_unix_time(st.mtime, 0);
        filetime::set_file_times(local, t, t)?;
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
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
