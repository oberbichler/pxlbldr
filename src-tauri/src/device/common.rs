//! Transport-independent pieces shared by the adb CLI (`AdbDevice`) and the adb server
//! socket (`AdbServerDevice`) backends: the exact device-shell command strings and the
//! classification/parsing of their output. Both backends run the SAME commands and apply
//! the SAME checks, so their observable behaviour is identical.
use super::{
    DeviceError, MEDIA_PROJECTION, RawMedia, RemoteFileInfo, parse_content_rows, shell_quote,
};

pub(crate) const MEDIA_URI: &str = "content://media/external/file";

/// `content query` listing all images and videos.
pub(crate) fn list_media_cmd() -> String {
    format!(
        "content query --uri {MEDIA_URI} --projection {} --where {}",
        MEDIA_PROJECTION.join(":"),
        shell_quote("media_type IN (1,3)")
    )
}

/// First `max` bytes of a file (binary; exits 1 for a missing file).
pub(crate) fn read_head_cmd(path: &str, max: usize) -> String {
    format!("head -c {max} {}", shell_quote(path))
}

pub(crate) fn stat_hash_cmd(path: &str) -> String {
    let q = shell_quote(path);
    format!("stat -c %s:%Y {q} && sha256sum {q}")
}

/// MediaStore's own thumbnail (`content read` exits 0 even for unknown ids).
pub(crate) fn media_thumbnail_cmd(id: u64, video: bool) -> String {
    let kind = if video { "video" } else { "images" };
    let uri = format!("content://media/external/{kind}/media/{id}/thumbnail");
    format!("content read --uri {}", shell_quote(&uri))
}

/// The ONLY write the app ever issues to the phone (moves to recoverable trash).
pub(crate) fn trash_cmd(id: u64) -> String {
    format!("content update --uri {MEDIA_URI}/{id} --bind is_trashed:i:1")
}

pub(crate) fn is_trashed_cmd(id: u64) -> String {
    format!(
        "content query --uri {MEDIA_URI} --projection _id --where {}",
        shell_quote(&format!("_id={id}"))
    )
}

/// Trashed rows are hidden from shell queries, so "no row" means trashed (or gone).
pub(crate) fn parse_is_trashed(out: &str) -> Result<bool, DeviceError> {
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

/// `_id IN (…)` for `ids` (numbers only, so nothing can be injected). `None` for no ids: an
/// empty list must never reach the phone.
fn id_in(ids: &[u64]) -> Option<String> {
    if ids.is_empty() {
        return None;
    }
    let list: Vec<String> = ids.iter().map(u64::to_string).collect();
    Some(shell_quote(&format!("_id IN ({})", list.join(","))))
}

/// How many single `trash_cmd` calls run at once. MediaStore refuses a bulk trash with a
/// selection ("Movement of … which isn't part of well-defined collection not allowed"), so
/// batching means running the per-item update concurrently. Each `content` call starts a JVM
/// on the phone (~1.3 s); measured on a Pixel 8: 8 parallel ⇒ ~0.2 s per call.
pub(crate) const TRASH_PARALLEL: usize = 8;

/// Batch form of `is_trashed_cmd`: lists which of `ids` are still visible (not trashed).
pub(crate) fn remaining_cmd(ids: &[u64]) -> Option<String> {
    id_in(ids).map(|w| format!("content query --uri {MEDIA_URI} --projection _id --where {w}"))
}

/// Ids in `content query --projection _id` output; "No result found." is the empty set.
pub(crate) fn parse_remaining(out: &str) -> Result<std::collections::HashSet<u64>, DeviceError> {
    if out.trim() == "No result found." {
        return Ok(Default::default());
    }
    let mut ids = std::collections::HashSet::new();
    for line in out.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let id = line
            .strip_prefix("Row:")
            .and_then(|r| r.split_once("_id="))
            .and_then(|(_, v)| v.trim().parse().ok())
            .ok_or_else(|| DeviceError::Parse(format!("unexpected query output: {line}")))?;
        ids.insert(id);
    }
    if ids.is_empty() {
        return Err(DeviceError::Parse(format!(
            "unexpected query output: {}",
            out.trim()
        )));
    }
    Ok(ids)
}

