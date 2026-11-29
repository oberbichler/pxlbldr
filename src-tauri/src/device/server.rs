//! Device backend that talks to the adb SERVER directly over its TCP socket (localhost:5037)
//! instead of spawning the `adb` CLI for every call.
//!
//! Protocol (AOSP `packages/modules/adb`: OVERVIEW.TXT, SERVICES.TXT, SYNC.TXT):
//! - Request: 4 hex ASCII digits (payload length) + payload. Reply: `OKAY`, or `FAIL` + 4 hex
//!   digits + message.
//! - `host:version`, `host:devices-l`, `host-serial:<serial>:features` answer OKAY + hex-length
//!   string.
//! - `host:transport:<serial>` switches the connection to the device; the next request on the
//!   same connection is a device service (`shell,v2,raw:<cmd>`, `sync:`), whose bytes are
//!   handled by `service.rs` — shared with the direct USB transport.
//!
//! Semantics are identical to `AdbDevice` (the CLI backend): the same device commands (see
//! `common`), the same quoting and the same error classification.
use super::adb::{parse_devices, start_server};
use super::common::classify;
use super::service::{ServiceDevice, Transport, io_err};
use super::{DeviceError, DeviceInfo};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

pub const DEFAULT_PORT: u16 = 5037;
/// Port of the adb server (`ANDROID_ADB_SERVER_PORT`, like the CLI; default 5037).
pub fn server_port() -> u16 {
    std::env::var("ANDROID_ADB_SERVER_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(DEFAULT_PORT)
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

/// `host:version` WITHOUT starting the server: does an adb server already run on `port`?
pub async fn running_server_version(port: u16) -> Result<u32, DeviceError> {
    let mut s = try_connect(port).await.map_err(DeviceError::Io)?;
    request(&mut s, "host:version").await?;
    parse_version(&read_hex_block(&mut s).await?)
}

fn parse_version(v: &str) -> Result<u32, DeviceError> {
    u32::from_str_radix(v.trim(), 16)
        .map_err(|_| DeviceError::Parse(format!("bad host:version reply: {v:?}")))
}

/// One `host:` request answered with a hex-length string.
async fn host_query(port: u16, adb: Option<&Path>, req: &str) -> Result<String, DeviceError> {
    let mut s = connect(port, adb).await?;
    request(&mut s, req).await?;
    read_hex_block(&mut s).await
}

/// `host:version` (the server's protocol version, e.g. 41).
pub async fn server_version(port: u16, adb: Option<&Path>) -> Result<u32, DeviceError> {
    parse_version(&host_query(port, adb, "host:version").await?)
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

/// Service transport over the adb server socket. Cheap to create; every service uses its own
/// connection (so parallel thumbnail reads do not block each other).
#[derive(Debug)]
pub struct ServerTransport {
    pub serial: String,
    pub port: u16,
    /// adb binary used only to start the server if it is not running.
    pub adb: Option<PathBuf>,
    features: tokio::sync::OnceCell<Vec<String>>,
}

/// Device backend over the adb server socket.
pub type AdbServerDevice = ServiceDevice<ServerTransport>;

impl AdbServerDevice {
    pub fn new(serial: impl Into<String>, port: u16, adb: Option<PathBuf>) -> Self {
        ServiceDevice::from_transport(ServerTransport {
            serial: serial.into(),
            port,
            adb,
            features: tokio::sync::OnceCell::new(),
        })
    }
}

impl Transport for ServerTransport {
    type Stream = TcpStream;

    /// `host:transport:<serial>`, then the service request on the same connection.
    async fn open(&self, service: &str) -> Result<TcpStream, DeviceError> {
        let mut s = connect(self.port, self.adb.as_deref()).await?;
        request(&mut s, &format!("host:transport:{}", self.serial)).await?;
        request(&mut s, service).await?;
        Ok(s)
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
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
