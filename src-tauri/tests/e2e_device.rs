//! End-to-end checks against a real phone for copy, take-over (copy + trash) and trash.
//!
//! WRITES to the phone, but only to probe files this test pushes itself
//! (`/sdcard/Pictures/pxlbldr-probe-e2e-*`), and every trash call is guarded: it refuses unless
//! all ids belong to such probe paths. After every step the whole library is compared with the
//! snapshot from before: only probe ids may disappear.
//!
//! Run: `PXLBLDR_SERIAL=<serial> cargo test --test e2e_device -- --ignored --nocapture --test-threads=1`
//! (adb server running; uses the adb-server backend like the app does when the server runs).
use pxlbldr_lib::device::server::server_port;
use pxlbldr_lib::device::{AdbServerDevice, Device, RawMedia, locate_adb};
use pxlbldr_lib::export::plan::{create_export_dir, plan_targets};
use pxlbldr_lib::export::run::{FileOutcome, run_export};
use pxlbldr_lib::export::template::DEFAULT_TEMPLATE;
use pxlbldr_lib::media::{build_entries, local_datetime};
use pxlbldr_lib::trash::{trash_items, trash_verified};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

const PROBE_DIR: &str = "/storage/emulated/0/Pictures/";
const PROBE_PREFIX: &str = "/storage/emulated/0/Pictures/pxlbldr-probe-e2e-";

fn serial() -> String {
    std::env::var("PXLBLDR_SERIAL").expect("set PXLBLDR_SERIAL")
}

