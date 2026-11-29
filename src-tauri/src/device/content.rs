//! Parser for `adb shell content query` output.
use super::{DeviceError, RawMedia};

/// Projection keys, in the order the parser expects them.
pub const MEDIA_PROJECTION: &[&str] = &[
    "_id",
    "_data",
    "relative_path",
    "_display_name",
    "_size",
    "datetaken",
    "date_modified",
    "width",
    "height",
    "mime_type",
    "orientation",
    "duration",
];

/// Parse `content query` output. Keys are known and ordered, so each value is the text
/// between `key=` and `, next_key=`; if a value itself contains `, next_key=` the parser
/// backtracks until all numeric fields validate. Lines not starting with `Row:` are
/// continuations (file names containing newlines) of the previous row.
pub fn parse_content_rows(out: &str) -> Result<Vec<RawMedia>, DeviceError> {
    let mut rows: Vec<String> = Vec::new();
    for line in out.lines() {
        let line = line.trim_end_matches('\r');
        if line.starts_with("Row:") {
            rows.push(line.to_string());
        } else if line.trim().is_empty() || line.trim() == "No result found." {
            continue;
        } else if let Some(last) = rows.last_mut() {
            last.push('\n');
            last.push_str(line);
        } else {
            return Err(DeviceError::Parse(format!("unexpected line: {line}")));
        }
    }
    rows.iter().map(|r| parse_row(r)).collect()
}

fn parse_row(row: &str) -> Result<RawMedia, DeviceError> {
    let err = || DeviceError::Parse(format!("cannot parse row: {row}"));
    let rest = row.strip_prefix("Row:").ok_or_else(err)?.trim_start();
    let (_, rest) = rest.split_once(' ').ok_or_else(err)?;
    let mut vals: Vec<&str> = Vec::new();
    let body = rest.strip_prefix("_id=").ok_or_else(err)?;
    split_from(body, 1, &mut vals);
    if vals.len() != MEDIA_PROJECTION.len() {
        return Err(err());
    }
    build(&vals).ok_or_else(err)
}

/// Recursively assign values for keys `i-1..`; `s` starts right after `key[i-1]=`.
fn split_from<'a>(s: &'a str, i: usize, out: &mut Vec<&'a str>) -> bool {
    if i == MEDIA_PROJECTION.len() {
        out.push(s);
        if build(out).is_some() {
            return true;
        }
        out.pop();
        return false;
    }
    let marker = format!(", {}=", MEDIA_PROJECTION[i]);
    let mut from = 0;
    while let Some(pos) = s[from..].find(&marker) {
        let at = from + pos;
        out.push(&s[..at]);
        if split_from(&s[at + marker.len()..], i + 1, out) {
            return true;
        }
        out.pop();
        from = at + 1;
    }
    false
}

fn num<T: std::str::FromStr + Default>(v: &str) -> Option<T> {
    if v == "NULL" {
        Some(T::default())
    } else {
        v.parse().ok()
    }
}

fn build(v: &[&str]) -> Option<RawMedia> {
    if v.len() != MEDIA_PROJECTION.len() {
        return None;
    }
    let taken: i64 = num(v[5])?;
    Some(RawMedia {
        id: v[0].parse().ok()?,
        path: v[1].to_string(),
        rel_dir: v[2].to_string(),
        name: v[3].to_string(),
        size: v[4].parse().ok()?,
        taken_ms: (taken > 0).then_some(taken),
        modified_s: num(v[6])?,
        width: num(v[7])?,
        height: num(v[8])?,
        mime: v[9].to_string(),
        orientation: num(v[10])?,
        duration_ms: match v[11] {
            "NULL" => None,
            d => Some(d.parse().ok()?),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROW1: &str = "Row: 0 _id=1234, _data=/storage/emulated/0/DCIM/Camera/PXL_20231001_123456789.jpg, relative_path=DCIM/Camera/, _display_name=PXL_20231001_123456789.jpg, _size=3456789, datetaken=1696156496000, date_modified=1696156497, width=4080, height=3072, mime_type=image/jpeg, orientation=90, duration=NULL";
    const TRICKY: &str = "Row: 1 _id=5, _data=/storage/emulated/0/DCIM/Camera/a, _size=5.jpg, relative_path=DCIM/Camera/, _display_name=a, _size=5.jpg, _size=10, datetaken=NULL, date_modified=3, width=NULL, height=NULL, mime_type=image/jpeg, orientation=NULL, duration=NULL";

    #[test]
    fn parses_normal_row() {
        let v = parse_content_rows(ROW1).unwrap();
        assert_eq!(v.len(), 1);
        let m = &v[0];
        assert_eq!(m.id, 1234);
        assert_eq!(
            m.path,
            "/storage/emulated/0/DCIM/Camera/PXL_20231001_123456789.jpg"
        );
        assert_eq!(m.rel_dir, "DCIM/Camera/");
        assert_eq!(m.name, "PXL_20231001_123456789.jpg");
        assert_eq!(m.size, 3456789);
        assert_eq!(m.taken_ms, Some(1696156496000));
        assert_eq!(m.modified_s, 1696156497);
        assert_eq!((m.width, m.height, m.orientation), (4080, 3072, 90));
        assert_eq!(m.mime, "image/jpeg");
    }

    #[test]
    fn tricky_name_and_nulls() {
        let v = parse_content_rows(&format!("{ROW1}\n{TRICKY}\n")).unwrap();
        assert_eq!(v.len(), 2);
        let m = &v[1];
        assert_eq!(m.path, "/storage/emulated/0/DCIM/Camera/a, _size=5.jpg");
        assert_eq!(m.name, "a, _size=5.jpg");
        assert_eq!(m.size, 10);
        assert_eq!(m.taken_ms, None);
        assert_eq!((m.width, m.height, m.orientation), (0, 0, 0));
    }

    #[test]
    fn video_duration() {
        let row = ROW1
            .replace("mime_type=image/jpeg", "mime_type=video/mp4")
            .replace("duration=NULL", "duration=15056");
        assert_eq!(
            parse_content_rows(&row).unwrap()[0].duration_ms,
            Some(15056)
        );
        assert_eq!(parse_content_rows(ROW1).unwrap()[0].duration_ms, None);
        assert!(parse_content_rows(&ROW1.replace("duration=NULL", "duration=x")).is_err());
    }

    #[test]
    fn datetaken_zero_is_none() {
        let row = ROW1.replace("datetaken=1696156496000", "datetaken=0");
        assert_eq!(parse_content_rows(&row).unwrap()[0].taken_ms, None);
    }

    #[test]
    fn no_result_is_empty() {
        assert!(parse_content_rows("No result found.\n").unwrap().is_empty());
        assert!(parse_content_rows("").unwrap().is_empty());
    }

    #[test]
    fn garbage_is_error() {
        assert!(parse_content_rows("hello world").is_err());
        assert!(parse_content_rows("Row: 0 _id=x, _data=y").is_err());
    }
}
