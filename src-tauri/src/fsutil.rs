//! Small file-time helpers on top of `std::fs::File::set_times`.

use std::fs::{FileTimes, OpenOptions};
use std::io;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// `SystemTime` for whole Unix seconds (also before 1970).
pub fn unix_time(secs: i64) -> SystemTime {
    if secs >= 0 {
        UNIX_EPOCH + Duration::from_secs(secs as u64)
    } else {
        UNIX_EPOCH - Duration::from_secs(secs.unsigned_abs())
    }
}

/// Sets modification (and access) time of `path`.
pub fn set_times(path: &Path, t: SystemTime) -> io::Result<()> {
    let f = OpenOptions::new().write(true).open(path)?;
    f.set_times(FileTimes::new().set_modified(t).set_accessed(t))
}

/// Sets modification (and access) time of `path` to whole Unix seconds.
pub fn set_mtime_secs(path: &Path, secs: i64) -> io::Result<()> {
    set_times(path, unix_time(secs))
}

/// Modification time of `md` in whole Unix seconds.
pub fn mtime_secs(md: &std::fs::Metadata) -> io::Result<i64> {
    let t = md.modified()?;
    Ok(match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs_f64().ceil() as i64),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_mtime() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f");
        std::fs::write(&p, b"x").unwrap();
        set_mtime_secs(&p, 1_737_883_604).unwrap();
        assert_eq!(
            mtime_secs(&std::fs::metadata(&p).unwrap()).unwrap(),
            1_737_883_604
        );
    }
}
