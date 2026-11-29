//! Transport selection: the adb server socket by default, the adb CLI as fallback.
use super::{
    AdbDevice, AdbServerDevice, Device, DeviceError, DeviceInfo, RawMedia, RemoteFileInfo, adb,
    locate_adb, server,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// How the phone is reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Backend {
    /// adb server socket (`localhost:<port>`); `adb` is only used to start the server.
    Server { port: u16, adb: Option<PathBuf> },
    /// One `adb` process per call (fallback).
    Cli { adb: PathBuf },
}

impl Backend {
    /// Uses the adb server if it answers `host:version` (starting it once via
    /// `adb start-server` if needed), else the CLI. Neither server nor binary ⇒ `AdbNotFound`.
    pub async fn detect(custom_adb: Option<&Path>) -> Result<Self, DeviceError> {
        let adb = locate_adb(custom_adb).ok();
        let port = server::server_port();
        match server::server_version(port, adb.as_deref()).await {
            Ok(_) => Ok(Backend::Server { port, adb }),
            Err(_) => adb
                .map(|adb| Backend::Cli { adb })
                .ok_or(DeviceError::AdbNotFound),
        }
    }

    /// `"adb-server"` or `"adb-cli"` (shown in the UI).
    pub fn name(&self) -> &'static str {
        match self {
            Backend::Server { .. } => "adb-server",
            Backend::Cli { .. } => "adb-cli",
        }
    }

    pub async fn list_devices(&self) -> Result<Vec<DeviceInfo>, DeviceError> {
        match self {
            Backend::Server { port, adb } => server::list_devices(*port, adb.as_deref()).await,
            Backend::Cli { adb } => adb::list_devices(adb).await,
        }
    }

    pub fn device(&self, serial: &str) -> AnyDevice {
        match self {
            Backend::Server { port, adb } => {
                AnyDevice::Server(AdbServerDevice::new(serial, *port, adb.clone()))
            }
            Backend::Cli { adb } => AnyDevice::Cli(AdbDevice::new(adb.clone(), serial)),
        }
    }
}

/// A device on either transport.
#[derive(Debug)]
pub enum AnyDevice {
    Server(AdbServerDevice),
    Cli(AdbDevice),
}

macro_rules! delegate {
    ($self:ident, $d:ident => $e:expr) => {
        match $self {
            AnyDevice::Server($d) => $e,
            AnyDevice::Cli($d) => $e,
        }
    };
}

impl Device for AnyDevice {
    async fn list_media(&self) -> Result<Vec<RawMedia>, DeviceError> {
        delegate!(self, d => d.list_media().await)
    }

    async fn read_head(&self, path: &str, max: usize) -> Result<Vec<u8>, DeviceError> {
        delegate!(self, d => d.read_head(path, max).await)
    }

    async fn pull(&self, path: &str, local: &Path) -> Result<(), DeviceError> {
        delegate!(self, d => d.pull(path, local).await)
    }

    async fn pull_with(
        &self,
        path: &str,
        local: &Path,
        on_bytes: &(dyn Fn(u64) + Sync),
        cancel: &AtomicBool,
    ) -> Result<(), DeviceError> {
        delegate!(self, d => d.pull_with(path, local, on_bytes, cancel).await)
    }

    async fn stat_hash(&self, path: &str) -> Result<RemoteFileInfo, DeviceError> {
        delegate!(self, d => d.stat_hash(path).await)
    }

    async fn media_thumbnail(&self, id: u64, video: bool) -> Result<Vec<u8>, DeviceError> {
        delegate!(self, d => d.media_thumbnail(id, video).await)
    }

    async fn trash(&self, id: u64) -> Result<(), DeviceError> {
        delegate!(self, d => d.trash(id).await)
    }

    async fn is_trashed(&self, id: u64) -> Result<bool, DeviceError> {
        delegate!(self, d => d.is_trashed(id).await)
    }
}
