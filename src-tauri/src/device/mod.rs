//! Device abstraction: trait, shared types, shell quoting and adb output parsers.
// Items are consumed by later tasks (export, trash, AdbDevice, thumbnails).
#![allow(dead_code)]

pub mod adb;
pub mod backend;
pub(crate) mod common;
pub mod content;
#[cfg(test)]
pub mod fake;
pub mod server;
pub mod service;
pub mod usb;

pub use adb::{AdbDevice, list_devices, locate_adb, parse_devices};
pub use backend::{AnyDevice, Backend};
pub use content::{MEDIA_PROJECTION, parse_content_rows};
pub use server::AdbServerDevice;
pub use usb::UsbDevice;

use std::future::Future;
use std::path::Path;
use std::sync::atomic::AtomicBool;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DeviceInfo {
    pub serial: String,
    pub state: DeviceState,
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceState {
    Device,
    Unauthorized,
    Offline,
    Other(String),
}

/// Serialized as the plain adb state string (`"device"`, `"unauthorized"`, `"offline"` or
/// whatever adb reported).
impl serde::Serialize for DeviceState {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(match self {
            DeviceState::Device => "device",
            DeviceState::Unauthorized => "unauthorized",
            DeviceState::Offline => "offline",
            DeviceState::Other(o) => o,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawMedia {
    pub id: u64,
    pub path: String,
    /// `relative_path` exactly as reported by MediaStore (typically with trailing slash).
    pub rel_dir: String,
    pub name: String,
    pub size: u64,
    pub taken_ms: Option<i64>,
    pub modified_s: i64,
    pub width: u32,
    pub height: u32,
    pub mime: String,
    pub orientation: u16,
    /// Video duration in ms (`duration`; `NULL` for images ⇒ `None`).
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFileInfo {
    pub size: u64,
    pub mtime_s: i64,
    pub sha256: String,
}

/// Size of the phone's user-data partition (`df -k /data`), where photos and apps live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageInfo {
    pub total_bytes: u64,
    pub free_bytes: u64,
}

#[derive(thiserror::Error, Debug)]
pub enum DeviceError {
    #[error("adb not found")]
    AdbNotFound,
    #[error("device disconnected")]
    Disconnected,
    /// Direct USB: the phone shows „USB-Debugging zulassen?“ and the user has not allowed
    /// this computer yet.
    #[error("USB debugging not allowed on the phone yet")]
    Unauthorized,
    #[error("adb command failed: {0}")]
    Command(String),
    #[error("parse error: {0}")]
    Parse(String),
    /// The caller's cancel flag was set while the operation ran (see `Device::pull_with`).
    #[error("cancelled")]
    Cancelled,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub trait Device: Send + Sync {
    fn list_media(&self) -> impl Future<Output = Result<Vec<RawMedia>, DeviceError>> + Send;
    fn read_head(
        &self,
        path: &str,
        max: usize,
    ) -> impl Future<Output = Result<Vec<u8>, DeviceError>> + Send;
    /// Equivalent of `adb pull -a` (preserves mtime).
    ///
    /// `local` must be the full path of a regular file the caller has reserved (not a
    /// directory: adb would place the file inside it under the remote name). An existing
    /// file at `local` is overwritten.
    fn pull(
        &self,
        path: &str,
        local: &Path,
    ) -> impl Future<Output = Result<(), DeviceError>> + Send;
    /// `pull` with byte progress and cancellation. `on_bytes` receives the number of bytes
    /// written to `local` so far; when `cancel` becomes true the transfer stops with
    /// `DeviceError::Cancelled` (the partial file is left for the caller to remove).
    ///
    /// The default (for backends that cannot stream) is a plain `pull`: no intermediate
    /// progress, cancellation only before the transfer starts.
    fn pull_with(
        &self,
        path: &str,
        local: &Path,
        on_bytes: &(dyn Fn(u64) + Sync),
        cancel: &AtomicBool,
    ) -> impl Future<Output = Result<(), DeviceError>> + Send {
        let _ = on_bytes;
        let cancelled = cancel.load(std::sync::atomic::Ordering::SeqCst);
        async move {
            if cancelled {
                return Err(DeviceError::Cancelled);
            }
            self.pull(path, local).await
        }
    }
    fn stat_hash(
        &self,
        path: &str,
    ) -> impl Future<Output = Result<RemoteFileInfo, DeviceError>> + Send;
    /// MediaStore's own thumbnail (JPEG, display-oriented) for an image or video id.
    /// Read-only: Android generates and caches it on first access.
    fn media_thumbnail(
        &self,
        id: u64,
        video: bool,
    ) -> impl Future<Output = Result<Vec<u8>, DeviceError>> + Send;
    fn trash(&self, id: u64) -> impl Future<Output = Result<(), DeviceError>> + Send;
    fn is_trashed(&self, id: u64) -> impl Future<Output = Result<bool, DeviceError>> + Send;

    /// Total and free space of the user-data partition (read-only).
    fn storage(&self) -> impl Future<Output = Result<StorageInfo, DeviceError>> + Send {
        async { Err(DeviceError::Command("storage info not supported".into())) }
    }

    /// `stat_hash` for several files; one result per path, in order. Backends override this
    /// with a single shell call.
    fn stat_hash_many(
        &self,
        paths: &[&str],
    ) -> impl Future<Output = Vec<Result<RemoteFileInfo, DeviceError>>> + Send {
        async move {
            let mut out = Vec::with_capacity(paths.len());
            for p in paths {
                out.push(self.stat_hash(p).await);
            }
            out
        }
    }

    /// Moves exactly `ids` to the trash. An error may leave some of them trashed: callers
    /// always confirm with `remaining`. Backends override this with a single `content update`.
    fn trash_many(&self, ids: &[u64]) -> impl Future<Output = Result<(), DeviceError>> + Send {
        async move {
            let mut first_err = None;
            for &id in ids {
                if let Err(e) = self.trash(id).await {
                    first_err.get_or_insert(e);
                }
            }
            first_err.map_or(Ok(()), Err)
        }
    }

    /// Which of `ids` are still visible, i.e. NOT in the trash. Backends override this with a
    /// single `content query`.
    fn remaining(
        &self,
        ids: &[u64],
    ) -> impl Future<Output = Result<std::collections::HashSet<u64>, DeviceError>> + Send {
        async move {
            let mut left = std::collections::HashSet::new();
            for &id in ids {
                if !self.is_trashed(id).await? {
                    left.insert(id);
                }
            }
            Ok(left)
        }
    }
}

/// Quote a string for the Android device shell (single quotes, `'` -> `'\''`).
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_special() {
        assert_eq!(shell_quote("a b'c$d"), r"'a b'\''c$d'");
    }

    #[test]
    fn quote_unicode() {
        assert_eq!(shell_quote("Ä ö.jpg"), "'Ä ö.jpg'");
    }
}
