//! Transport selection:
//! 1. an adb server that is ALREADY running (it owns the phone's USB interface; we never stop
//!    it) — unless this process itself holds a USB connection (then the interface is ours);
//! 2. otherwise direct USB (`usb/`, works without any adb installed);
//! 3. only if USB is unusable (enumeration fails, or a phone's adb interface is held by
//!    someone else): start the adb server via the `adb` binary, else the adb CLI, else
//!    `AdbNotFound`.
use super::{
    AdbDevice, AdbServerDevice, Device, DeviceError, DeviceInfo, RawMedia, RemoteFileInfo,
    UsbDevice, adb, locate_adb, server, usb,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// How the phone is reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Backend {
    /// adb server socket (`localhost:<port>`); `adb` is only used to start the server.
    Server { port: u16, adb: Option<PathBuf> },
    /// adb protocol directly over USB (no adb needed).
    Usb,
    /// One `adb` process per call (fallback).
    Cli { adb: PathBuf },
}

impl Backend {
    /// See the module docs for the order. Never starts the adb server while direct USB works.
    pub async fn detect(custom_adb: Option<&Path>) -> Result<Self, DeviceError> {
        let port = server::server_port();
        let hub = usb::hub();
        if !hub.has_connections() && server::running_server_version(port).await.is_ok() {
            return Ok(Backend::Server {
                port,
                adb: locate_adb(custom_adb).ok(),
            });
        }
        let usb_ok = usb::scan().await.is_ok();
        if usb_ok && !hub.any_busy() {
            return Ok(Backend::Usb);
        }
        match locate_adb(custom_adb).ok() {
            Some(adb) => match server::server_version(port, Some(&adb)).await {
                Ok(_) => Ok(Backend::Server {
                    port,
                    adb: Some(adb),
                }),
                Err(_) => Ok(Backend::Cli { adb }),
            },
            // The busy phone is listed as `offline`; nothing better is available.
            None if usb_ok => Ok(Backend::Usb),
            None => Err(DeviceError::AdbNotFound),
        }
    }

    /// `"adb-server"`, `"usb"` or `"adb-cli"` (shown in the UI).
    pub fn name(&self) -> &'static str {
        match self {
            Backend::Server { .. } => "adb-server",
            Backend::Usb => "usb",
            Backend::Cli { .. } => "adb-cli",
        }
    }

    pub async fn list_devices(&self) -> Result<Vec<DeviceInfo>, DeviceError> {
        match self {
            Backend::Server { port, adb } => server::list_devices(*port, adb.as_deref()).await,
            Backend::Usb => usb::hub().list_devices().await,
            Backend::Cli { adb } => adb::list_devices(adb).await,
        }
    }

    pub fn device(&self, serial: &str) -> AnyDevice {
        match self {
            Backend::Server { port, adb } => {
                AnyDevice::Server(AdbServerDevice::new(serial, *port, adb.clone()))
            }
            Backend::Usb => AnyDevice::Usb(UsbDevice::new(serial)),
            Backend::Cli { adb } => AnyDevice::Cli(AdbDevice::new(adb.clone(), serial)),
        }
    }
}

/// A device on either transport.
#[derive(Debug)]
pub enum AnyDevice {
    Server(AdbServerDevice),
    Usb(UsbDevice),
    Cli(AdbDevice),
}

macro_rules! delegate {
    ($self:ident, $d:ident => $e:expr) => {
        match $self {
            AnyDevice::Server($d) => $e,
            AnyDevice::Usb($d) => $e,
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

    async fn storage(&self) -> Result<super::StorageInfo, DeviceError> {
        delegate!(self, d => d.storage().await)
    }

    async fn stat_hash_many(&self, paths: &[&str]) -> Vec<Result<RemoteFileInfo, DeviceError>> {
        delegate!(self, d => d.stat_hash_many(paths).await)
    }

    async fn trash_many(&self, ids: &[u64]) -> Result<(), DeviceError> {
        delegate!(self, d => d.trash_many(ids).await)
    }

    async fn remaining(&self, ids: &[u64]) -> Result<std::collections::HashSet<u64>, DeviceError> {
        delegate!(self, d => d.remaining(ids).await)
    }
}
