//! Motion photos (Pixel `…MP.jpg`): the short MP4 is appended to the JPEG in the same file.
//!
//! Where it starts is declared in the XMP metadata, either as a container item
//! (`Item:Semantic="MotionPhoto"` with `Item:Length`, the video being the last `Length` bytes)
//! or, in older files, as `GCamera:MicroVideoOffset` (bytes from the end). If neither is
//! readable, the first MP4 `ftyp` box after the JPEG is used. Every candidate must start with a
//! plausible `ftyp` box. Nothing is ever written to the phone: this works on the cached copy.
use std::ops::Range;
use std::path::{Path, PathBuf};

/// XMP sits near the start of the file; only this prefix is searched for it.
const XMP_SEARCH: usize = 256 * 1024;

/// True if `data[start..]` begins with an ISO-BMFF `ftyp` box of sane size.
fn is_ftyp_at(data: &[u8], start: usize) -> bool {
    let Some(head) = data.get(start..start + 8) else {
        return false;
    };
    let size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
    &head[4..8] == b"ftyp" && (8..=256).contains(&size) && start + size <= data.len()
}

/// Value of the XML attribute `name="…"` that follows `from` in `text` (same element only).
fn attr_after(text: &str, from: usize, name: &str) -> Option<u64> {
    let rest = &text[from..];
    let end = rest.find('>').unwrap_or(rest.len());
    let elem = &rest[..end];
    let key = format!("{name}=\"");
    let i = elem.find(&key)? + key.len();
    let j = elem[i..].find('"')? + i;
    elem[i..j].trim().parse().ok()
}

/// Start of the video according to the XMP metadata (both Google formats).
fn xmp_start(data: &[u8]) -> Option<usize> {
    let text = String::from_utf8_lossy(&data[..data.len().min(XMP_SEARCH)]);
    let len = data.len() as u64;
    if let Some(i) = text.find("Item:Semantic=\"MotionPhoto\"") {
        // Attributes may come before or after the semantic: search the whole element.
        let elem_start = text[..i].rfind('<').unwrap_or(i);
        if let Some(n) = attr_after(&text, elem_start, "Item:Length").filter(|&n| n > 0 && n < len)
        {
            return Some((len - n) as usize);
        }
    }
    if let Some(i) = text.find("GCamera:MicroVideoOffset=\"") {
        let elem_start = text[..i].rfind('<').unwrap_or(i);
        if let Some(n) =
            attr_after(&text, elem_start, "GCamera:MicroVideoOffset").filter(|&n| n > 0 && n < len)
        {
            return Some((len - n) as usize);
        }
    }
    None
}

/// Byte range of the embedded MP4, if the file is a motion photo.
pub fn motion_video_range(data: &[u8]) -> Option<Range<usize>> {
    if !data.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    if let Some(start) = xmp_start(data).filter(|&s| is_ftyp_at(data, s)) {
        return Some(start..data.len());
    }
    // Fallback: the first `ftyp` box after the JPEG data starts (skip the SOI header).
    let mut from = 2;
    while let Some(pos) = data[from..].windows(4).position(|w| w == b"ftyp") {
        let at = from + pos;
        if at >= 4 && is_ftyp_at(data, at - 4) {
            return Some(at - 4..data.len());
        }
        from = at + 4;
    }
    None
}

