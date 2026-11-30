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
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashReport {
    /// Member ids that were moved to the trash (and confirmed).
    pub trashed: Vec<u64>,
    /// Key convention: entry-level skips (not verified, RAW pair incomplete, changed on the
    /// phone, phone unreachable) are keyed by `entry.id` (= primary member id); a failed or
    /// unconfirmed trash is keyed by the member id.
    pub skipped: Vec<(u64, String)>,
    /// The user cancelled: items after the cancel point were not touched (and not listed).
    pub cancelled: bool,
}

/// `trash-progress` payload. Counts files (member ids): a RAW pair counts twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashProgress {
    pub done: usize,
    pub total: usize,
}

const NOT_VERIFIED: &str = "Nicht in diesem Export verifiziert";
const PAIR_INCOMPLETE: &str = "RAW-Paar nicht vollständig kopiert";
const CHANGED: &str = "Datei hat sich auf dem Handy geändert";
const UNREACHABLE: &str = "Handy nicht erreichbar";
const TRASH_FAILED: &str = "In den Papierkorb verschieben fehlgeschlagen";

/// Entries per batch. A batch runs its per-item updates concurrently and confirms them all with
/// ONE `content query` (each `content` call starts a JVM on the phone, ~1.3 s) instead of one
/// query per file. It is also the granularity of cancel and progress.
const BATCH_ENTRIES: usize = 24;
/// Files per `stat_hash_many` shell call (keeps the command well below adb's limits).
const STAT_CHUNK: usize = 32;

/// Moves `ids` to the trash in one call and confirms each id separately. Records outcomes.
async fn trash_confirm<D: Device>(dev: &D, ids: &[u64], out: &mut TrashReport) {
    if ids.is_empty() {
        return;
    }
    // An error may still have trashed some rows: the query below is the source of truth.
    let update_err = dev.trash_many(ids).await.err().map(|e| e.to_string());
    match dev.remaining(ids).await {
        Ok(left) => {
            for &id in ids {
                if left.contains(&id) {
                    let detail = update_err
                        .clone()
                        .unwrap_or_else(|| "nicht im Papierkorb bestätigt".to_string());
                    out.skipped.push((id, format!("{TRASH_FAILED}: {detail}")));
                } else {
                    out.trashed.push(id);
                }
            }
        }
        Err(e) => {
            let detail = update_err.unwrap_or_else(|| e.to_string());
            for &id in ids {
                out.skipped.push((id, format!("{TRASH_FAILED}: {detail}")));
            }
        }
    }
}

/// Local part of the eligibility check: every member verified in this export.
fn check_verified(entry: &Entry, verified: &HashMap<u64, (&str, &str, u64)>) -> Result<(), String> {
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
    Ok(())
}

/// Phone part: every member still has the verified sha256 and size (batched shell calls).
/// One result per entry, in order.
async fn check_unchanged<D: Device>(
    dev: &D,
    entries: &[&Entry],
    verified: &HashMap<u64, (&str, &str, u64)>,
) -> Vec<Result<(), String>> {
    let members: Vec<u64> = entries
        .iter()
        .flat_map(|e| e.members.iter().copied())
        .collect();
    let mut infos = Vec::with_capacity(members.len());
    for chunk in members.chunks(STAT_CHUNK) {
        let paths: Vec<&str> = chunk.iter().map(|id| verified[id].0).collect();
        infos.extend(dev.stat_hash_many(&paths).await);
    }
    let mut infos = infos.into_iter();
    entries
        .iter()
        .map(|entry| {
            let mut res = Ok(());
            for id in &entry.members {
                let (_, sha256, size) = verified[id];
                let r = match infos.next() {
                    Some(Ok(info)) if info.sha256 == sha256 && info.size == size => Ok(()),
                    Some(Ok(_)) => Err(CHANGED.to_string()),
                    Some(Err(e)) => Err(format!("{UNREACHABLE}: {e}")),
                    None => Err(UNREACHABLE.to_string()),
                };
                if res.is_ok() {
                    res = r;
                }
            }
            res
        })
        .collect()
}