/// Separator line between the per-file sections of `stat_hash_many_cmd`.
const SECTION: &str = "@@pxlbldr@@";

/// `stat_hash_cmd` for several files in one shell call; a missing file leaves its section
/// without output (parsed as an error for that file only).
pub(crate) fn stat_hash_many_cmd(paths: &[&str]) -> String {
    let list: Vec<String> = paths.iter().map(|p| shell_quote(p)).collect();
    format!(
        "for f in {}; do echo {SECTION}; stat -c %s:%Y \"$f\" && sha256sum \"$f\"; done 2>/dev/null; true",
        list.join(" ")
    )
}

pub(crate) fn parse_stat_hash_many(
    out: &str,
    n: usize,
) -> Vec<Result<RemoteFileInfo, DeviceError>> {
    let sections: Vec<&str> = out.split(&format!("{SECTION}\n")).skip(1).collect();
    if sections.len() != n {
        let e = format!("expected {n} stat sections, got {}", sections.len());
        return (0..n).map(|_| Err(DeviceError::Parse(e.clone()))).collect();
    }
    sections.into_iter().map(parse_stat_hash).collect()
}

/// Size of the user-data partition, in KiB (`df` from toybox; read-only).
pub(crate) const STORAGE_CMD: &str = "df -k /data";

/// Parses `df -k` output: header line, then filesystem, 1K-blocks, used, available, … (a long
/// filesystem name may wrap the data onto a second line, so tokens are read across lines).
pub(crate) fn parse_df(out: &str) -> Result<super::StorageInfo, DeviceError> {
    let err = || DeviceError::Parse(format!("cannot parse df output: {:?}", out.trim()));
    let mut lines = out.lines().map(str::trim).filter(|l| !l.is_empty());
    let header = lines.next().ok_or_else(err)?;
    if !header.starts_with("Filesystem") {
        return Err(err());
    }
    let tokens: Vec<&str> = lines.flat_map(str::split_whitespace).collect();
    let num = |i: usize| {
        tokens
            .get(i)
            .and_then(|t| t.parse::<u64>().ok())
            .ok_or_else(err)
    };
    let (total, avail) = (num(1)?, num(3)?);
    if total == 0 || avail > total {
        return Err(err());
    }
    Ok(super::StorageInfo {
        total_bytes: total * 1024,
        free_bytes: avail * 1024,
    })
}

/// Classify an adb invocation's outcome. Disconnect markers are looked for in stderr, and
/// in stdout only on failure (stdout may be binary file content for `read_head`).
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
/// `content query` stdout: either at least one `Row:` or exactly `No result found.`.
pub(crate) fn parse_media_listing(out: &str) -> Result<Vec<RawMedia>, DeviceError> {
    if out.trim() == "No result found." {
        return Ok(Vec::new());
    }
    let rows = parse_content_rows(out)?;
    if rows.is_empty() {
        return Err(DeviceError::Command(format!(
            "content query returned neither rows nor `No result found.`: {:?}",
            out.trim()
        )));
    }
    Ok(rows)
}

/// `content` reports failures with exit 0: usage text / `[ERROR] …` lines on stdout, or a
/// Java exception on stderr. A normal run prints nothing to stderr (verified on the phone).
pub(crate) fn check_content_output(out: &str, stderr: &str) -> Result<(), DeviceError> {
    let error_line = out.lines().find(|l| l.trim_start().starts_with("[ERROR]"));
    if out.trim_start().starts_with("usage:") || error_line.is_some() {
        let detail = error_line.unwrap_or("content: usage error");
        return Err(DeviceError::Command(detail.trim().to_string()));
    }
    if !stderr.trim().is_empty() {
        // Drop Java stack frames, keep the message lines.
        let msg: Vec<&str> = stderr
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.is_empty() && !l.trim_start().starts_with("at "))
            .collect();
        return Err(DeviceError::Command(msg.join(" | ")));
    }
    Ok(())
}

