//! Export layout templates in `strftime` style: `%Y/%Y-%m-%d/%N` → `2026/2026-11-29/PXL_…`.
//!
//! `/` separates folders, the last segment is the file name; the original extension is always
//! appended. Values are sanitised so a template can never leave the export folder.

use crate::device::RawMedia;
use chrono::{Datelike, NaiveDateTime, Timelike};
use serde::Serialize;
use std::path::PathBuf;

pub const DEFAULT_TEMPLATE: &str = "%Y/%Y-%m-%d/%N";

/// Longest folder or file stem (bytes); leaves room for `_N`, the extension and the temp name.
const MAX_SEGMENT: usize = 180;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TokenGroup {
    Date,
    File,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenInfo {
    pub token: char,
    pub label: &'static str,
    pub hint: Option<&'static str>,
    pub group: TokenGroup,
}

const fn tok(token: char, label: &'static str, group: TokenGroup) -> TokenInfo {
    TokenInfo {
        token,
        label,
        hint: None,
        group,
    }
}

/// All placeholders, in display order.
pub const TOKENS: &[TokenInfo] = &[
    tok('Y', "Jahr, vierstellig", TokenGroup::Date),
    tok('y', "Jahr, zweistellig", TokenGroup::Date),
    tok('m', "Monat, zweistellig", TokenGroup::Date),
    tok('B', "Monatsname", TokenGroup::Date),
    tok('b', "Monatsname, kurz", TokenGroup::Date),
    tok('d', "Tag im Monat", TokenGroup::Date),
    tok('A', "Wochentag", TokenGroup::Date),
    tok('a', "Wochentag, kurz", TokenGroup::Date),
    tok('j', "Tag im Jahr", TokenGroup::Date),
    tok('W', "Kalenderwoche (ISO)", TokenGroup::Date),
    tok('H', "Stunde (00–23)", TokenGroup::Date),
    tok('M', "Minute", TokenGroup::Date),
    tok('S', "Sekunde", TokenGroup::Date),
    TokenInfo {
        token: 'N',
        label: "Originalname ohne Endung",
        hint: Some("Die Endung (.jpg, .mp4, …) wird immer angehängt."),
        group: TokenGroup::File,
    },
    TokenInfo {
        token: 'Q',
        label: "Quelle auf dem Handy",
        hint: Some("Wie in der Seitenleiste, z. B. Kamera oder WhatsApp Bilder."),
        group: TokenGroup::File,
    },
    TokenInfo {
        token: 'T',
        label: "Art",
        hint: Some("Foto, Video oder Screenshot."),
        group: TokenGroup::File,
    },
];

const MONTHS: [&str; 12] = [
    "Januar",
    "Februar",
    "März",
    "April",
    "Mai",
    "Juni",
    "Juli",
    "August",
    "September",
    "Oktober",
    "November",
    "Dezember",
];
const MONTHS_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mär", "Apr", "Mai", "Jun", "Jul", "Aug", "Sep", "Okt", "Nov", "Dez",
];
const WEEKDAYS: [&str; 7] = [
    "Montag",
    "Dienstag",
    "Mittwoch",
    "Donnerstag",
    "Freitag",
    "Samstag",
    "Sonntag",
];
const WEEKDAYS_SHORT: [&str; 7] = ["Mo", "Di", "Mi", "Do", "Fr", "Sa", "So"];

/// What a template is rendered for: one file on the phone.
#[derive(Debug, Clone)]
pub struct Sample<'a> {
    /// Capture time (local), falling back to the modification time.
    pub when: NaiveDateTime,
    /// File name including extension.
    pub name: &'a str,
    /// MediaStore `relative_path`.
    pub rel_dir: &'a str,
    pub mime: &'a str,
}

impl<'a> Sample<'a> {
    pub fn of(m: &'a RawMedia, when: NaiveDateTime) -> Self {
        Sample {
            when,
            name: &m.name,
            rel_dir: &m.rel_dir,
            mime: &m.mime,
        }
    }
}