/// Number of distinct member ids in `entries`.
fn count_members(entries: &[Entry]) -> usize {
    entries
        .iter()
        .flat_map(|e| e.members.iter())
        .collect::<HashSet<_>>()
        .len()
}

/// entries: the Entries the user selected; report: from run_export.
///
/// Per entry: all members must be `Verified` in `report`, and every member must still have
/// the verified sha256 and size on the phone; otherwise the whole entry is skipped (recorded
/// under the entry id). Only then each member is trashed and confirmed via `is_trashed`.
///
/// Works in batches of entries (see `BATCH_ENTRIES`): `cancel` is checked before each batch, so
/// an entry (e.g. a RAW pair) is never split by a cancel; `on_progress` is called once up front
/// and after each batch.
pub async fn trash_verified<D: Device>(
    dev: &D,
    entries: &[Entry],
    report: &ExportReport,
    cancel: &AtomicBool,
    on_progress: impl FnMut(TrashProgress),
) -> TrashReport {
    trash_verified_in(dev, entries, report, cancel, on_progress, BATCH_ENTRIES).await
}

async fn trash_verified_in<D: Device>(
    dev: &D,
    entries: &[Entry],
    report: &ExportReport,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(TrashProgress),
    batch: usize,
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
    // Ids processed (trashed, failed or skipped) — for progress only.
    let mut processed: HashSet<u64> = HashSet::new();
    let total = count_members(entries);
    on_progress(TrashProgress { done: 0, total });
    for chunk in entries.chunks(batch.max(1)) {
        if cancel.load(Ordering::SeqCst) {
            out.cancelled = true;
            break;
        }
        let mut local_ok: Vec<&Entry> = Vec::new();
        let mut seen: HashSet<u64> = HashSet::new();
        for entry in chunk {
            // Duplicates (already handled in this call or this batch) are ignored.
            if entry
                .members
                .iter()
                .all(|id| attempted.contains(id) || seen.contains(id))
            {
                continue;
            }
            seen.extend(entry.members.iter().copied());
            match check_verified(entry, &verified) {
                Err(reason) => out.skipped.push((entry.id, reason)),
                Ok(()) => local_ok.push(entry),
            }
        }
        let mut ids: Vec<u64> = Vec::new();
        let checks = check_unchanged(dev, &local_ok, &verified).await;
        for (entry, check) in local_ok.iter().zip(checks) {
            match check {
                Err(reason) => out.skipped.push((entry.id, reason)),
                Ok(()) => ids.extend(
                    entry
                        .members
                        .iter()
                        .copied()
                        .filter(|id| attempted.insert(*id)),
                ),
            }
        }
        trash_confirm(dev, &ids, &mut out).await;
        processed.extend(chunk.iter().flat_map(|e| e.members.iter().copied()));
        on_progress(TrashProgress {
            done: processed.len(),
            total,
        });
    }
    out
}

/// Trash without verification (the UI shows a warning first). `groups` are the member ids per
/// entry. Works in batches of groups: `cancel` is checked before each batch, so a RAW pair is
/// never split by a cancel. `on_progress` counts files and is called once up front and after
/// each batch.
pub async fn trash_items<D: Device>(
    dev: &D,
    groups: &[Vec<u64>],
    cancel: &AtomicBool,
    on_progress: impl FnMut(TrashProgress),
) -> TrashReport {
    trash_items_in(dev, groups, cancel, on_progress, BATCH_ENTRIES).await
}