/// Extracts the video of the cached motion photo `original` next to it (`<name>.motion.mp4`)
/// once and returns its path. `None` if the file contains no video.
pub fn extract_motion_video(original: &Path) -> std::io::Result<Option<PathBuf>> {
    let out = original.with_extension("motion.mp4");
    if out.exists() {
        return Ok(Some(out));
    }
    let data = std::fs::read(original)?;
    let Some(range) = motion_video_range(&data) else {
        return Ok(None);
    };
    // Write to a temp name first so a crash never leaves a truncated video behind. The name is
    // unique per call: two requests for the same photo (e.g. a quick double toggle) may run at
    // once, and a shared temp file would be renamed away under the second one.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = original.with_extension(format!("motion.mp4.{}-{n}.part", std::process::id()));
    if let Err(e) = std::fs::write(&tmp, &data[range]).and_then(|()| std::fs::rename(&tmp, &out)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mp4(payload: usize) -> Vec<u8> {
        let mut v = vec![0, 0, 0, 24];
        v.extend_from_slice(b"ftypmp42");
        v.extend_from_slice(&[0, 0, 0, 0]);
        v.extend_from_slice(b"isommp42");
        v.extend(std::iter::repeat_n(7u8, payload));
        v
    }

    fn jpeg_with(xmp: &str) -> Vec<u8> {
        let mut v = vec![0xFF, 0xD8, 0xFF, 0xE1];
        v.extend_from_slice(xmp.as_bytes());
        v.extend(std::iter::repeat_n(1u8, 500));
        v.extend_from_slice(&[0xFF, 0xD9]);
        v
    }

    #[test]
    fn container_item_length() {
        let video = mp4(1000);
        let xmp = format!(
            r#"<Container:Item Item:Mime="video/mp4" Item:Semantic="MotionPhoto" Item:Length="{}" Item:Padding="0"/>"#,
            video.len()
        );
        let mut f = jpeg_with(&xmp);
        let start = f.len();
        f.extend_from_slice(&video);
        assert_eq!(motion_video_range(&f), Some(start..f.len()));
    }

    #[test]
    fn length_before_semantic_and_micro_video_offset() {
        let video = mp4(10);
        let xmp = format!(
            r#"<Container:Item Item:Length="{}" Item:Semantic="MotionPhoto"/>"#,
            video.len()
        );
        let mut f = jpeg_with(&xmp);
        let start = f.len();
        f.extend_from_slice(&video);
        assert_eq!(motion_video_range(&f), Some(start..f.len()));

        let xmp = format!(
            r#"<rdf:Description GCamera:MicroVideo="1" GCamera:MicroVideoOffset="{}"/>"#,
            video.len()
        );
        let mut f = jpeg_with(&xmp);
        let start = f.len();
        f.extend_from_slice(&video);
        assert_eq!(motion_video_range(&f), Some(start..f.len()));
    }

    #[test]
    fn falls_back_to_ftyp_when_metadata_is_wrong_or_missing() {
        let video = mp4(50);
        // Length points into the JPEG: not an ftyp there, so the scan finds the real start.
        let mut f = jpeg_with(r#"<Container:Item Item:Semantic="MotionPhoto" Item:Length="20"/>"#);
        let start = f.len();
        f.extend_from_slice(&video);
        assert_eq!(motion_video_range(&f), Some(start..f.len()));
        let mut f = jpeg_with("no xmp");
        let start = f.len();
        f.extend_from_slice(&video);
        assert_eq!(motion_video_range(&f), Some(start..f.len()));
    }

    #[test]
    fn plain_jpeg_and_non_jpeg_have_no_video() {
        assert_eq!(motion_video_range(&jpeg_with("nothing")), None);
        assert_eq!(motion_video_range(&mp4(10)), None);
        // "ftyp" text inside the JPEG without a valid box header is ignored.
        assert_eq!(motion_video_range(&jpeg_with("…ftyp…")), None);
    }

    #[test]
    fn extracts_once_next_to_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let video = mp4(100);
        let mut f = jpeg_with("x");
        f.extend_from_slice(&video);
        let orig = dir.path().join("1-2-3.jpg");
        std::fs::write(&orig, &f).unwrap();
        let out = extract_motion_video(&orig).unwrap().unwrap();
        assert_eq!(out, dir.path().join("1-2-3.motion.mp4"));
        assert_eq!(std::fs::read(&out).unwrap(), video);
        assert_eq!(extract_motion_video(&orig).unwrap(), Some(out));
        let plain = dir.path().join("p.jpg");
        std::fs::write(&plain, jpeg_with("x")).unwrap();
        assert_eq!(extract_motion_video(&plain).unwrap(), None);
    }

    #[test]
    fn concurrent_extractions_all_succeed() {
        for round in 0..20 {
            let dir = tempfile::tempdir().unwrap();
            let video = mp4(200_000);
            let mut f = jpeg_with("x");
            f.extend_from_slice(&video);
            let orig = dir.path().join(format!("{round}.jpg"));
            std::fs::write(&orig, &f).unwrap();
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    let orig = orig.clone();
                    std::thread::spawn(move || extract_motion_video(&orig))
                })
                .collect();
            for h in handles {
                let out = h.join().unwrap().unwrap().unwrap();
                assert_eq!(std::fs::read(&out).unwrap(), video);
            }
            let leftovers: Vec<_> = std::fs::read_dir(dir.path())
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
                .collect();
            assert!(leftovers.is_empty());
        }
    }
}

/// Manual check against a real file: `PXLBLDR_MOTION_FILE=<path> cargo test motion_real -- --ignored`.
#[cfg(test)]
#[test]
#[ignore]
fn motion_real_file() {
    let path = std::env::var("PXLBLDR_MOTION_FILE").expect("set PXLBLDR_MOTION_FILE");
    let data = std::fs::read(&path).unwrap();
    let r = motion_video_range(&data).expect("no motion video found");
    println!(
        "file {} bytes, video {}..{} ({} bytes), xmp start {:?}",
        data.len(),
        r.start,
        r.end,
        r.len(),
        xmp_start(&data)
    );
    assert!(r.len() > 10_000);
}