/// German group name for a MediaStore `relative_path` (mirrors `sourceGroup` in `src/lib/sources.ts`).
pub fn source_group(rel_dir: &str) -> String {
    let dir = rel_dir.trim_end_matches('/');
    let named = if dir.contains("Screenshots") {
        "Screenshots"
    } else if dir == "DCIM/Camera" {
        "Kamera"
    } else if dir == "DCIM/PhotosEditor" {
        "Bearbeitet"
    } else if dir.ends_with("WhatsApp Images") {
        "WhatsApp Bilder"
    } else if dir.ends_with("WhatsApp Video") {
        "WhatsApp Videos"
    } else if dir.ends_with("WhatsApp Animated Gifs") {
        "WhatsApp GIFs"
    } else if dir == "Pictures/WhatsApp" {
        "WhatsApp (gespeichert)"
    } else if dir == "Download" || dir.starts_with("Download/") {
        "Downloads"
    } else if dir == "Movies" {
        "Filme"
    } else if dir == "Pictures" {
        "Bilder"
    } else {
        let last = &dir[dir.rfind('/').map_or(0, |i| i + 1)..];
        return if last.is_empty() {
            "Speicher".into()
        } else {
            last.into()
        };
    };
    named.into()
}

fn kind_label(s: &Sample) -> &'static str {
    if s.mime.starts_with("video/") {
        "Video"
    } else if s.rel_dir.contains("Screenshots") {
        "Screenshot"
    } else {
        "Foto"
    }
}

/// Value of placeholder `%c` for `s`; `None` for unknown placeholders.
pub fn token_value(c: char, s: &Sample) -> Option<String> {
    let d = s.when;
    let wd = d.weekday().num_days_from_monday() as usize;
    let m0 = d.month0() as usize;
    Some(match c {
        'Y' => format!("{:04}", d.year()),
        'y' => format!("{:02}", d.year().rem_euclid(100)),
        'm' => format!("{:02}", d.month()),
        'B' => MONTHS[m0].into(),
        'b' => MONTHS_SHORT[m0].into(),
        'd' => format!("{:02}", d.day()),
        'A' => WEEKDAYS[wd].into(),
        'a' => WEEKDAYS_SHORT[wd].into(),
        'j' => format!("{:03}", d.ordinal()),
        'W' => format!("{:02}", d.iso_week().week()),
        'H' => format!("{:02}", d.hour()),
        'M' => format!("{:02}", d.minute()),
        'S' => format!("{:02}", d.second()),
        'N' => crate::export::plan::split_ext(s.name).0.into(),
        'Q' => source_group(s.rel_dir),
        'T' => kind_label(s).into(),
        _ => return None,
    })
}

fn is_known(c: char) -> bool {
    TOKENS.iter().any(|t| t.token == c)
}

/// Characters that never belong in a path segment on macOS (Finder shows `:` as `/`).
fn forbidden(c: char) -> bool {
    c == ':' || c == '\\' || c.is_control()
}

/// Checks a template; the error is a German sentence for the settings dialog.
pub fn validate(template: &str) -> Result<(), String> {
    if template.trim().is_empty() {
        return Err("Die Vorlage ist leer.".into());
    }
    if template.starts_with('/') {
        return Err("Die Vorlage darf nicht mit „/“ beginnen.".into());
    }
    if template.ends_with('/') {
        return Err("Nach dem letzten „/“ fehlt der Dateiname.".into());
    }
    let mut chars = template.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            match chars.next() {
                None => return Err("Nach „%“ fehlt der Platzhalter.".into()),
                Some('%') => {}
                Some(p) if is_known(p) => {}
                Some(p) => return Err(format!("Unbekannter Platzhalter „%{p}“.")),
            }
        } else if forbidden(c) {
            return Err(format!(
                "Das Zeichen „{}“ ist nicht erlaubt.",
                c.escape_default()
            ));
        }
    }
    for seg in template.split('/') {
        if seg.trim().is_empty() {
            return Err("Leere Ordnerebene („//“).".into());
        }
        if seg.trim() == "." || seg.trim() == ".." {
            return Err("„.“ und „..“ sind als Ordnername nicht erlaubt.".into());
        }
    }
    Ok(())
}