async fn trash_items_in<D: Device>(
    dev: &D,
    groups: &[Vec<u64>],
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(TrashProgress),
    batch: usize,
) -> TrashReport {
    let mut out = TrashReport::default();
    let mut attempted: HashSet<u64> = HashSet::new();
    let total = groups.iter().flatten().collect::<HashSet<_>>().len();
    on_progress(TrashProgress { done: 0, total });
    for chunk in groups.chunks(batch.max(1)) {
        if cancel.load(Ordering::SeqCst) {
            out.cancelled = true;
            break;
        }
        let ids: Vec<u64> = chunk
            .iter()
            .flatten()
            .copied()
            .filter(|id| attempted.insert(*id))
            .collect();
        trash_confirm(dev, &ids, &mut out).await;
        on_progress(TrashProgress {
            done: attempted.len(),
            total,
        });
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

    /// `trash_verified` without cancel and progress.
    async fn verified(d: &FakeDevice, entries: &[Entry], report: &ExportReport) -> TrashReport {
        trash_verified(d, entries, report, &AtomicBool::new(false), |_| {}).await
    }

    /// `trash_items` without cancel and progress, one group per id.
    async fn items(d: &FakeDevice, ids: &[u64]) -> TrashReport {
        let groups: Vec<Vec<u64>> = ids.iter().map(|&id| vec![id]).collect();
        trash_items(d, &groups, &AtomicBool::new(false), |_| {}).await
    }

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
        let day = chrono::NaiveDate::from_ymd_opt(2026, 11, 29)
            .unwrap()
            .and_hms_opt(12, 0, 0)
            .unwrap();
        let chosen: Vec<_> = items
            .iter()
            .filter(|m| export_ids.contains(&m.id))
            .map(|m| (m.clone(), day))
            .collect();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("pxlbldr-Export 2026-11-29 14-32");
        std::fs::create_dir(&dir).unwrap();
        let cancel = AtomicBool::new(false);
        let report = run_export(
            d,
            plan_targets(&chosen, crate::export::template::DEFAULT_TEMPLATE).unwrap(),
            &dir,
            &cancel,
            |_| {},
        )
        .await;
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
        let r = verified(&d, &run.entries, &run.report).await;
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
        let r = verified(&d, &[run.entry(1), pair.clone()], &run.report).await;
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
        let r = verified(&d, &[run.entry(1), run.entry(2)], &run.report).await;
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
        let r = verified(&d, std::slice::from_ref(&pair), &run.report).await;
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
        let r = verified(&d, &[run.entry(1), run.entry(2), pair.clone()], &run.report).await;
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
        let r = verified(&d, &[run.entry(1)], &run.report).await;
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
        let r = verified(&d, &[run.entry(1)], &report).await;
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
        let r = verified(&d, std::slice::from_ref(&pair), &run.report).await;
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
        let r = verified(&d, &[run.entry(1)], &run.report).await;
        assert!(r.trashed.is_empty());
        assert_eq!(r.skipped.len(), 1);
        assert!(
            r.skipped[0]
                .1
                .starts_with("In den Papierkorb verschieben fehlgeschlagen: ")
        );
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
        let r = verified(&d, &[run.entry(1), pair.clone()], &report).await;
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
        let r = verified(&d, &entries, &run.report).await;
        let mut t = r.trashed.clone();
        t.sort_unstable();
        assert_eq!(t, vec![1, 3, 4]);
        assert!(r.skipped.is_empty(), "{:?}", r.skipped);
        assert_eq!(d.trashed_ids(), vec![1, 3, 4]);

        let r = items(&d, &[2, 2]).await;
        assert_eq!(r.trashed, vec![2]);
        assert!(r.skipped.is_empty());
    }

    #[tokio::test]
    async fn trash_items_trashes_without_verification() {
        let d = phone();
        d.fail_trash(2);
        let r = items(&d, &[1, 2, 3]).await;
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

    #[tokio::test]
    async fn progress_is_reported_per_entry_and_per_item() {
        let d = phone();
        let run = export(&d, &[1, 2, 3, 4]).await;
        let mut seen = Vec::new();
        let entries = [run.entry(1), run.entry(4), run.entry(2)];
        let no = AtomicBool::new(false);
        let r = trash_verified_in(
            &d,
            &entries,
            &run.report,
            &no,
            |p| seen.push((p.done, p.total)),
            1,
        )
        .await;
        assert!(!r.cancelled);
        // Up front, then after each batch (here: each entry); the RAW pair counts as two files.
        assert_eq!(seen, vec![(0, 4), (1, 4), (3, 4), (4, 4)]);

        // Default batch size: all three entries in one batch.
        let d = phone();
        let run = export(&d, &[1, 2, 3, 4]).await;
        let entries = [run.entry(1), run.entry(4), run.entry(2)];
        let mut seen = Vec::new();
        let r = trash_verified(&d, &entries, &run.report, &no, |p| seen.push(p.done)).await;
        assert_eq!(r.trashed.len(), 4);
        assert_eq!(seen, vec![0, 4]);

        let d = phone();
        let mut seen = Vec::new();
        let r = trash_items_in(
            &d,
            &[vec![1], vec![2, 2], vec![3]],
            &AtomicBool::new(false),
            |p| seen.push((p.done, p.total)),
            1,
        )
        .await;
        assert_eq!(r.trashed, vec![1, 2, 3]);
        assert_eq!(seen, vec![(0, 3), (1, 3), (2, 3), (3, 3)]);
    }

    #[tokio::test]
    async fn cancel_stops_between_entries() {
        let d = phone();
        let run = export(&d, &[1, 2, 3, 4]).await;
        let cancel = AtomicBool::new(false);
        // Pair first: the cancel set after it must not split anything, B and A stay.
        let entries = [run.entry(4), run.entry(2), run.entry(1)];
        let r = trash_verified_in(
            &d,
            &entries,
            &run.report,
            &cancel,
            |p| {
                if p.done == 2 {
                    cancel.store(true, Ordering::SeqCst);
                }
            },
            1,
        )
        .await;
        assert!(r.cancelled);
        let mut t = r.trashed.clone();
        t.sort_unstable();
        assert_eq!(t, vec![3, 4]);
        assert!(r.skipped.is_empty(), "{:?}", r.skipped);
        assert_eq!(d.trashed_ids(), vec![3, 4]);

        let d = phone();
        let cancel = AtomicBool::new(false);
        let r = trash_items_in(
            &d,
            &[vec![2], vec![1], vec![3]],
            &cancel,
            |p| {
                if p.done == 1 {
                    cancel.store(true, Ordering::SeqCst);
                }
            },
            1,
        )
        .await;
        assert!(r.cancelled);
        assert_eq!(r.trashed, vec![2]);
        assert_eq!(d.trashed_ids(), vec![2]);

        // A cancel while the RAW pair is in progress never splits it.
        let d = phone();
        let cancel = AtomicBool::new(false);
        let r = trash_items_in(
            &d,
            &[vec![3, 4], vec![1]],
            &cancel,
            |p| {
                if p.done == 2 {
                    cancel.store(true, Ordering::SeqCst);
                }
            },
            1,
        )
        .await;
        assert!(r.cancelled);
        assert_eq!(d.trashed_ids(), vec![3, 4]);

        // Cancelled before the start: nothing at all.
        let d = phone();
        let r = trash_items(&d, &[vec![1]], &AtomicBool::new(true), |_| {}).await;
        assert!(r.cancelled && r.trashed.is_empty());
        assert!(d.trashed_ids().is_empty());
    }

    #[test]
    fn report_serializes_camel_case() {
        let r = TrashReport {
            trashed: vec![1],
            skipped: vec![(2, "x".into())],
            cancelled: false,
        };
        assert_eq!(
            serde_json::to_string(&r).unwrap(),
            r#"{"trashed":[1],"skipped":[[2,"x"]],"cancelled":false}"#
        );
        assert_eq!(
            serde_json::to_string(&TrashProgress { done: 1, total: 2 }).unwrap(),
            r#"{"done":1,"total":2}"#
        );
    }
}
