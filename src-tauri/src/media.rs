use std::collections::HashMap;

use chrono::{NaiveDate, NaiveDateTime, TimeZone};
use serde::Serialize;

use crate::device::RawMedia;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MediaKind {
    Photo,
    Video,
    Screenshot,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// Primary member id.
    pub id: u64,
    /// Primary first.
    pub members: Vec<u64>,
    pub name: String,
    pub rel_dir: String,
    /// MIME type of the primary member.
    pub mime: String,
    pub kind: MediaKind,
    pub motion: bool,
    pub raw: bool,
    /// Local day, `YYYY-MM-DD`.
    pub day: String,
    pub sort_ms: i64,
    pub total_size: u64,
    pub width: u32,
    pub height: u32,
    pub orientation: u16,
    /// Video duration (MediaStore `duration`).
    pub duration_ms: Option<u64>,
}

fn sort_ms(item: &RawMedia) -> i64 {
    match item.taken_ms {
        Some(ms) if ms != 0 => ms,
        _ => item.modified_s * 1000,
    }
}

pub fn local_day<Tz: TimeZone>(item: &RawMedia, tz: &Tz) -> NaiveDate {
    local_datetime(item, tz).date()
}

/// Capture time (falling back to the modification time) as local wall-clock time.
pub fn local_datetime<Tz: TimeZone>(item: &RawMedia, tz: &Tz) -> NaiveDateTime {
    local_ms(sort_ms(item), tz)
}

/// `ms` since the epoch as wall-clock time in `tz` (epoch on overflow).
pub fn local_ms<Tz: TimeZone>(ms: i64, tz: &Tz) -> NaiveDateTime {
    tz.timestamp_millis_opt(ms)
        .single()
        .map(|d| d.naive_local())
        .unwrap_or_default()
}

/// Group key for RAW+JPEG pairs: `(rel_dir, name up to ".RAW-")`.
fn pair_key(item: &RawMedia) -> Option<(String, String)> {
    item.name
        .find(".RAW-")
        .map(|i| (item.rel_dir.clone(), item.name[..i].to_string()))
}

fn is_jpeg(item: &RawMedia) -> bool {
    item.mime == "image/jpeg" || {
        let n = item.name.to_ascii_lowercase();
        n.ends_with(".jpg") || n.ends_with(".jpeg")
    }
}

fn make_entry<Tz: TimeZone>(group: &[&RawMedia], raw: bool, tz: &Tz) -> Entry {
    let primary = group.iter().find(|m| is_jpeg(m)).unwrap_or(&group[0]);
    let mut members = vec![primary.id];
    members.extend(group.iter().filter(|m| m.id != primary.id).map(|m| m.id));
    let kind = if primary.mime.starts_with("video/") {
        MediaKind::Video
    } else if primary.rel_dir.contains("Screenshots") {
        MediaKind::Screenshot
    } else {
        MediaKind::Photo
    };
    Entry {
        id: primary.id,
        members,
        name: primary.name.clone(),
        rel_dir: primary.rel_dir.clone(),
        mime: primary.mime.clone(),
        kind,
        motion: primary.name.contains(".MP.") || primary.name.contains(".MP~"),
        raw,
        day: local_day(primary, tz).format("%Y-%m-%d").to_string(),
        sort_ms: sort_ms(primary),
        total_size: group.iter().map(|m| m.size).sum(),
        width: primary.width,
        height: primary.height,
        orientation: primary.orientation,
        duration_ms: primary.duration_ms,
    }
}

