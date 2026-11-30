//! adb binary location, `adb devices -l` parsing, and the CLI `AdbDevice` backend.
use super::common::{
    STORAGE_CMD, TRASH_PARALLEL, check_content_output, classify, is_trashed_cmd, list_media_cmd,
    media_thumbnail_cmd, parse_df, parse_is_trashed, parse_media_listing, parse_remaining,
    parse_stat_hash, parse_stat_hash_many, read_head_cmd, remaining_cmd, stat_hash_cmd,
    stat_hash_many_cmd, trash_cmd, validate_media_thumb,
};
use super::{Device, DeviceError, DeviceInfo, DeviceState, RawMedia, RemoteFileInfo, StorageInfo};
use futures_util::{StreamExt, stream};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use tokio::process::Command;

/// Device backend that shells out to `adb -s <serial> …` (fallback when the adb server socket
/// cannot be reached; see `AdbServerDevice`).
///
/// Quoting: `adb shell` re-parses on the device, so every command is passed as ONE
/// string with each value wrapped in `shell_quote`. `adb pull` does not go through the device
/// shell, so the remote path is passed as its own argv element (verified with spaces).
#[derive(Debug, Clone)]
pub struct AdbDevice {
    pub adb: PathBuf,
    pub serial: String,
}

impl AdbDevice {
    pub fn new(adb: impl Into<PathBuf>, serial: impl Into<String>) -> Self {
        Self {
            adb: adb.into(),
            serial: serial.into(),
        }
    }

    /// Run `adb -s <serial> <args…>`; returns (stdout, stderr) after error classification.
    async fn run(&self, args: &[&str]) -> Result<(Vec<u8>, Vec<u8>), DeviceError> {
        let mut full = vec!["-s", self.serial.as_str()];
        full.extend_from_slice(args);
        run_adb(&self.adb, &full).await
    }

    async fn shell(&self, cmd: &str) -> Result<(String, String), DeviceError> {
        let (out, err) = self.run(&["shell", cmd]).await?;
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

async fn run_adb(adb: &Path, args: &[&str]) -> Result<(Vec<u8>, Vec<u8>), DeviceError> {
    let out = Command::new(adb)
        .args(args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => DeviceError::AdbNotFound,
            _ => DeviceError::Io(e),
        })?;
    classify(out.status.success(), &out.stdout, &out.stderr)?;
    Ok((out.stdout, out.stderr))
}

/// `adb devices -l`.
pub async fn list_devices(adb: &Path) -> Result<Vec<DeviceInfo>, DeviceError> {
    let (out, _) = run_adb(adb, &["devices", "-l"]).await?;
    Ok(parse_devices(&String::from_utf8_lossy(&out)))
}

/// `adb start-server` (used when the server socket is not reachable).
pub(crate) async fn start_server(adb: &Path) -> Result<(), DeviceError> {
    run_adb(adb, &["start-server"]).await.map(|_| ())
}

impl Device for AdbDevice {
    async fn list_media(&self) -> Result<Vec<RawMedia>, DeviceError> {
        parse_media_listing(&self.content(&list_media_cmd()).await?)
    }

    async fn read_head(&self, path: &str, max: usize) -> Result<Vec<u8>, DeviceError> {
        // `shell -T` (no pty) is binary-safe on the target phone and, unlike `exec-out`,
        // propagates the device exit code (missing file ⇒ exit 1 ⇒ Command error).
        Ok(self
            .run(&["shell", "-T", &read_head_cmd(path, max)])
            .await?
            .0)
    }

    async fn pull(&self, path: &str, local: &Path) -> Result<(), DeviceError> {
        let local = local
            .to_str()
            .ok_or_else(|| DeviceError::Command(format!("non-UTF-8 local path: {local:?}")))?;
        self.run(&["pull", "-a", path, local]).await.map(|_| ())
    }

    async fn stat_hash(&self, path: &str) -> Result<RemoteFileInfo, DeviceError> {
        parse_stat_hash(&self.shell(&stat_hash_cmd(path)).await?.0)
    }

