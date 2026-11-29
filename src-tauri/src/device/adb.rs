//! adb output parsing and binary location (no process spawning here).
use super::{DeviceError, DeviceInfo, DeviceState};
use std::path::{Path, PathBuf};

/// Parse `adb devices -l` output. Daemon noise and the header line are skipped.
pub fn parse_devices(out: &str) -> Vec<DeviceInfo> {
    let mut devices = Vec::new();
    for line in out.lines() {
        let mut parts = line.split_whitespace();
        let (Some(serial), Some(state)) = (parts.next(), parts.next()) else {
            continue;
        };
        if serial == "List" || serial.starts_with('*') {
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