/// A MediaStore thumbnail is valid only if it is a JPEG (`FF D8 FF`); anything else is the
/// provider's error text (exit code is 0), whose first line becomes the error message.
pub(crate) fn validate_media_thumb(out: Vec<u8>) -> Result<Vec<u8>, DeviceError> {
    if out.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Ok(out);
    }
    let text = String::from_utf8_lossy(&out[..out.len().min(512)]);
    let first = text.lines().map(str::trim).find(|l| !l.is_empty());
    Err(DeviceError::Command(
        first.unwrap_or("empty thumbnail output").to_string(),
    ))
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

    #[test]
    fn media_thumb_validation() {
        let ok = vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2];
        assert_eq!(validate_media_thumb(ok.clone()).unwrap(), ok);
        let e = validate_media_thumb(
            b"Error while accessing provider:media\njava.io.FileNotFoundException\n\tat x".to_vec(),
        );
        assert!(
            matches!(e, Err(DeviceError::Command(m)) if m == "Error while accessing provider:media")
        );
        assert!(matches!(
            validate_media_thumb(vec![]),
            Err(DeviceError::Command(_))
        ));
        assert!(matches!(
            validate_media_thumb(vec![0xFF, 0xD8, 0x00]),
            Err(DeviceError::Command(_))
        ));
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
        assert!(check_content_output("Row: 0 _id=1\n", "").is_ok());
        assert!(check_content_output("No result found.\n", "").is_ok());
        assert!(check_content_output("", "").is_ok());
        assert!(matches!(
            check_content_output("usage: adb shell content [subcommand] [options]\n...", ""),
            Err(DeviceError::Command(_))
        ));
        match check_content_output("usage: x\n\n[ERROR] Unsupported argument: --bogus\n", "") {
            Err(DeviceError::Command(m)) => assert_eq!(m, "[ERROR] Unsupported argument: --bogus"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            check_content_output("  [ERROR] x\n", ""),
            Err(DeviceError::Command(_))
        ));
    }

    #[test]
    fn content_error_marker_inside_row_is_data() {
        let row = "Row: 0 _id=1, _data=/sdcard/DCIM/[ERROR] shot.jpg\n";
        assert!(check_content_output(row, "").is_ok());
    }

    #[test]
    fn content_stderr_exception_is_error() {
        // Observed on the phone for `--where 'nosuchcol=1'`: exit 0, empty stdout.
        let err = "Error while accessing provider:media\njava.lang.IllegalArgumentException: Invalid token nosuchcol\n\tat android.database...\n";
        match check_content_output("", err) {
            Err(DeviceError::Command(m)) => {
                assert!(m.contains("Error while accessing provider:media"), "{m}");
                assert!(m.contains("Invalid token nosuchcol"), "{m}");
                assert!(!m.contains("\tat "), "{m}");
            }
            other => panic!("{other:?}"),
        }
        // whitespace-only stderr is harmless
        assert!(check_content_output("Row: 0 _id=1\n", " \n").is_ok());
    }

    #[test]
    fn media_listing_requires_rows_or_no_result() {
        assert!(
            parse_media_listing("No result found.\n")
                .unwrap()
                .is_empty()
        );
        let row = "Row: 0 _id=1000000021, _data=/storage/emulated/0/DCIM/Camera/a.jpg, relative_path=DCIM/Camera/, _display_name=a.jpg, _size=1, datetaken=1, date_modified=1, width=1, height=1, mime_type=image/jpeg, orientation=NULL, duration=NULL\n";
        assert_eq!(parse_media_listing(row).unwrap().len(), 1);
        for bad in ["", "\n", "  \n"] {
            assert!(
                matches!(parse_media_listing(bad), Err(DeviceError::Command(_))),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn is_trashed_parsing() {
        assert!(parse_is_trashed("No result found.\n").unwrap());
        assert!(!parse_is_trashed("Row: 0 _id=5\n").unwrap());
        assert!(matches!(parse_is_trashed(""), Err(DeviceError::Parse(_))));
    }

    #[test]
    fn command_strings_quote_values() {
        assert_eq!(
            stat_hash_cmd("/sdcard/a b'c.jpg"),
            r"stat -c %s:%Y '/sdcard/a b'\''c.jpg' && sha256sum '/sdcard/a b'\''c.jpg'"
        );
        assert_eq!(read_head_cmd("/x y", 7), "head -c 7 '/x y'");
        assert_eq!(
            trash_cmd(42),
            "content update --uri content://media/external/file/42 --bind is_trashed:i:1"
        );
        assert_eq!(
            is_trashed_cmd(42),
            "content query --uri content://media/external/file --projection _id --where '_id=42'"
        );
        assert_eq!(
            media_thumbnail_cmd(7, true),
            "content read --uri 'content://media/external/video/media/7/thumbnail'"
        );
        assert!(list_media_cmd().ends_with("--where 'media_type IN (1,3)'"));
    }

    #[test]
    fn batch_commands_list_exact_ids_and_refuse_empty() {
        assert_eq!(
            remaining_cmd(&[7]).unwrap(),
            "content query --uri content://media/external/file --projection _id --where '_id IN (7)'"
        );
        assert!(remaining_cmd(&[]).is_none());
    }

    #[test]
    fn remaining_parsing() {
        assert!(parse_remaining("No result found.\n").unwrap().is_empty());
        let r = parse_remaining("Row: 0 _id=12\nRow: 1 _id=3\n").unwrap();
        assert_eq!(r, [12, 3].into_iter().collect());
        assert!(parse_remaining("Error while accessing provider").is_err());
        assert!(parse_remaining("").is_err());
    }

    #[test]
    fn stat_hash_many_sections() {
        let h = "a".repeat(64);
        let cmd = stat_hash_many_cmd(&["/sdcard/a b.jpg", "/sdcard/it's.jpg"]);
        assert!(cmd.starts_with("for f in '/sdcard/a b.jpg' '/sdcard/it'\\''s.jpg'; do"));
        let out = format!("{SECTION}\n5:100\n{h}  /sdcard/a b.jpg\n{SECTION}\n");
        let r = parse_stat_hash_many(&out, 2);
        assert_eq!(r[0].as_ref().unwrap().size, 5);
        assert!(r[1].is_err(), "missing file is an error for that file only");
        let r = parse_stat_hash_many("garbage", 2);
        assert!(r.iter().all(Result::is_err));
    }

    #[test]
    fn df_parsing() {
        let out = "Filesystem        1K-blocks     Used Available Use% Mounted on\n/dev/block/dm-48 115000000 98000000  16900000  86% /data\n";
        let s = parse_df(out).unwrap();
        assert_eq!(s.total_bytes, 115_000_000 * 1024);
        assert_eq!(s.free_bytes, 16_900_000 * 1024);
        // Wrapped data line (long device name).
        let wrapped = "Filesystem 1K-blocks Used Available Use% Mounted on\n/dev/block/bootdevice/by-name/userdata\n 1000 600 400 60% /data\n";
        assert_eq!(parse_df(wrapped).unwrap().free_bytes, 400 * 1024);
        assert!(parse_df("df: /data: Permission denied").is_err());
        assert!(parse_df("Filesystem 1K-blocks Used Available Use% Mounted on\n").is_err());
        assert!(parse_df("Filesystem 1K-blocks Used Available\nx 10 5 20 x /data").is_err());
    }
}
