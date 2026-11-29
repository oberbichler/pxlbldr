//! adb binary location, output parsing, and the real `AdbDevice` backend.
use super::{
    Device, DeviceError, DeviceInfo, DeviceState, MEDIA_PROJECTION, RawMedia, RemoteFileInfo,
    parse_content_rows, shell_quote,
};
use std::path::{Path, PathBuf};
use tokio::process::Command;

const MEDIA_URI: &str = "content://media/external/file";

/// Real device backend: shells out to `adb -s <serial> …`.
///
/// Quoting: `adb shell`/`exec-out` re-parse on the device, so every command is passed as ONE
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

    /// Run `adb -s <serial> <args…>`; returns stdout bytes after error classification.
    async fn run(&self, args: &[&str]) -> Result<Vec<u8>, DeviceError> {
        let mut full = vec!["-s", self.serial.as_str()];
        full.extend_from_slice(args);
        run_adb(&self.adb, &full).await
    }

    async fn shell(&self, cmd: &str) -> Result<String, DeviceError> {
        let out = self.run(&["shell", cmd]).await?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    async fn content(&self, cmd: &str) -> Result<String, DeviceError> {
        let out = self.shell(cmd).await?;
        check_content_output(&out)?;
        Ok(out)
    }
}

async fn run_adb(adb: &Path, args: &[&str]) -> Result<Vec<u8>, DeviceError> {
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
    Ok(out.stdout)
}

/// `adb devices -l`.
pub async fn list_devices(adb: &Path) -> Result<Vec<DeviceInfo>, DeviceError> {
    let out = run_adb(adb, &["devices", "-l"]).await?;
    Ok(parse_devices(&String::from_utf8_lossy(&out)))
}

impl Device for AdbDevice {
    async fn list_media(&self) -> Result<Vec<RawMedia>, DeviceError> {
        let cmd = format!(
            "content query --uri {MEDIA_URI} --projection {} --where {}",
            MEDIA_PROJECTION.join(":"),
            shell_quote("media_type IN (1,3)")
        );
        parse_content_rows(&self.content(&cmd).await?)
    }

    async fn read_head(&self, path: &str, max: usize) -> Result<Vec<u8>, DeviceError> {
        let cmd = format!("head -c {max} {}", shell_quote(path));
        self.run(&["exec-out", &cmd]).await
    }

    async fn pull(&self, path: &str, local: &Path) -> Result<(), DeviceError> {
        let local = local
            .to_str()
            .ok_or_else(|| DeviceError::Command(format!("non-UTF-8 local path: {local:?}")))?;
        self.run(&["pull", "-a", path, local]).await.map(|_| ())
    }

    async fn stat_hash(&self, path: &str) -> Result<RemoteFileInfo, DeviceError> {
        let q = shell_quote(path);
        parse_stat_hash(
            &self
                .shell(&format!("stat -c %s:%Y {q} && sha256sum {q}"))
                .await?,
        )
    }

    /// The ONLY write the app ever issues to the phone (moves to recoverable trash).
    async fn trash(&self, id: u64) -> Result<(), DeviceError> {
        let cmd = format!("content update --uri {MEDIA_URI}/{id} --bind is_trashed:i:1");
        self.content(&cmd).await.map(|_| ())
    }

