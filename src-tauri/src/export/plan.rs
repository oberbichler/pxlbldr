use crate::device::RawMedia;
use crate::export::template::{Sample, render};
use chrono::NaiveDateTime;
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

/// Target paths for `items` (each with its local capture time) laid out by `template`.
/// Collisions (case-insensitive, also across members) get a `_N` suffix before the extension.
pub fn plan_targets(
    items: &[(RawMedia, NaiveDateTime)],
    template: &str,
) -> Result<Vec<PlannedFile>, String> {
    let mut used: HashSet<String> = HashSet::new();
    items
        .iter()
        .map(|(m, when)| {
            let rendered = render(template, &Sample::of(m, *when))?;
            let dir = rendered.parent().map(Path::to_path_buf).unwrap_or_default();
            let file = rendered
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let (stem, ext) = split_ext(&file);
            let mut candidate = file.clone();
            let mut n = 0u32;
            while !used.insert(dir.join(&candidate).to_string_lossy().to_lowercase()) {
                n += 1;
                candidate = format!("{stem}_{n}{ext}");
            }
            Ok(PlannedFile {
                item_id: m.id,
                remote_path: m.path.clone(),
                rel_target: dir.join(candidate),
                size: m.size,
            })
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

    use crate::export::template::DEFAULT_TEMPLATE;
    use chrono::NaiveDate;

    fn day() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 29).unwrap()
    }

    fn at(d: NaiveDate) -> NaiveDateTime {
        d.and_hms_opt(12, 0, 0).unwrap()
    }

    fn targets(items: Vec<RawMedia>) -> Vec<String> {
        let v: Vec<_> = items.into_iter().map(|m| (m, at(day()))).collect();
        plan_targets(&v, DEFAULT_TEMPLATE)
            .unwrap()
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
        let p = plan_targets(&[(m1.clone(), at(day())), (m2, at(d2))], DEFAULT_TEMPLATE).unwrap();
        assert_eq!(p[0].rel_target, PathBuf::from("2026/2026-11-29/IMG.jpg"));
        assert_eq!(p[1].rel_target, PathBuf::from("2025/2025-01-05/IMG.jpg"));
        assert_eq!(p[0].item_id, 1);
        assert_eq!(p[0].remote_path, m1.path);
        assert_eq!(p[0].size, m1.size);
    }

    #[test]
    fn custom_template_flat_names_dedup() {
        let v: Vec<_> = [
            media(1, "a/", "A.jpg"),
            media(2, "a/", "B.jpg"),
            media(3, "a/", "C.mp4"),
        ]
        .into_iter()
        .map(|m| (m, at(day())))
        .collect();
        let p = plan_targets(&v, "%Y-%m-%d %H.%M").unwrap();
        let t: Vec<_> = p
            .iter()
            .map(|p| p.rel_target.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            t,
            [
                "2026-11-29 12.00.jpg",
                "2026-11-29 12.00_1.jpg",
                "2026-11-29 12.00.mp4"
            ]
        );
    }

    #[test]
    fn invalid_template_is_an_error() {
        let v = vec![(media(1, "a/", "A.jpg"), at(day()))];
        assert!(plan_targets(&v, "../%N").is_err());
    }
}
