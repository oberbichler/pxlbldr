//! EXIF details for the viewer's metadata panel (read-only: parsed from the file head).
use std::io::Cursor;

use exif::{Exif, In, Reader, Tag, Value};
use serde::Serialize;

/// Bytes read from the start of a file for EXIF (APP1 lives at the start of a JPEG).
pub const DETAILS_HEAD_BYTES: usize = 256 * 1024;

/// Capture metadata; every field is optional (missing or unparseable EXIF ⇒ `None`).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaDetails {
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens: Option<String>,
    /// Aperture as f-number (e.g. `1.7`).
    pub f_number: Option<f64>,
    /// Exposure time in seconds.
    pub exposure_s: Option<f64>,
    pub iso: Option<u32>,
    /// Focal length in mm.
    pub focal_mm: Option<f64>,
    pub focal_35mm: Option<u32>,
    /// Signed decimal degrees (south / west negative).
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// Metres; negative below sea level.
    pub alt_m: Option<f64>,
    /// `DateTimeOriginal` as `YYYY-MM-DDTHH:MM:SS` (camera local time, no zone).
    pub taken_local: Option<String>,
    /// `OffsetTimeOriginal`, e.g. `+01:00`.
    pub offset: Option<String>,
}

/// Parses EXIF from the head of a JPEG / HEIF / PNG / WebP file; anything unreadable yields
/// an all-`None` result (never an error).
pub fn details_from_head(head: &[u8]) -> MediaDetails {
    Reader::new()
        .continue_on_error(true)
        .read_from_container(&mut Cursor::new(head))
        .or_else(|e| e.distill_partial_result(|_| {}))
        .map(|exif| details_from_exif(&exif))
        .unwrap_or_default()
}

fn text(exif: &Exif, tag: Tag) -> Option<String> {
    match &exif.get_field(tag, In::PRIMARY)?.value {
        Value::Ascii(parts) => {
            let s = parts
                .iter()
                .map(|p| String::from_utf8_lossy(p).into_owned())
                .collect::<Vec<_>>()
                .join(" ");
            let s = s.trim_matches(|c: char| c == '\0' || c.is_whitespace());
            (!s.is_empty()).then(|| s.to_string())
        }
        _ => None,
    }
}

fn rational(exif: &Exif, tag: Tag, i: usize) -> Option<f64> {
    let v = match &exif.get_field(tag, In::PRIMARY)?.value {
        Value::Rational(r) => r.get(i).filter(|r| r.denom != 0).map(|r| r.to_f64()),
        Value::SRational(r) => r.get(i).filter(|r| r.denom != 0).map(|r| r.to_f64()),
        _ => None,
    }?;
    v.is_finite().then_some(v)
}

fn uint(exif: &Exif, tag: Tag) -> Option<u32> {
    exif.get_field(tag, In::PRIMARY)?.value.get_uint(0)
}

/// Degrees/minutes/seconds + `N`/`S`/`E`/`W` ref → signed decimal degrees.
fn gps_coord(exif: &Exif, tag: Tag, ref_tag: Tag, negative: &str) -> Option<f64> {
    let d = rational(exif, tag, 0)?;
    let m = rational(exif, tag, 1).unwrap_or(0.0);
    let s = rational(exif, tag, 2).unwrap_or(0.0);
    let v = d + m / 60.0 + s / 3600.0;
    let neg = text(exif, ref_tag).is_some_and(|r| r.eq_ignore_ascii_case(negative));
    Some(if neg { -v } else { v })
}

/// `2025:01:25 21:23:05` → `2025-01-25T21:23:05`.
fn exif_datetime(s: &str) -> Option<String> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b':' || b[7] != b':' || b[10] != b' ' {
        return None;
    }
    let date = s[..10].replace(':', "-");
    let time = &s[11..19];
    let digits = date.chars().filter(char::is_ascii_digit).count()
        + time.chars().filter(char::is_ascii_digit).count();
    (digits == 14 && !date.starts_with("0000")).then(|| format!("{date}T{time}"))
}

