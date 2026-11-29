use crate::device::RawMedia;
use chrono::{NaiveDate, NaiveDateTime};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedFile {
    pub item_id: u64,
    pub remote_path: String,
    pub rel_target: PathBuf,
    /// Size as listed (used to compute the progress total up front).
    pub size: u64,
}

pub fn create_export_dir(parent: &Path, now: NaiveDateTime) -> std::io::Result<PathBuf> {
    let base = format!("pxlbldr-Export {}", now.format("%Y-%m-%d %H-%M"));
    let mut n = 1u32;
    loop {
        let name = if n == 1 {
            base.clone()
        } else {
            format!("{base} ({n})")
        };
        let path = parent.join(name);
        match std::fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e),
        }
    }
}

/// Splits `name` into (stem, ext-with-dot) at the last dot; a leading dot is not an extension.
pub(crate) fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    }
}

pub fn plan_targets(items: &[(RawMedia, NaiveDate)]) -> Vec<PlannedFile> {
    let mut used: HashSet<String> = HashSet::new();
    items
        .iter()
        .map(|(m, day)| {
            let dir = PathBuf::from(day.format("%Y").to_string())
                .join(day.format("%Y-%m-%d").to_string());
            let (stem, ext) = split_ext(&m.name);
            let mut candidate = m.name.clone();
            let mut n = 0u32;
            while !used.insert(dir.join(&candidate).to_string_lossy().to_lowercase()) {
                n += 1;
                candidate = format!("{stem}_{n}{ext}");
            }
            PlannedFile {
                item_id: m.id,
                remote_path: m.path.clone(),
                rel_target: dir.join(candidate),
                size: m.size,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media(id: u64, dir: &str, name: &str) -> RawMedia {
        RawMedia {
            id,
            path: format!("/storage/emulated/0/{dir}{name}"),
            rel_dir: dir.to_string(),
            name: name.to_string(),
            size: 1,
            taken_ms: None,
            modified_s: 0,
            width: 1,
            height: 1,
            mime: "image/jpeg".into(),
            orientation: 0,
            duration_ms: None,
        }
    }

    fn day() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 29).unwrap()
    }

    fn targets(items: Vec<RawMedia>) -> Vec<String> {
        let v: Vec<_> = items.into_iter().map(|m| (m, day())).collect();
        plan_targets(&v)
            .into_iter()
            .map(|p| p.rel_target.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn export_dir_name_and_dedup() {
        let tmp = tempfile::tempdir().unwrap();
        let now = day().and_hms_opt(14, 32, 0).unwrap();
        let a = create_export_dir(tmp.path(), now).unwrap();
        assert_eq!(a, tmp.path().join("pxlbldr-Export 2026-11-29 14-32"));
        let b = create_export_dir(tmp.path(), now).unwrap();
        assert_eq!(b, tmp.path().join("pxlbldr-Export 2026-11-29 14-32 (2)"));
        let c = create_export_dir(tmp.path(), now).unwrap();
        assert_eq!(c, tmp.path().join("pxlbldr-Export 2026-11-29 14-32 (3)"));
        assert!(a.is_dir() && b.is_dir() && c.is_dir());
    }

    #[test]
    fn export_dir_missing_parent_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let now = day().and_hms_opt(1, 2, 0).unwrap();
        let err = create_export_dir(&tmp.path().join("nope"), now).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn same_name_different_dirs() {
        let t = targets(vec![
            media(1, "DCIM/Camera/", "IMG.jpg"),
            media(2, "Pictures/WhatsApp/", "IMG.jpg"),
        ]);
        assert_eq!(
            t,
            vec!["2026/2026-11-29/IMG.jpg", "2026/2026-11-29/IMG_1.jpg"]
        );
    }

    #[test]
    fn case_insensitive_collision() {
        let t = targets(vec![media(1, "a/", "img.JPG"), media(2, "b/", "IMG.jpg")]);
        assert_eq!(
            t,
            vec!["2026/2026-11-29/img.JPG", "2026/2026-11-29/IMG_1.jpg"]
        );
    }

    #[test]
    fn suffix_before_last_extension() {
        let t = targets(vec![
            media(1, "a/", "photo.tar.jpg"),
            media(2, "b/", "photo.tar.jpg"),
        ]);
        assert_eq!(t[1], "2026/2026-11-29/photo.tar_1.jpg");
    }

    #[test]
    fn no_extension_and_repeated_and_existing_suffix() {
        let t = targets(vec![
            media(1, "a/", "README"),
            media(2, "b/", "README"),
            media(3, "c/", "README"),
            media(4, "a/", "x.jpg"),
            media(5, "a/", "x_1.jpg"),
            media(6, "b/", "x.jpg"),
        ]);
        assert_eq!(t[1], "2026/2026-11-29/README_1");
        assert_eq!(t[2], "2026/2026-11-29/README_2");
        assert_eq!(t[4], "2026/2026-11-29/x_1.jpg");
        assert_eq!(t[5], "2026/2026-11-29/x_2.jpg");
    }

    #[test]
    fn different_days_no_collision_and_metadata() {
        let m1 = media(1, "a/", "IMG.jpg");
        let m2 = media(2, "a/", "IMG.jpg");
        let d2 = NaiveDate::from_ymd_opt(2025, 1, 5).unwrap();
        let p = plan_targets(&[(m1.clone(), day()), (m2, d2)]);
        assert_eq!(p[0].rel_target, PathBuf::from("2026/2026-11-29/IMG.jpg"));
        assert_eq!(p[1].rel_target, PathBuf::from("2025/2025-01-05/IMG.jpg"));
        assert_eq!(p[0].item_id, 1);
        assert_eq!(p[0].remote_path, m1.path);
        assert_eq!(p[0].size, m1.size);
    }
}