fn adb(args: &[&str]) {
    let adb = locate_adb(None).expect("adb");
    let out = Command::new(adb)
        .args(["-s", &serial()])
        .args(args)
        .output()
        .expect("adb");
    assert!(
        out.status.success(),
        "adb {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn sha_file(p: &Path) -> String {
    sha(&std::fs::read(p).unwrap())
}

/// Pushes `content` as probe `name` and asks the media scanner to index it.
fn push_probe(local_dir: &Path, name: &str, content: &[u8]) -> String {
    assert!(name.starts_with("pxlbldr-probe-e2e-"));
    let local = local_dir.join(name);
    std::fs::write(&local, content).unwrap();
    let remote = format!("{PROBE_DIR}{name}");
    adb(&["push", "-q", local.to_str().unwrap(), &remote]);
    adb(&[
        "shell",
        &format!(
            "am broadcast -a android.intent.action.MEDIA_SCANNER_SCAN_FILE -d 'file://{remote}' >/dev/null"
        ),
    ]);
    remote
}

/// A small valid JPEG (SOI … EOI) with `extra` bytes of unique payload in a COM segment.
fn jpeg(tag: &str, extra: usize) -> Vec<u8> {
    let mut v = vec![0xFF, 0xD8];
    let mut payload = tag.as_bytes().to_vec();
    let mut x: u32 = tag
        .bytes()
        .fold(7, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    while payload.len() < extra {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        payload.push((x & 0xFF) as u8);
    }
    for chunk in payload.chunks(65_000) {
        v.extend_from_slice(&[0xFF, 0xFE]);
        v.extend_from_slice(&((chunk.len() + 2) as u16).to_be_bytes());
        v.extend_from_slice(chunk);
    }
    // Minimal baseline image data is not needed for the media scanner to list the file.
    v.extend_from_slice(&[0xFF, 0xD9]);
    v
}

async fn library<D: Device>(dev: &D) -> HashMap<u64, RawMedia> {
    dev.list_media()
        .await
        .expect("list")
        .into_iter()
        .map(|m| (m.id, m))
        .collect()
}

/// Waits until all `paths` are listed by MediaStore.
async fn wait_listed<D: Device>(dev: &D, paths: &[String]) -> HashMap<String, RawMedia> {
    let start = Instant::now();
    loop {
        let lib = library(dev).await;
        let found: HashMap<String, RawMedia> = lib
            .into_values()
            .filter(|m| paths.contains(&m.path))
            .map(|m| (m.path.clone(), m))
            .collect();
        if found.len() == paths.len() {
            return found;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "probes not indexed: {found:?}"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Every id must be one of our pushed probes; refuses (panics) otherwise.
fn assert_probe_ids(lib: &HashMap<u64, RawMedia>, ids: &[u64]) {
    for id in ids {
        let m = lib
            .get(id)
            .unwrap_or_else(|| panic!("id {id} not in library"));
        assert!(
            m.path.starts_with(PROBE_PREFIX),
            "refusing to touch non-probe {}",
            m.path
        );
    }
}

/// Only `allowed` ids may have left the library since `before`; nothing else.
fn assert_only_gone(
    before: &HashMap<u64, RawMedia>,
    after: &HashMap<u64, RawMedia>,
    allowed: &HashSet<u64>,
) {
    let gone: HashSet<u64> = before
        .keys()
        .filter(|id| !after.contains_key(id))
        .copied()
        .collect();
    let unexpected: Vec<&RawMedia> = gone.difference(allowed).map(|id| &before[id]).collect();
    assert!(
        unexpected.is_empty(),
        "items disappeared that must not: {unexpected:?}"
    );
}

fn dev() -> AdbServerDevice {
    AdbServerDevice::new(serial(), server_port(), locate_adb(None).ok())
}

#[tokio::test]
#[ignore]
async fn e2e_copy_take_and_trash_probes() {
    let dev = dev();
    let local = tempfile::tempdir().unwrap();
    let before = library(&dev).await;
    println!("library before: {} items", before.len());

    // 1. Probes: single images of different sizes and a RAW+JPG pair.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let specs: Vec<(String, Vec<u8>)> = vec![
        (format!("pxlbldr-probe-e2e-{stamp}-a.jpg"), jpeg("a", 2_000)),
        (
            format!("pxlbldr-probe-e2e-{stamp}-b.jpg"),
            jpeg("b", 300_000),
        ),
        (
            format!("pxlbldr-probe-e2e-{stamp}-c.jpg"),
            jpeg("c", 6_000_000),
        ),
        (
            format!("pxlbldr-probe-e2e-{stamp}-d.jpg"),
            jpeg("d", 50_000),
        ),
        (
            format!("pxlbldr-probe-e2e-{stamp}-p.RAW-01.COVER.jpg"),
            jpeg("pair-cover", 80_000),
        ),
        (
            format!("pxlbldr-probe-e2e-{stamp}-p.RAW-02.ORIGINAL.dng"),
            jpeg("pair-dng", 400_000),
        ),
    ];
    let mut sources: HashMap<String, String> = HashMap::new(); // remote path -> sha of the source
    let mut remotes = Vec::new();
    for (name, content) in &specs {
        let remote = push_probe(local.path(), name, content);
        sources.insert(remote.clone(), sha(content));
        remotes.push(remote);
    }
    let probes = wait_listed(&dev, &remotes).await;
    let probe_items: Vec<RawMedia> = remotes.iter().map(|r| probes[r].clone()).collect();
    let lib1 = library(&dev).await;
    let probe_ids: Vec<u64> = probe_items.iter().map(|m| m.id).collect();
    assert_probe_ids(&lib1, &probe_ids);
    let entries = build_entries(&probe_items, &chrono::Local);
    assert_eq!(
        entries.len(),
        5,
        "RAW pair must form one entry: {entries:?}"
    );
    assert!(entries.iter().any(|e| e.raw && e.members.len() == 2));

    // 2. Copy: byte-exact against the source files, mtime kept, manifest, no leftovers.
    let out = tempfile::tempdir().unwrap();
    let export_dir = create_export_dir(out.path(), chrono::Local::now().naive_local()).unwrap();
    let plan = plan_targets(
        &probe_items
            .iter()
            .map(|m| (m.clone(), local_datetime(m, &chrono::Local)))
            .collect::<Vec<_>>(),
        DEFAULT_TEMPLATE,
    )
    .unwrap();
    let report = run_export(&dev, plan, &export_dir, &AtomicBool::new(false), |_| {}).await;
    assert!(!report.cancelled && !report.connection_lost && report.manifest_finalized);
    assert_eq!(report.results.len(), probe_items.len());
    for (id, outcome) in &report.results {
        let FileOutcome::Verified {
            remote_path,
            rel_target,
            sha256,
            size,
        } = outcome
        else {
            panic!("{id} not verified: {outcome:?}");
        };
        let file = export_dir.join(rel_target);
        assert_eq!(
            &sha_file(&file),
            &sources[remote_path],
            "content differs for {remote_path}"
        );
        assert_eq!(sha256, &sources[remote_path]);
        assert_eq!(std::fs::metadata(&file).unwrap().len(), *size);
        let phone = dev.stat_hash(remote_path).await.unwrap();
        let local_mtime = std::fs::metadata(&file)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        assert!(
            (local_mtime - phone.mtime_s).abs() <= 2,
            "mtime not kept for {remote_path}"
        );
    }
    let manifest = std::fs::read_to_string(export_dir.join("manifest.jsonl")).unwrap();
    assert_eq!(manifest.lines().count(), probe_items.len());
    let leftovers: Vec<PathBuf> = walk(&export_dir)
        .into_iter()
        .filter(|p| p.to_string_lossy().ends_with(".partial"))
        .collect();
    assert!(leftovers.is_empty(), "partials left: {leftovers:?}");
    assert_only_gone(&before, &library(&dev).await, &HashSet::new());
    println!("copy: {} files verified byte-exact", report.results.len());

    // 3. Take-over: probe d changes on the phone after the copy; it must NOT be trashed.
    let changed_remote = remotes[3].clone();
    let changed_id = probes[&changed_remote].id;
    let name_d = changed_remote.trim_start_matches(PROBE_DIR).to_string();
    push_probe(local.path(), &name_d, &jpeg("d-changed", 50_000));
    tokio::time::sleep(Duration::from_secs(2)).await;
    let lib2 = library(&dev).await;
    assert_probe_ids(&lib2, &probe_ids);
    let t = trash_verified(&dev, &entries, &report, &AtomicBool::new(false), |_| {}).await;
    let trashed: HashSet<u64> = t.trashed.iter().copied().collect();
    let expected: HashSet<u64> = probe_ids
        .iter()
        .copied()
        .filter(|id| *id != changed_id)
        .collect();
    assert_eq!(trashed, expected, "trash: {t:?}");
    assert!(
        t.skipped
            .iter()
            .any(|(id, r)| *id == changed_id && r.contains("geändert")),
        "{t:?}"
    );
    let lib3 = library(&dev).await;
    assert!(
        lib3.contains_key(&changed_id),
        "changed probe must stay on the phone"
    );
    assert_only_gone(&before, &lib3, &expected);
    for id in &expected {
        assert!(
            !lib3.contains_key(id),
            "probe {id} still visible after trash"
        );
    }
    // The copies on the Mac are untouched by the trash.
    for (_, o) in &report.results {
        if let FileOutcome::Verified {
            rel_target,
            remote_path,
            ..
        } = o
        {
            assert_eq!(sha_file(&export_dir.join(rel_target)), sources[remote_path]);
        }
    }
    println!("take-over: {} trashed, changed probe kept", trashed.len());

    // 4. Trash without export (after the UI warning): the changed probe.
    assert_probe_ids(&lib3, &[changed_id]);
    let t2 = trash_items(&dev, &[vec![changed_id]], &AtomicBool::new(false), |_| {}).await;
    assert_eq!(t2.trashed, vec![changed_id], "{t2:?}");
    let lib4 = library(&dev).await;
    let all_probes: HashSet<u64> = probe_ids.iter().copied().collect();
    assert_only_gone(&before, &lib4, &all_probes);
    println!("trash: probe gone, {} other items unchanged", before.len());

    // 5. A cancelled export reports cancelled and verifies nothing.
    let cancelled = run_export(
        &dev,
        Vec::new(),
        &create_export_dir(out.path(), chrono::Local::now().naive_local()).unwrap(),
        &AtomicBool::new(true),
        |_| {},
    )
    .await;
    assert!(
        cancelled
            .results
            .iter()
            .all(|(_, o)| !matches!(o, FileOutcome::Verified { .. }))
    );
}

/// READ-ONLY: exports up to PXLBLDR_E2E_COUNT (default 150) of the newest real items (photos and
/// videos) into a temp dir and checks each against the phone's sha256 and size.
#[tokio::test]
#[ignore]
async fn e2e_real_export_readonly() {
    let dev = dev();
    let n: usize = std::env::var("PXLBLDR_E2E_COUNT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(150);
    let mut items: Vec<RawMedia> = dev.list_media().await.unwrap();
    items.sort_by_key(|m| std::cmp::Reverse(m.taken_ms.unwrap_or(m.modified_s * 1000)));
    let mut chosen: Vec<RawMedia> = items
        .iter()
        .filter(|m| !m.mime.starts_with("video/"))
        .take(n.saturating_sub(5))
        .cloned()
        .collect();
    chosen.extend(
        items
            .iter()
            .filter(|m| m.mime.starts_with("video/"))
            .take(5)
            .cloned(),
    );
    let bytes: u64 = chosen.iter().map(|m| m.size).sum();
    let out = tempfile::tempdir().unwrap();
    let export_dir = create_export_dir(out.path(), chrono::Local::now().naive_local()).unwrap();
    let plan = plan_targets(
        &chosen
            .iter()
            .map(|m| (m.clone(), local_datetime(m, &chrono::Local)))
            .collect::<Vec<_>>(),
        DEFAULT_TEMPLATE,
    )
    .unwrap();
    let t = Instant::now();
    let report = run_export(&dev, plan, &export_dir, &AtomicBool::new(false), |_| {}).await;
    let secs = t.elapsed().as_secs_f64();
    assert!(report.manifest_finalized);
    let mut ok = 0;
    for (id, o) in &report.results {
        let FileOutcome::Verified {
            remote_path,
            rel_target,
            sha256,
            size,
        } = o
        else {
            panic!("{id} failed: {o:?}");
        };
        let phone = dev.stat_hash(remote_path).await.unwrap();
        let file = export_dir.join(rel_target);
        assert_eq!(&phone.sha256, sha256);
        assert_eq!(sha_file(&file), phone.sha256, "{remote_path}");
        assert_eq!(phone.size, *size);
        ok += 1;
    }
    println!(
        "real export: {ok}/{} files, {:.1} MB in {secs:.1} s ({:.1} MB/s), all byte-identical to the phone",
        chosen.len(),
        bytes as f64 / 1e6,
        bytes as f64 / 1e6 / secs
    );
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}