/// Pure mapping of parsed EXIF to `MediaDetails`.
pub fn details_from_exif(exif: &Exif) -> MediaDetails {
    let lat = gps_coord(exif, Tag::GPSLatitude, Tag::GPSLatitudeRef, "S");
    let lon = gps_coord(exif, Tag::GPSLongitude, Tag::GPSLongitudeRef, "W");
    // (0, 0) is what some apps write when there is no fix.
    let (lat, lon) = match (lat, lon) {
        (Some(a), Some(o)) if a.abs() <= 90.0 && o.abs() <= 180.0 && (a, o) != (0.0, 0.0) => {
            (Some(a), Some(o))
        }
        _ => (None, None),
    };
    let alt_m = lat.and(rational(exif, Tag::GPSAltitude, 0)).map(|a| {
        if uint(exif, Tag::GPSAltitudeRef) == Some(1) {
            -a
        } else {
            a
        }
    });
    MediaDetails {
        make: text(exif, Tag::Make),
        model: text(exif, Tag::Model),
        lens: text(exif, Tag::LensModel),
        f_number: rational(exif, Tag::FNumber, 0).filter(|v| *v > 0.0),
        exposure_s: rational(exif, Tag::ExposureTime, 0).filter(|v| *v > 0.0),
        iso: uint(exif, Tag::PhotographicSensitivity).filter(|v| *v > 0),
        focal_mm: rational(exif, Tag::FocalLength, 0).filter(|v| *v > 0.0),
        focal_35mm: uint(exif, Tag::FocalLengthIn35mmFilm).filter(|v| *v > 0),
        lat,
        lon,
        alt_m,
        taken_local: text(exif, Tag::DateTimeOriginal).and_then(|s| exif_datetime(&s)),
        offset: text(exif, Tag::OffsetTimeOriginal),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exif::experimental::Writer;
    use exif::{Field, Rational};

    fn ascii(tag: Tag, s: &str) -> Field {
        Field {
            tag,
            ifd_num: In::PRIMARY,
            value: Value::Ascii(vec![s.as_bytes().to_vec()]),
        }
    }

    fn rat(tag: Tag, v: &[(u32, u32)]) -> Field {
        Field {
            tag,
            ifd_num: In::PRIMARY,
            value: Value::Rational(
                v.iter()
                    .map(|&(num, denom)| Rational { num, denom })
                    .collect(),
            ),
        }
    }

    fn short(tag: Tag, v: u16) -> Field {
        Field {
            tag,
            ifd_num: In::PRIMARY,
            value: Value::Short(vec![v]),
        }
    }

    fn byte(tag: Tag, v: u8) -> Field {
        Field {
            tag,
            ifd_num: In::PRIMARY,
            value: Value::Byte(vec![v]),
        }
    }

    /// A minimal JPEG (SOI, APP1 Exif, EOI) carrying `fields`.
    fn jpeg_with(fields: &[Field]) -> Vec<u8> {
        let mut w = Writer::new();
        for f in fields {
            w.push_field(f);
        }
        let mut tiff = Cursor::new(Vec::new());
        w.write(&mut tiff, false).unwrap();
        let mut payload = b"Exif\0\0".to_vec();
        payload.extend_from_slice(&tiff.into_inner());
        let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
        out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(&payload);
        out.extend_from_slice(&[0xFF, 0xD9]);
        out
    }

    fn pixel_fields(lat_ref: &str, lon_ref: &str, alt_ref: u8) -> Vec<Field> {
        vec![
            ascii(Tag::Make, "Google"),
            ascii(Tag::Model, "Pixel 8"),
            ascii(Tag::LensModel, "Pixel 8 back camera 6.9mm f/1.68"),
            rat(Tag::FNumber, &[(168, 100)]),
            rat(Tag::ExposureTime, &[(8333, 1_000_000)]),
            short(Tag::PhotographicSensitivity, 50),
            rat(Tag::FocalLength, &[(690, 100)]),
            short(Tag::FocalLengthIn35mmFilm, 24),
            ascii(Tag::DateTimeOriginal, "2025:01:25 21:23:05"),
            ascii(Tag::OffsetTimeOriginal, "+01:00"),
            ascii(Tag::GPSLatitudeRef, lat_ref),
            rat(Tag::GPSLatitude, &[(48, 1), (8, 1), (1339, 100)]),
            ascii(Tag::GPSLongitudeRef, lon_ref),
            rat(Tag::GPSLongitude, &[(11, 1), (34, 1), (3216, 100)]),
            byte(Tag::GPSAltitudeRef, alt_ref),
            rat(Tag::GPSAltitude, &[(519, 1)]),
        ]
    }

    #[test]
    fn maps_pixel_exif() {
        let d = details_from_head(&jpeg_with(&pixel_fields("N", "E", 0)));
        assert_eq!(d.make.as_deref(), Some("Google"));
        assert_eq!(d.model.as_deref(), Some("Pixel 8"));
        assert_eq!(d.lens.as_deref(), Some("Pixel 8 back camera 6.9mm f/1.68"));
        assert_eq!(d.f_number, Some(1.68));
        assert!((d.exposure_s.unwrap() - 0.008333).abs() < 1e-9);
        assert_eq!(d.iso, Some(50));
        assert_eq!(d.focal_mm, Some(6.9));
        assert_eq!(d.focal_35mm, Some(24));
        assert!((d.lat.unwrap() - 48.137_053).abs() < 1e-5);
        assert!((d.lon.unwrap() - 11.575_6).abs() < 1e-5);
        assert_eq!(d.alt_m, Some(519.0));
        assert_eq!(d.taken_local.as_deref(), Some("2025-01-25T21:23:05"));
        assert_eq!(d.offset.as_deref(), Some("+01:00"));
    }

    #[test]
    fn south_west_and_below_sea_level_are_negative() {
        let d = details_from_head(&jpeg_with(&pixel_fields("S", "W", 1)));
        assert!(d.lat.unwrap() < -48.0);
        assert!(d.lon.unwrap() < -11.0);
        assert_eq!(d.alt_m, Some(-519.0));
    }

    #[test]
    fn zero_gps_and_bad_values_are_none() {
        let d = details_from_head(&jpeg_with(&[
            ascii(Tag::GPSLatitudeRef, "N"),
            rat(Tag::GPSLatitude, &[(0, 1), (0, 1), (0, 1)]),
            ascii(Tag::GPSLongitudeRef, "E"),
            rat(Tag::GPSLongitude, &[(0, 1), (0, 1), (0, 1)]),
            rat(Tag::FNumber, &[(0, 0)]),
            ascii(Tag::DateTimeOriginal, "0000:00:00 00:00:00"),
            ascii(Tag::Make, "  "),
        ]));
        assert_eq!(d, MediaDetails::default());
    }

    #[test]
    fn no_exif_is_all_none() {
        assert_eq!(details_from_head(&[]), MediaDetails::default());
        assert_eq!(details_from_head(b"garbage"), MediaDetails::default());
        assert_eq!(
            details_from_head(&[0xFF, 0xD8, 0xFF, 0xD9]),
            MediaDetails::default()
        );
    }

    #[test]
    fn truncated_head_still_parses_app1() {
        let mut f = jpeg_with(&pixel_fields("N", "E", 0));
        f.truncate(f.len() - 2); // drop EOI, as in a 256 KiB head of a large file
        assert_eq!(details_from_head(&f).make.as_deref(), Some("Google"));
    }

    #[test]
    fn serializes_camel_case() {
        let v = serde_json::to_value(MediaDetails {
            f_number: Some(1.7),
            focal_35mm: Some(24),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(v["fNumber"], 1.7);
        assert_eq!(v["focal35mm"], 24);
        assert!(v["takenLocal"].is_null() && v["altM"].is_null() && v["exposureS"].is_null());
    }
}