    async fn media_thumbnail(&self, id: u64, video: bool) -> Result<Vec<u8>, DeviceError> {
        // `content read` exits 0 even for unknown ids (error text on stdout).
        let (out, _) = self
            .run(&["exec-out", &media_thumbnail_cmd(id, video)])
            .await?;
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

/// Parse `adb devices -l` output. Daemon noise and the header line are skipped.
pub fn parse_devices(out: &str) -> Vec<DeviceInfo> {
    let mut devices = Vec::new();
    for line in out.lines() {
        let mut parts = line.split_whitespace();
        let (Some(serial), Some(state)) = (parts.next(), parts.next()) else {
            continue;
        };
        if serial == "List"
            || serial == "adb"
            || serial == "error:"
            || serial.starts_with('*')
            || serial.starts_with("adb:")
        {
            continue;
        }
        let state = match state {
            "device" => DeviceState::Device,
            "unauthorized" => DeviceState::Unauthorized,
            "offline" => DeviceState::Offline,
            other => DeviceState::Other(other.to_string()),
        };
        let model = parts
            .find_map(|p| p.strip_prefix("model:"))
            .map(|m| m.replace('_', " "));
        devices.push(DeviceInfo {
            serial: serial.to_string(),
            state,
            model,
        });
    }
    devices
}

/// Find adb: custom path, then `PATH`, then common install locations.
pub fn locate_adb(custom: Option<&Path>) -> Result<PathBuf, DeviceError> {
    let mut fallbacks = vec![
        PathBuf::from("/opt/homebrew/bin/adb"),
        PathBuf::from("/usr/local/bin/adb"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        fallbacks.push(PathBuf::from(home).join("Library/Android/sdk/platform-tools/adb"));
    }
    let path_var = std::env::var("PATH").unwrap_or_default();
    locate_in(custom, &path_var, &fallbacks)
}

fn locate_in(
    custom: Option<&Path>,
    path_var: &str,
    fallbacks: &[PathBuf],
) -> Result<PathBuf, DeviceError> {
    if let Some(c) = custom
        && c.is_file()
    {
        return Ok(c.to_path_buf());
    }
    std::env::split_paths(path_var)
        .map(|d| d.join("adb"))
        .chain(fallbacks.iter().cloned())
        .find(|p| p.is_file())
        .ok_or(DeviceError::AdbNotFound)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::common::MEDIA_URI;
    use crate::device::{DeviceState, shell_quote};

    #[test]
    fn devices() {
        let out = "List of devices attached\nABC device usb:1-1 product:x model:Pixel_9 device:y\nDEF unauthorized usb:1-2\n\n";
        let d = parse_devices(out);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].serial, "ABC");
        assert_eq!(d[0].state, DeviceState::Device);
        assert_eq!(d[0].model.as_deref(), Some("Pixel 9"));
        assert_eq!(d[1].serial, "DEF");
        assert_eq!(d[1].state, DeviceState::Unauthorized);
        assert_eq!(d[1].model, None);
    }

    #[test]
    fn devices_other_states_and_daemon_noise() {
        let out =
            "* daemon started successfully\nList of devices attached\nX offline\nY recovery\n";
        let d = parse_devices(out);
        assert_eq!(d[0].state, DeviceState::Offline);
        assert_eq!(d[1].state, DeviceState::Other("recovery".into()));
    }

    #[test]
    fn devices_skip_server_version_noise() {
        let out = "adb server version (41) doesn't match this client (42); killing...\n* daemon not running; starting now at tcp:5037\n* daemon started successfully\nList of devices attached\n0A1B2C3D4E5F6G         device usb:1048576X product:shiba model:Pixel_8 device:shiba transport_id:1\n";
        let d = parse_devices(out);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].serial, "0A1B2C3D4E5F6G");
        assert_eq!(d[0].model.as_deref(), Some("Pixel 8"));
    }

    /// Read-only: a broken query (unknown where-column) must be an error, not "no photos".
    /// Run: `PXLBLDR_SERIAL=<serial> cargo test --lib adb_broken_query -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn adb_broken_query_is_error() {
        let serial = std::env::var("PXLBLDR_SERIAL").expect("set PXLBLDR_SERIAL");
        let dev = AdbDevice::new(locate_adb(None).unwrap(), serial);
        let cmd = format!(
            "content query --uri {MEDIA_URI} --projection _id --where {}",
            shell_quote("nosuchcol=1")
        );
        let r = dev.content(&cmd).await;
        println!("broken query: {r:?}");
        assert!(matches!(r, Err(DeviceError::Command(m)) if m.contains("Invalid token nosuchcol")));
    }

    #[test]
    fn locate_custom_path_wins() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("myadb");
        std::fs::write(&f, "").unwrap();
        assert_eq!(locate_in(Some(&f), "", &[]).unwrap(), f);
    }

    #[test]
    fn locate_via_path_then_fallback_then_error() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let in_path = a.path().join("adb");
        std::fs::write(&in_path, "").unwrap();
        let fb = b.path().join("adb");
        std::fs::write(&fb, "").unwrap();
        let pv = format!("/nonexistent:{}", a.path().display());
        assert_eq!(
            locate_in(None, &pv, std::slice::from_ref(&fb)).unwrap(),
            in_path
        );
        assert_eq!(
            locate_in(None, "/nonexistent", std::slice::from_ref(&fb)).unwrap(),
            fb
        );
        assert!(matches!(
            locate_in(None, "/nonexistent", &[]),
            Err(DeviceError::AdbNotFound)
        ));
        // missing custom path falls through to search
        assert_eq!(
            locate_in(
                Some(Path::new("/nope/adb")),
                "/nonexistent",
                std::slice::from_ref(&fb)
            )
            .unwrap(),
            fb
        );
    }
}