/// Replaces characters a value must not contribute (it could otherwise add folder levels).
fn clean_value(v: &str) -> String {
    v.chars()
        .map(|c| if c == '/' || forbidden(c) { '-' } else { c })
        .collect()
}

/// Trims whitespace and leading dots (hidden files) and caps the length at a char boundary.
fn finish_segment(seg: &str) -> String {
    let s = seg.trim().trim_start_matches('.').trim();
    let mut end = s.len().min(MAX_SEGMENT);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    let s = s[..end].trim_end();
    if s.is_empty() { "_".into() } else { s.into() }
}

/// Renders `template` for `s`: relative path with the original extension appended.
pub fn render(template: &str, s: &Sample) -> Result<PathBuf, String> {
    validate(template)?;
    let mut path = PathBuf::new();
    let segments: Vec<&str> = template.split('/').collect();
    for (i, seg) in segments.iter().enumerate() {
        let mut out = String::new();
        let mut chars = seg.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('%') => out.push('%'),
                Some(p) => out.push_str(&clean_value(&token_value(p, s).unwrap_or_default())),
                None => {}
            }
        }
        let mut seg = finish_segment(&out);
        if i == segments.len() - 1 {
            seg.push_str(crate::export::plan::split_ext(s.name).1);
        }
        path.push(seg);
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn sample<'a>(name: &'a str, dir: &'a str, mime: &'a str) -> Sample<'a> {
        Sample {
            when: NaiveDate::from_ymd_opt(2026, 3, 1)
                .unwrap()
                .and_hms_opt(7, 5, 9)
                .unwrap(),
            name,
            rel_dir: dir,
            mime,
        }
    }

    fn cam() -> Sample<'static> {
        sample("PXL_20260301_070509123.jpg", "DCIM/Camera/", "image/jpeg")
    }

    fn r(t: &str, s: &Sample) -> String {
        render(t, s).unwrap().to_string_lossy().into_owned()
    }

    #[test]
    fn default_layout_matches_previous_fixed_layout() {
        assert_eq!(
            r(DEFAULT_TEMPLATE, &cam()),
            "2026/2026-03-01/PXL_20260301_070509123.jpg"
        );
    }

    #[test]
    fn all_tokens() {
        let s = cam();
        let v = |c| token_value(c, &s).unwrap();
        assert_eq!(v('Y'), "2026");
        assert_eq!(v('y'), "26");
        assert_eq!(v('m'), "03");
        assert_eq!(v('B'), "März");
        assert_eq!(v('b'), "Mär");
        assert_eq!(v('d'), "01");
        assert_eq!(v('A'), "Sonntag");
        assert_eq!(v('a'), "So");
        assert_eq!(v('j'), "060");
        assert_eq!(v('W'), "09");
        assert_eq!(v('H'), "07");
        assert_eq!(v('M'), "05");
        assert_eq!(v('S'), "09");
        assert_eq!(v('N'), "PXL_20260301_070509123");
        assert_eq!(v('Q'), "Kamera");
        assert_eq!(v('T'), "Foto");
        for t in TOKENS {
            assert!(token_value(t.token, &s).is_some(), "{}", t.token);
        }
        assert_eq!(token_value('x', &s), None);
    }

    #[test]
    fn kinds_and_sources() {
        let v = sample("VID_1.mp4", "DCIM/Camera/", "video/mp4");
        assert_eq!(token_value('T', &v).unwrap(), "Video");
        let sc = sample("S.png", "Pictures/Screenshots/", "image/png");
        assert_eq!(token_value('T', &sc).unwrap(), "Screenshot");
        assert_eq!(token_value('Q', &sc).unwrap(), "Screenshots");
        let wa = sample(
            "IMG-1.jpg",
            "Android/media/com.whatsapp/WhatsApp/Media/WhatsApp Images/",
            "image/jpeg",
        );
        assert_eq!(token_value('Q', &wa).unwrap(), "WhatsApp Bilder");
        assert_eq!(source_group("Pictures/Urlaub/"), "Urlaub");
        assert_eq!(source_group(""), "Speicher");
    }

    #[test]
    fn literal_text_percent_and_flat_names() {
        assert_eq!(
            r("Fotos %Y/%Y-%m-%d %H.%M.%S 100%%", &cam()),
            "Fotos 2026/2026-03-01 07.05.09 100%.jpg"
        );
        assert_eq!(
            r("%Q/%B %Y/%N", &cam()),
            "Kamera/März 2026/PXL_20260301_070509123.jpg"
        );
    }

    #[test]
    fn extension_kept_from_last_dot() {
        let s = sample(
            "PXL_1.RAW-02.ORIGINAL.dng",
            "DCIM/Camera/",
            "image/x-adobe-dng",
        );
        assert_eq!(r("%Y-%m-%d", &s), "2026-03-01.dng");
        let s = sample("README", "DCIM/", "image/jpeg");
        assert_eq!(r("%N", &s), "README");
    }

    #[test]
    fn invalid_templates() {
        for t in [
            "", "  ", "/abs/%N", "%Y/", "%Y//%N", "../%N", "%Y/./%N", "%", "%Y %x", "a:b", "a\\b",
            "a\tb",
        ] {
            assert!(validate(t).is_err(), "{t:?} should be rejected");
            assert!(render(t, &cam()).is_err());
        }
        assert!(validate("%Y/%m/%N").is_ok());
        assert!(validate("Fotos").is_ok());
    }

    #[test]
    fn values_cannot_escape_or_hide() {
        // A value with "/" or ":" never adds a level.
        let s = sample("a:b.jpg", "x/", "image/jpeg");
        assert_eq!(r("%N", &s), "a-b.jpg");
        let s = sample("..jpg", "x/", "image/jpeg");
        // stem "." → leading dots removed → placeholder name
        assert_eq!(r("%N", &s), "_.jpg");
        let s = sample(".hidden.jpg", "x/", "image/jpeg");
        assert_eq!(r("%N", &s), "hidden.jpg");
    }

    #[test]
    fn long_segments_are_capped_on_char_boundary() {
        let long = format!("{}.jpg", "ä".repeat(200));
        let s = sample(&long, "x/", "image/jpeg");
        let p = render("%N", &s).unwrap();
        let name = p.to_str().unwrap();
        assert!(name.len() <= MAX_SEGMENT + 4);
        assert!(name.ends_with(".jpg"));
    }

    #[test]
    fn source_group_matches_frontend_table() {
        // Same cases as `src/lib/sources.test.ts`.
        let wa = "Android/media/com.whatsapp/WhatsApp/Media/";
        let cases = [
            ("DCIM/Camera/".to_string(), "Kamera"),
            ("DCIM/PhotosEditor/".into(), "Bearbeitet"),
            ("Pictures/Screenshots/".into(), "Screenshots"),
            ("DCIM/Screenshots/".into(), "Screenshots"),
            (format!("{wa}WhatsApp Images/"), "WhatsApp Bilder"),
            (format!("{wa}WhatsApp Video/"), "WhatsApp Videos"),
            (format!("{wa}WhatsApp Animated Gifs/"), "WhatsApp GIFs"),
            ("Pictures/WhatsApp/".into(), "WhatsApp (gespeichert)"),
            ("Download/".into(), "Downloads"),
            ("Download/Foxit/Debug_Thumbnail/".into(), "Downloads"),
            ("Movies/".into(), "Filme"),
            ("Pictures/".into(), "Bilder"),
            ("Pictures/Kleinanzeigen/".into(), "Kleinanzeigen"),
            ("DCIM/".into(), "DCIM"),
            ("DCIM".into(), "DCIM"),
            ("".into(), "Speicher"),
        ];
        for (dir, name) in cases {
            assert_eq!(source_group(&dir), name, "{dir}");
        }
    }
}
