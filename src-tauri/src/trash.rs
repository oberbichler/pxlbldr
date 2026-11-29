//! Moving exported items to the phone's Android trash.
//!
//! Hard rule: only items whose copy was verified in THIS export run are eligible; a RAW+JPG
//! pair only when both members were verified; and every member must be unchanged on the
//! phone (sha256 + size) right before trashing. The only phone-side operation used is
//! `Device::trash` — nothing is ever deleted permanently.
use crate::device::Device;
use crate::export::run::{ExportReport, FileOutcome};
use crate::media::Entry;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashReport {
    /// Member ids that were moved to the trash (and confirmed).
    pub trashed: Vec<u64>,
    /// Key convention: entry-level skips (not verified, RAW pair incomplete, changed on the
    /// phone, phone unreachable) are keyed by `entry.id` (= primary member id); a failed or
    /// unconfirmed trash is keyed by the member id.
    pub skipped: Vec<(u64, String)>,
}

const NOT_VERIFIED: &str = "Nicht in diesem Export verifiziert";
const PAIR_INCOMPLETE: &str = "RAW-Paar nicht vollständig kopiert";
const CHANGED: &str = "Datei hat sich auf dem Handy geändert";
const UNREACHABLE: &str = "Handy nicht erreichbar";
const TRASH_FAILED: &str = "In den Papierkorb verschieben fehlgeschlagen";

/// Moves `id` to the trash and confirms it is there. Records the outcome in `out`.
async fn trash_one<D: Device>(dev: &D, id: u64, out: &mut TrashReport) {
    let result = match dev.trash(id).await {
        Err(e) => Err(e.to_string()),
        Ok(()) => match dev.is_trashed(id).await {
            Ok(true) => Ok(()),
            Ok(false) => Err("nicht im Papierkorb bestätigt".to_string()),
            Err(e) => Err(e.to_string()),
        },
    };
    match result {
        Ok(()) => out.trashed.push(id),
        Err(detail) => out.skipped.push((id, format!("{TRASH_FAILED}: {detail}"))),
    }
}

/// Checks that every member of `entry` is eligible; returns the reason to skip otherwise.
async fn check_entry<D: Device>(
    dev: &D,
    entry: &Entry,
    verified: &HashMap<u64, (&str, &str, u64)>,
) -> Result<(), String> {
    let n_verified = entry
        .members
        .iter()
        .filter(|id| verified.contains_key(id))
        .count();
    if n_verified == 0 {
        return Err(NOT_VERIFIED.to_string());
    }
    if n_verified < entry.members.len() {
        return Err(PAIR_INCOMPLETE.to_string());
    }
    for id in &entry.members {
        let (path, sha256, size) = verified[id];
        let info = dev
            .stat_hash(path)
            .await
            .map_err(|e| format!("{UNREACHABLE}: {e}"))?;
        if info.sha256 != sha256 || info.size != size {
            return Err(CHANGED.to_string());
        }
    }
    Ok(())
}

/// entries: the Entries the user selected; report: from run_export.
///
/// Per entry: all members must be `Verified` in `report`, and every member must still have
/// the verified sha256 and size on the phone; otherwise the whole entry is skipped (recorded
/// under the entry id). Only then each member is trashed and confirmed via `is_trashed`.
pub async fn trash_verified<D: Device>(
    dev: &D,
    entries: &[Entry],
    report: &ExportReport,
) -> TrashReport {
    // An id is eligible only if every result for it is Verified (any Failed disqualifies).
    let failed: HashSet<u64> = report
        .results
        .iter()
        .filter(|(_, o)| matches!(o, FileOutcome::Failed { .. }))
        .map(|(id, _)| *id)
        .collect();
    let verified: HashMap<u64, (&str, &str, u64)> = report
        .results
        .iter()
        .filter(|(id, _)| !failed.contains(id))
        .filter_map(|(id, o)| match o {
            FileOutcome::Verified {
                remote_path,
                sha256,
                size,
                ..
            } => Some((*id, (remote_path.as_str(), sha256.as_str(), *size))),
            FileOutcome::Failed { .. } => None,
        })
        .collect();
    let mut out = TrashReport::default();
    // Ids already handed to `trash` in this call: never trashed or reported twice.
    let mut attempted: HashSet<u64> = HashSet::new();
    for entry in entries {
        if entry.members.iter().all(|id| attempted.contains(id)) {
            continue;
        }
        match check_entry(dev, entry, &verified).await {
            Err(reason) => out.skipped.push((entry.id, reason)),
            Ok(()) => {
                for &id in &entry.members {
                    if attempted.insert(id) {
                        trash_one(dev, id, &mut out).await;
                    }
                }
            }
        }
    }
    out
}