    /// Trashed rows are hidden from shell queries, so "no row" means trashed (or gone).
    async fn is_trashed(&self, id: u64) -> Result<bool, DeviceError> {
        let cmd = format!(
            "content query --uri {MEDIA_URI} --projection _id --where {}",
            shell_quote(&format!("_id={id}"))
        );
        let out = self.content(&cmd).await?;
        if out.trim() == "No result found." {
            Ok(true)
        } else if out.lines().any(|l| l.starts_with("Row:")) {
            Ok(false)
        } else {
            Err(DeviceError::Parse(format!(
                "unexpected is_trashed output: {}",
                out.trim()
            )))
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

/// Classify an adb invocation's outcome. Disconnect markers are looked for in stderr, and
/// in stdout only on failure (stdout may be binary file content for `exec-out`).
pub(crate) fn classify(success: bool, stdout: &[u8], stderr: &[u8]) -> Result<(), DeviceError> {
    let err = String::from_utf8_lossy(stderr);
    let disconnected = |s: &str| {
        let s = s.to_lowercase();
        s.contains("no devices")
            || s.contains("device not found")
            || s.contains("device offline")
            || (s.contains("device '") && s.contains("' not found"))
    };
    if disconnected(&err) || (!success && disconnected(&String::from_utf8_lossy(stdout))) {
        return Err(DeviceError::Disconnected);
    }
    if success {
        return Ok(());
    }
    let msg = match err.trim() {
        "" => String::from_utf8_lossy(stdout).trim().to_string(),
        e => e.to_string(),
    };
    Err(DeviceError::Command(msg))
}

/// `content` prints usage text (exit 0) on bad arguments.
pub(crate) fn check_content_output(out: &str) -> Result<(), DeviceError> {
    if out.trim_start().starts_with("usage:") || out.contains("[ERROR]") {
        let detail = out
            .lines()
            .find(|l| l.contains("[ERROR]"))
            .unwrap_or("content: usage error");
        return Err(DeviceError::Command(detail.trim().to_string()));
    }
    Ok(())
}

/// Parse output of `stat -c %s:%Y <p> && sha256sum <p>`.
pub(crate) fn parse_stat_hash(out: &str) -> Result<RemoteFileInfo, DeviceError> {
    let err = || DeviceError::Parse(format!("cannot parse stat/sha256sum output: {out:?}"));
    let mut lines = out.lines().map(|l| l.trim_end_matches('\r'));
    let (size, mtime) = lines
        .next()
        .and_then(|l| l.split_once(':'))
        .ok_or_else(err)?;
    let size = size.trim().parse().map_err(|_| err())?;
    let mtime_s = mtime.trim().parse().map_err(|_| err())?;
    let hash = lines
        .next()
        .and_then(|l| l.split_whitespace().next())
        .ok_or_else(err)?;
    if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(err());
    }
    Ok(RemoteFileInfo {
        size,
        mtime_s,
        sha256: hash.to_ascii_lowercase(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::DeviceState;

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

    #[test]
    fn stat_hash_parses() {
        let out = "5742987:1737883604\nF3B93E67aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaad31  /storage/emulated/0/DCIM/Camera/PXL 1.jpg\n";
        let i = parse_stat_hash(out).unwrap();
        assert_eq!(i.size, 5742987);
        assert_eq!(i.mtime_s, 1737883604);
        assert_eq!(
            i.sha256,
            "f3b93e67aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaad31"
        );
    }

    #[test]
    fn stat_hash_crlf() {
        let h = "a".repeat(64);
        let i = parse_stat_hash(&format!("10:20\r\n{h}  /x\r\n")).unwrap();
        assert_eq!((i.size, i.mtime_s, i.sha256), (10, 20, h));
    }

    #[test]
    fn stat_hash_rejects_garbage() {
        let h = "a".repeat(64);
        for bad in [
            "".to_string(),
            "10:20\n".to_string(),
            format!("x:20\n{h}  /x\n"),
            format!("10-20\n{h}  /x\n"),
            "10:20\nzz  /x\n".to_string(),
            format!("10:20\n{}  /x\n", "g".repeat(64)),
        ] {
            assert!(
                matches!(parse_stat_hash(&bad), Err(DeviceError::Parse(_))),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn classify_ok() {
        assert!(classify(true, b"anything", b"").is_ok());
        // binary stdout that happens to contain a marker is fine on success
        assert!(classify(true, b"\xff\xd8 no devices", b"").is_ok());
    }

    #[test]
    fn classify_disconnected() {
        for err in [
            "error: no devices/emulators found",
            "adb: device '3B04' not found",
            "error: device offline",
            "error: device not found",
        ] {
            assert!(
                matches!(
                    classify(false, b"", err.as_bytes()),
                    Err(DeviceError::Disconnected)
                ),
                "{err}"
            );
        }
        assert!(matches!(
            classify(false, b"error: no devices/emulators found\n", b""),
            Err(DeviceError::Disconnected)
        ));
        assert!(matches!(
            classify(true, b"", b"error: device offline"),
            Err(DeviceError::Disconnected)
        ));
    }

    #[test]
    fn classify_command_failure() {
        match classify(false, b"", b"  stat: '/nope': No such file or directory\n") {
            Err(DeviceError::Command(m)) => {
                assert_eq!(m, "stat: '/nope': No such file or directory")
            }
            other => panic!("{other:?}"),
        }
        // empty stderr falls back to stdout
        match classify(false, b"boom\n", b"") {
            Err(DeviceError::Command(m)) => assert_eq!(m, "boom"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn content_usage_is_error() {
        assert!(check_content_output("Row: 0 _id=1\n").is_ok());
        assert!(check_content_output("No result found.\n").is_ok());
        assert!(check_content_output("").is_ok());
        assert!(matches!(
            check_content_output("usage: adb shell content [subcommand] [options]\n..."),
            Err(DeviceError::Command(_))
        ));
        assert!(matches!(
            check_content_output("\n[ERROR] Unsupported argument: --bogus\n"),
            Err(DeviceError::Command(_))
        ));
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