/// Newest first; ties broken by id descending.
pub fn build_entries<Tz: TimeZone>(items: &[RawMedia], tz: &Tz) -> Vec<Entry> {
    let mut groups: HashMap<(String, String), Vec<&RawMedia>> = HashMap::new();
    let mut entries = Vec::new();
    for item in items {
        match pair_key(item) {
            Some(k) => groups.entry(k).or_default().push(item),
            None => entries.push(make_entry(&[item], false, tz)),
        }
    }
    for (_, mut g) in groups {
        g.sort_by_key(|m| m.id);
        let raw = g.len() > 1;
        entries.push(make_entry(&g, raw, tz));
    }
    entries.sort_by(|a, b| b.sort_ms.cmp(&a.sort_ms).then(b.id.cmp(&a.id)));
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, Utc};

    fn item(id: u64, dir: &str, name: &str, mime: &str) -> RawMedia {
        RawMedia {
            id,
            path: format!("/sdcard/{dir}{name}"),
            rel_dir: dir.into(),
            name: name.into(),
            size: 100,
            taken_ms: Some(1_700_000_000_000),
            modified_s: 1_700_000_000,
            width: 4000,
            height: 3000,
            mime: mime.into(),
            orientation: 0,
            duration_ms: None,
        }
    }

    const COVER: &str = "PXL_20231001_123456789.RAW-01.COVER.jpg";
    const DNG: &str = "PXL_20231001_123456789.RAW-02.ORIGINAL.dng";

    #[test]
    fn raw_pair_is_one_entry() {
        let mut dng = item(1, "DCIM/Camera/", DNG, "image/x-adobe-dng");
        dng.size = 500;
        let jpg = item(2, "DCIM/Camera/", COVER, "image/jpeg");
        let e = build_entries(&[dng, jpg], &Utc);
        assert_eq!(e.len(), 1);
        assert!(e[0].raw);
        assert_eq!(e[0].id, 2);
        assert_eq!(e[0].members, vec![2, 1]);
        assert_eq!(e[0].total_size, 600);
        assert_eq!(e[0].rel_dir, "DCIM/Camera/");
    }

    #[test]
    fn same_prefix_different_dirs_not_paired() {
        let a = item(1, "DCIM/Camera/", DNG, "image/x-adobe-dng");
        let b = item(2, "DCIM/Other/", COVER, "image/jpeg");
        let e = build_entries(&[a, b], &Utc);
        assert_eq!(e.len(), 2);
        assert!(e.iter().all(|x| !x.raw && x.members.len() == 1));
    }

    #[test]
    fn kinds_and_motion() {
        let m = item(1, "DCIM/Camera/", "PXL_20231001_1.MP.jpg", "image/jpeg");
        let m2 = item(2, "DCIM/Camera/", "PXL_20231001_1.MP~2.jpg", "image/jpeg");
        let p = item(3, "DCIM/Camera/", "PXL_20231001_2.jpg", "image/jpeg");
        let s = item(4, "Pictures/Screenshots/", "Screenshot_1.png", "image/png");
        let v = item(5, "DCIM/Camera/", "PXL_1.mp4", "video/mp4");
        let e = build_entries(&[m, m2, p, s, v], &Utc);
        let get = |id| e.iter().find(|x| x.id == id).unwrap();
        assert!(get(1).motion && get(2).motion && !get(3).motion);
        assert_eq!(get(3).kind, MediaKind::Photo);
        assert_eq!(get(4).kind, MediaKind::Screenshot);
        assert_eq!(get(5).kind, MediaKind::Video);
        assert!(!get(5).motion);
    }

    fn e_day(i: &RawMedia) -> String {
        build_entries(std::slice::from_ref(i), &Utc)[0].day.clone()
    }

    #[test]
    fn day_falls_back_to_modified() {
        let mut i = item(1, "DCIM/Camera/", "a.jpg", "image/jpeg");
        i.taken_ms = None;
        assert_eq!(e_day(&i), "2023-11-14");
        i.taken_ms = Some(0);
        assert_eq!(e_day(&i), "2023-11-14");
    }

    #[test]
    fn day_uses_timezone() {
        let mut i = item(1, "DCIM/Camera/", "a.jpg", "image/jpeg");
        i.taken_ms = Some(1_704_065_400_000); // 2023-12-31T23:30:00Z
        let tz = FixedOffset::east_opt(3600).unwrap();
        assert_eq!(local_day(&i, &tz).to_string(), "2024-01-01");
        assert_eq!(build_entries(&[i], &tz)[0].day, "2024-01-01");
    }

    #[test]
    fn sorted_newest_first_with_id_tiebreak() {
        let mut a = item(1, "d/", "a.jpg", "image/jpeg");
        let mut b = item(2, "d/", "b.jpg", "image/jpeg");
        let mut c = item(3, "d/", "c.jpg", "image/jpeg");
        a.taken_ms = Some(2000);
        b.taken_ms = Some(2000);
        c.taken_ms = Some(3000);
        let ids: Vec<u64> = build_entries(&[a, b, c], &Utc)
            .iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, vec![3, 2, 1]);
    }

    #[test]
    fn serializes_camel_case() {
        let e = build_entries(&[item(1, "d/", "a.jpg", "image/jpeg")], &Utc);
        let v = serde_json::to_value(&e[0]).unwrap();
        assert!(v.get("totalSize").is_some() && v.get("relDir").is_some());
        assert_eq!(v["kind"], "photo");
        assert!(v["durationMs"].is_null());
        assert_eq!(v["mime"], "image/jpeg");
    }
}