/// Trash without verification (the UI shows a warning first).
pub async fn trash_items<D: Device>(dev: &D, member_ids: &[u64]) -> TrashReport {
    let mut out = TrashReport::default();
    let mut attempted: HashSet<u64> = HashSet::new();
    for &id in member_ids {
        if attempted.insert(id) {
            trash_one(dev, id, &mut out).await;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::fake::{FakeDevice, media};
    use crate::export::plan::plan_targets;
    use crate::export::run::run_export;
    use crate::media::build_entries;
    use chrono::Utc;
    use std::sync::atomic::AtomicBool;

    const MTIME: i64 = 1_732_870_000;
    const COVER: &str = "DCIM/Camera/PXL_20261129_1.RAW-01.COVER.jpg";
    const DNG: &str = "DCIM/Camera/PXL_20261129_1.RAW-02.ORIGINAL.dng";
    const A: &str = "DCIM/Camera/IMG_A.jpg";
    const B: &str = "DCIM/Camera/IMG_B.jpg";

    fn bytes(n: u8) -> Vec<u8> {
        (0..4_000u32).map(|i| (i as u8).wrapping_mul(n)).collect()
    }

    /// Phone with photos A (id 1), B (id 2) and a RAW pair COVER (id 3) + DNG (id 4).
    fn phone() -> FakeDevice {
        let d = FakeDevice::new();
        d.add(media(1, A), bytes(3), MTIME);
        d.add(media(2, B), bytes(5), MTIME + 1);
        d.add(media(3, COVER), bytes(7), MTIME + 2);
        d.add(media(4, DNG), bytes(9), MTIME + 3);
        d
    }

    struct Run {
        entries: Vec<Entry>,
        report: ExportReport,
        _tmp: tempfile::TempDir,
    }

    impl Run {
        fn entry(&self, member: u64) -> Entry {
            self.entries
                .iter()
                .find(|e| e.members.contains(&member))
                .unwrap()
                .clone()
        }
    }

    /// Real flow: list → entries → plan → run_export, exporting only `export_ids`.
    async fn export(d: &FakeDevice, export_ids: &[u64]) -> Run {
        let items = d.list_media().await.unwrap();
        let entries = build_entries(&items, &Utc);
        let day = chrono::NaiveDate::from_ymd_opt(2026, 11, 29).unwrap();
        let chosen: Vec<_> = items
            .iter()
            .filter(|m| export_ids.contains(&m.id))
            .map(|m| (m.clone(), day))
            .collect();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("pxlbldr-Export 2026-11-29 14-32");
        std::fs::create_dir(&dir).unwrap();
        let cancel = AtomicBool::new(false);
        let report = run_export(d, plan_targets(&chosen), &dir, &cancel, |_| {}).await;
        Run {
            entries,
            report,
            _tmp: tmp,
        }
    }

    fn reasons(r: &TrashReport) -> Vec<(u64, &str)> {
        r.skipped.iter().map(|(id, s)| (*id, s.as_str())).collect()
    }

    #[tokio::test]
    async fn all_verified_are_trashed() {
        let d = phone();
        let run = export(&d, &[1, 2, 3, 4]).await;
        let r = trash_verified(&d, &run.entries, &run.report).await;
        assert!(r.skipped.is_empty(), "{:?}", r.skipped);
        let mut t = r.trashed.clone();
        t.sort_unstable();
        assert_eq!(t, vec![1, 2, 3, 4]);
        assert_eq!(d.trashed_ids(), vec![1, 2, 3, 4]);
    }

    #[tokio::test]
    async fn raw_pair_with_failed_dng_is_not_trashed() {
        let d = phone();
        d.fail_pull(DNG);
        let run = export(&d, &[1, 3, 4]).await;
        let pair = run.entry(4);
        let r = trash_verified(&d, &[run.entry(1), pair.clone()], &run.report).await;
        assert_eq!(r.trashed, vec![1]);
        assert_eq!(
            reasons(&r),
            vec![(pair.id, "RAW-Paar nicht vollständig kopiert")]
        );
        assert_eq!(d.trashed_ids(), vec![1]);
    }

    #[tokio::test]
    async fn modified_after_export_is_not_trashed() {
        let d = phone();
        let run = export(&d, &[1, 2]).await;
        d.modify(A, b"edited on the phone".to_vec());
        let r = trash_verified(&d, &[run.entry(1), run.entry(2)], &run.report).await;
        assert_eq!(r.trashed, vec![2]);
        assert_eq!(
            reasons(&r),
            vec![(1, "Datei hat sich auf dem Handy geändert")]
        );
        assert_eq!(d.trashed_ids(), vec![2]);
    }

    #[tokio::test]
    async fn modified_second_member_blocks_whole_pair() {
        let d = phone();
        let run = export(&d, &[3, 4]).await;
        let mut changed = bytes(9);
        changed[0] ^= 0xFF; // same size, different hash
        d.modify(DNG, changed);
        let pair = run.entry(4);
        let r = trash_verified(&d, std::slice::from_ref(&pair), &run.report).await;
        assert!(r.trashed.is_empty());
        assert_eq!(
            reasons(&r),
            vec![(pair.id, "Datei hat sich auf dem Handy geändert")]
        );
        assert!(d.trashed_ids().is_empty());
    }

    #[tokio::test]
    async fn item_not_in_report_is_not_trashed() {
        let d = phone();
        let run = export(&d, &[1]).await;
        let pair = run.entry(4);
        let r = trash_verified(&d, &[run.entry(1), run.entry(2), pair.clone()], &run.report).await;
        assert_eq!(r.trashed, vec![1]);
        assert_eq!(
            reasons(&r),
            vec![
                (2, "Nicht in diesem Export verifiziert"),
                (pair.id, "Nicht in diesem Export verifiziert"),
            ]
        );
        assert_eq!(d.trashed_ids(), vec![1]);
    }

    #[tokio::test]
    async fn failed_single_export_is_not_trashed() {
        let d = phone();
        d.corrupt_pull(A);
        let run = export(&d, &[1]).await;
        let r = trash_verified(&d, &[run.entry(1)], &run.report).await;
        assert!(r.trashed.is_empty());
        assert_eq!(reasons(&r), vec![(1, "Nicht in diesem Export verifiziert")]);
        assert!(d.trashed_ids().is_empty());
    }

    #[tokio::test]
    async fn unreachable_phone_skips_entry() {
        let d = phone();
        let run = export(&d, &[1]).await;
        let mut report = run.report.clone();
        if let FileOutcome::Verified { remote_path, .. } = &mut report.results[0].1 {
            *remote_path = "DCIM/Camera/gone.jpg".into();
        }
        let r = trash_verified(&d, &[run.entry(1)], &report).await;
        assert!(r.trashed.is_empty());
        assert_eq!(r.skipped.len(), 1);
        assert_eq!(r.skipped[0].0, 1);
        assert!(
            r.skipped[0].1.starts_with("Handy nicht erreichbar: "),
            "{}",
            r.skipped[0].1
        );
        assert!(d.trashed_ids().is_empty());
    }

    #[tokio::test]
    async fn trash_failure_is_reported_per_member() {
        let d = phone();
        let run = export(&d, &[3, 4]).await;
        d.fail_trash(4);
        let pair = run.entry(4);
        let r = trash_verified(&d, std::slice::from_ref(&pair), &run.report).await;
        assert_eq!(r.trashed, vec![3]);
        assert_eq!(r.skipped.len(), 1);
        assert_eq!(r.skipped[0].0, 4);
        assert!(
            r.skipped[0]
                .1
                .starts_with("In den Papierkorb verschieben fehlgeschlagen: "),
            "{}",
            r.skipped[0].1
        );
        assert_eq!(d.trashed_ids(), vec![3]);
    }

    #[tokio::test]
    async fn unconfirmed_trash_is_reported() {
        let d = phone();
        let run = export(&d, &[1]).await;
        d.silent_trash(1);
        let r = trash_verified(&d, &[run.entry(1)], &run.report).await;
        assert!(r.trashed.is_empty());
        assert_eq!(r.skipped.len(), 1);
        assert!(
            r.skipped[0]
                .1
                .starts_with("In den Papierkorb verschieben fehlgeschlagen: ")
        );
    }

    #[tokio::test]
    async fn cancelled_run_still_trashes_only_verified() {
        let d = phone();
        let items = d.list_media().await.unwrap();
        let entries = build_entries(&items, &Utc);
        let day = chrono::NaiveDate::from_ymd_opt(2026, 11, 29).unwrap();
        let chosen: Vec<_> = items.iter().map(|m| (m.clone(), day)).collect();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("export");
        std::fs::create_dir(&dir).unwrap();
        let cancel = AtomicBool::new(false);
        let report = run_export(&d, plan_targets(&chosen), &dir, &cancel, |p| {
            if p.done == 1 {
                cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        })
        .await;
        assert!(report.cancelled);
        let verified: Vec<u64> = report
            .results
            .iter()
            .filter(|(_, o)| matches!(o, crate::export::run::FileOutcome::Verified { .. }))
            .map(|(id, _)| *id)
            .collect();
        let r = trash_verified(&d, &entries, &report).await;
        let mut t = r.trashed.clone();
        t.sort_unstable();
        // Only single-member entries can be fully verified after one file.
        assert!(t.iter().all(|id| verified.contains(id)));
        assert_eq!(d.trashed_ids(), t);
        assert_eq!(r.skipped.len() + t.len(), entries.len());
    }

    #[tokio::test]
    async fn id_with_any_failed_result_is_not_eligible() {
        let d = phone();
        let run = export(&d, &[1, 3, 4]).await;
        let mut report = run.report.clone();
        report
            .results
            .push((1, FileOutcome::Failed { reason: "x".into() }));
        report
            .results
            .insert(0, (4, FileOutcome::Failed { reason: "x".into() }));
        let pair = run.entry(4);
        let r = trash_verified(&d, &[run.entry(1), pair.clone()], &report).await;
        assert!(r.trashed.is_empty(), "{:?}", r.trashed);
        assert_eq!(
            reasons(&r),
            vec![
                (1, "Nicht in diesem Export verifiziert"),
                (pair.id, "RAW-Paar nicht vollständig kopiert"),
            ]
        );
        assert!(d.trashed_ids().is_empty());
    }

    #[tokio::test]
    async fn each_id_is_trashed_at_most_once() {
        let d = phone();
        let run = export(&d, &[1, 3, 4]).await;
        let pair = run.entry(4);
        let entries = [run.entry(1), pair.clone(), run.entry(1), pair];
        let r = trash_verified(&d, &entries, &run.report).await;
        let mut t = r.trashed.clone();
        t.sort_unstable();
        assert_eq!(t, vec![1, 3, 4]);
        assert!(r.skipped.is_empty(), "{:?}", r.skipped);
        assert_eq!(d.trashed_ids(), vec![1, 3, 4]);

        let r = trash_items(&d, &[2, 2]).await;
        assert_eq!(r.trashed, vec![2]);
        assert!(r.skipped.is_empty());
    }

    #[tokio::test]
    async fn trash_items_trashes_without_verification() {
        let d = phone();
        d.fail_trash(2);
        let r = trash_items(&d, &[1, 2, 3]).await;
        assert_eq!(r.trashed, vec![1, 3]);
        assert_eq!(r.skipped.len(), 1);
        assert_eq!(r.skipped[0].0, 2);
        assert!(
            r.skipped[0]
                .1
                .starts_with("In den Papierkorb verschieben fehlgeschlagen: ")
        );
        assert_eq!(d.trashed_ids(), vec![1, 3]);
    }

    #[test]
    fn report_serializes_camel_case() {
        let r = TrashReport {
            trashed: vec![1],
            skipped: vec![(2, "x".into())],
        };
        assert_eq!(
            serde_json::to_string(&r).unwrap(),
            r#"{"trashed":[1],"skipped":[[2,"x"]]}"#
        );
    }
}
