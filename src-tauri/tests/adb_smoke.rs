//! READ-ONLY smoke tests against a real phone, run against every backend (adb CLI, adb server
//! socket, direct USB). Never writes to the device (no `trash`), except the explicitly gated
//! probe tests at the end (they act only on `pxlbldr-probe*.jpg` files pushed for the test).
//! Run: `PXLBLDR_SERIAL=<serial> cargo test --test adb_smoke -- --ignored --nocapture`
//! The `usb_*` tests need the adb server STOPPED (`adb kill-server`): it owns the USB interface.
use pxlbldr_lib::device::server::{self, server_port};
use pxlbldr_lib::device::{
    AdbDevice, AdbServerDevice, Device, DeviceError, DeviceState, RawMedia, UsbDevice,
    list_devices, locate_adb, usb,
};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

fn serial() -> String {
    std::env::var("PXLBLDR_SERIAL").expect("set PXLBLDR_SERIAL")
}

fn cli() -> AdbDevice {
    AdbDevice::new(locate_adb(None).expect("adb"), serial())
}

fn srv() -> AdbServerDevice {
    AdbServerDevice::new(serial(), server_port(), locate_adb(None).ok())
}

fn usb_dev() -> UsbDevice {
    UsbDevice::new(serial())
}

async fn check_pull<D: Device>(dev: &D, m: &RawMedia, dir: &std::path::Path) -> Vec<u8> {
    let info = dev.stat_hash(&m.path).await.expect("stat_hash");
    assert_eq!(info.size, m.size, "size vs MediaStore for {}", m.path);
    let local = dir.join(format!("{}-{}", m.id, m.name));
    let calls = AtomicU64::new(0);
    let last = AtomicU64::new(0);
    dev.pull_with(
        &m.path,
        &local,
        &|b| {
            calls.fetch_add(1, Ordering::SeqCst);
            last.store(b, Ordering::SeqCst);
        },
        &AtomicBool::new(false),
    )
    .await
    .expect("pull");
    let bytes = std::fs::read(&local).unwrap();
    assert_eq!(bytes.len() as u64, info.size);
    assert_eq!(
        hex::encode(Sha256::digest(&bytes)),
        info.sha256,
        "{}",
        m.path
    );
    let mtime = pxlbldr_lib::fsutil::mtime_secs(&std::fs::metadata(&local).unwrap()).unwrap();
    assert_eq!(mtime, info.mtime_s, "pull -a preserves mtime");
    println!(
        "  ok pull {} size={} mtime={} progress_calls={} last={}",
        m.path,
        info.size,
        info.mtime_s,
        calls.load(Ordering::SeqCst),
        last.load(Ordering::SeqCst)
    );
    bytes
}

/// Every read-only check, on one backend. Returns the listing (for the parity check).
async fn smoke<D: Device>(label: &str, dev: &D) -> Vec<RawMedia> {
    println!("== {label}");
    let t = Instant::now();
    let media = dev.list_media().await.expect("list_media");
    println!("  list_media: {} items in {:?}", media.len(), t.elapsed());
    assert!(!media.is_empty());

    let dir = tempfile::tempdir().unwrap();
    let camera = media
        .iter()
        .find(|m| m.rel_dir == "DCIM/Camera/" && m.mime == "image/jpeg")
        .expect("a DCIM/Camera JPEG");
    let camera_bytes = check_pull(dev, camera, dir.path()).await;
    let spaced = media
        .iter()
        .find(|m| m.path.contains("WhatsApp Images") && m.mime == "image/jpeg")
        .or_else(|| {
            media
                .iter()
                .find(|m| m.path.contains(' ') && m.mime == "image/jpeg")
        })
        .expect("an item whose path contains a space");
    check_pull(dev, spaced, dir.path()).await;

    let head = dev
        .read_head(&camera.path, 131072)
        .await
        .expect("read_head");
    assert!(head.starts_with(&[0xFF, 0xD8]), "{}", camera.path);
    let n = camera_bytes.len().min(131072);
    assert_eq!(head.len(), n);
    assert_eq!(
        head,
        camera_bytes[..n],
        "read_head is byte-identical to pull"
    );
    println!("  ok read_head {} bytes identical to pulled prefix", n);

    let missing = "/storage/emulated/0/DCIM/does not exist/nope.jpg";
    let r = dev.read_head(missing, 64).await;
    println!("  read_head missing: {r:?}");
    assert!(matches!(r, Err(DeviceError::Command(_))));
    let r = dev.pull(missing, &dir.path().join("nope")).await;
    println!("  pull missing: {r:?}");
    assert!(matches!(r, Err(DeviceError::Command(_))));
    let r = dev.stat_hash(missing).await;
    assert!(matches!(r, Err(DeviceError::Command(_))), "{r:?}");

    // is_trashed is a read-only query.
    assert!(!dev.is_trashed(camera.id).await.expect("is_trashed"));
    assert!(dev.is_trashed(1).await.expect("is_trashed bogus"));

    // MediaStore thumbnails.
    if let Some(video) = media.iter().find(|m| m.mime.starts_with("video/")) {
        let t = dev
            .media_thumbnail(video.id, true)
            .await
            .expect("media_thumbnail");
        assert!(t.starts_with(&[0xFF, 0xD8, 0xFF]));
        println!("  ok video {} thumbnail: {} bytes", video.path, t.len());
        assert!(video.duration_ms.is_some_and(|d| d > 0));
    }
    let t = dev
        .media_thumbnail(camera.id, false)
        .await
        .expect("image thumbnail");
    assert!(t.starts_with(&[0xFF, 0xD8, 0xFF]));
    let r = dev.media_thumbnail(999_999_999, true).await;
    println!("  thumbnail unknown id: {r:?}");
    assert!(
        matches!(&r, Err(DeviceError::Command(m)) if m == "Error while accessing provider:media")
    );

    // media_details-style EXIF parse (read-only `head`).
    use pxlbldr_lib::details::{DETAILS_HEAD_BYTES, details_from_head};
    let head = dev
        .read_head(&camera.path, DETAILS_HEAD_BYTES)
        .await
        .expect("read_head details");
    let d = details_from_head(&head);
    assert_eq!(d.make.as_deref(), Some("Google"));
    assert!(d.model.is_some() && d.f_number.is_some() && d.taken_local.is_some());
    println!("  ok details {:?} {:?}", d.make, d.model);
    media
}

#[tokio::test]
#[ignore]
async fn adb_smoke_both_backends() {
    let adb = locate_adb(None).expect("adb");
    let devs = list_devices(&adb).await.expect("list_devices");
    let sdevs = server::list_devices(server_port(), Some(&adb))
        .await
        .expect("server list_devices");
    println!("devices cli={devs:?}\ndevices server={sdevs:?}");
    assert_eq!(devs, sdevs);
    assert!(devs.iter().any(|d| d.serial == serial()));

    let a = smoke("adb-cli", &cli()).await;
    let b = smoke("adb-server", &srv()).await;
    assert_eq!(a.len(), b.len(), "same count");
    assert_eq!(a, b, "identical listing");

    // Disconnected classification with a non-existent serial, both backends.
    let ghost_cli = AdbDevice::new(adb.clone(), "NOPE-NOT-A-SERIAL");
    let ghost_srv = AdbServerDevice::new("NOPE-NOT-A-SERIAL", server_port(), Some(adb));
    assert!(matches!(
        ghost_cli.list_media().await,
        Err(DeviceError::Disconnected)
    ));
    assert!(matches!(
        ghost_srv.list_media().await,
        Err(DeviceError::Disconnected)
    ));
    assert!(matches!(
        ghost_srv
            .pull("/sdcard/x", &std::env::temp_dir().join("pxlbldr-never"))
            .await,
        Err(DeviceError::Disconnected)
    ));
}

/// Cancel mid-file stops promptly with `Cancelled` (read-only).
async fn cancel_mid_file<D: Device>(dev: &D, media: &[RawMedia]) {
    let big = media
        .iter()
        .filter(|m| m.size > 8 << 20)
        .min_by_key(|m| m.size)
        .expect("a file > 8 MiB");
    let dir = tempfile::tempdir().unwrap();
    let cancel = AtomicBool::new(false);
    let last = AtomicU64::new(0);
    let r = dev
        .pull_with(
            &big.path,
            &dir.path().join("x"),
            &|b| {
                last.store(b, Ordering::SeqCst);
                if b >= 1 << 20 {
                    cancel.store(true, Ordering::SeqCst);
                }
            },
            &cancel,
        )
        .await;
    println!(
        "  cancel {} ({} bytes) after {} bytes: {r:?}",
        big.path,
        big.size,
        last.load(Ordering::SeqCst)
    );
    assert!(matches!(r, Err(DeviceError::Cancelled)));
    assert!(last.load(Ordering::SeqCst) < 2 << 20);
}

#[tokio::test]
#[ignore]
async fn server_pull_cancel_mid_file() {
    let dev = srv();
    let media = dev.list_media().await.expect("list_media");
    cancel_mid_file(&dev, &media).await;
}

async fn time<F: std::future::Future>(f: impl Fn() -> F, n: usize) -> Duration {
    let t = Instant::now();
    for _ in 0..n {
        f().await;
    }
    t.elapsed()
}

/// Speed comparison CLI vs server (read-only).
#[tokio::test]
#[ignore]
async fn speed_comparison() {
    let (c, s) = (cli(), srv());
    let media = s.list_media().await.expect("list_media");
    let jpeg = media
        .iter()
        .find(|m| m.rel_dir == "DCIM/Camera/" && m.mime == "image/jpeg")
        .unwrap();
    const N: usize = 50;
    let tc = time(|| async { c.stat_hash(&jpeg.path).await.unwrap() }, N).await;
    let ts = time(|| async { s.stat_hash(&jpeg.path).await.unwrap() }, N).await;
    println!(
        "{N}x stat_hash ({} bytes): cli {:?} ({:?}/call), server {:?} ({:?}/call), speedup {:.2}x",
        jpeg.size,
        tc,
        tc / N as u32,
        ts,
        ts / N as u32,
        tc.as_secs_f64() / ts.as_secs_f64()
    );
    let tc = time(|| async { c.is_trashed(jpeg.id).await.unwrap() }, N).await;
    let ts = time(|| async { s.is_trashed(jpeg.id).await.unwrap() }, N).await;
    println!(
        "{N}x is_trashed: cli {:?}, server {:?}, speedup {:.2}x",
        tc,
        ts,
        tc.as_secs_f64() / ts.as_secs_f64()
    );
    let tc = time(
        || async { c.read_head(&jpeg.path, 65536).await.unwrap() },
        N,
    )
    .await;
    let ts = time(
        || async { s.read_head(&jpeg.path, 65536).await.unwrap() },
        N,
    )
    .await;
    println!(
        "{N}x read_head 64 KiB: cli {:?}, server {:?}, speedup {:.2}x",
        tc,
        ts,
        tc.as_secs_f64() / ts.as_secs_f64()
    );
    let tc = time(|| async { c.list_media().await.unwrap() }, 3).await;
    let ts = time(|| async { s.list_media().await.unwrap() }, 3).await;
    println!(
        "3x list_media: cli {:?}, server {:?}, speedup {:.2}x",
        tc,
        ts,
        tc.as_secs_f64() / ts.as_secs_f64()
    );
    // Throughput: one larger file (≤ 100 MB), pulled by both.
    let big = media
        .iter()
        .filter(|m| m.size <= 100_000_000)
        .max_by_key(|m| m.size)
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let tc = time(
        || async { c.pull(&big.path, &dir.path().join("c")).await.unwrap() },
        1,
    )
    .await;
    let ts = time(
        || async { s.pull(&big.path, &dir.path().join("s")).await.unwrap() },
        1,
    )
    .await;
    let mb = big.size as f64 / 1e6;
    println!(
        "pull {:.1} MB: cli {:?} ({:.1} MB/s), server {:?} ({:.1} MB/s)",
        mb,
        tc,
        mb / tc.as_secs_f64(),
        ts,
        mb / ts.as_secs_f64()
    );
    assert_eq!(
        std::fs::read(dir.path().join("c")).unwrap(),
        std::fs::read(dir.path().join("s")).unwrap()
    );
}

/// Timings of one backend (read-only).
async fn speeds<D: Device>(label: &str, dev: &D, media: &[RawMedia]) {
    let jpeg = media
        .iter()
        .find(|m| m.rel_dir == "DCIM/Camera/" && m.mime == "image/jpeg")
        .unwrap();
    const N: usize = 20;
    let t = time(|| async { dev.stat_hash(&jpeg.path).await.unwrap() }, N).await;
    println!("  [{label}] stat_hash: {:?}/call", t / N as u32);
    let t = time(
        || async { dev.read_head(&jpeg.path, 65536).await.unwrap() },
        N,
    )
    .await;
    println!("  [{label}] read_head 64 KiB: {:?}/call", t / N as u32);
    let t = time(|| async { dev.is_trashed(jpeg.id).await.unwrap() }, 5).await;
    println!("  [{label}] is_trashed: {:?}/call", t / 5);
    let t = time(|| async { dev.list_media().await.unwrap() }, 1).await;
    println!("  [{label}] list_media: {t:?}");
    let t = time(
        || async { dev.media_thumbnail(jpeg.id, false).await.unwrap() },
        N,
    )
    .await;
    println!("  [{label}] media_thumbnail: {:?}/call", t / N as u32);
    let big = media
        .iter()
        .filter(|m| m.size <= 100_000_000)
        .max_by_key(|m| m.size)
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let t = time(
        || async { dev.pull(&big.path, &dir.path().join("big")).await.unwrap() },
        1,
    )
    .await;
    let mb = big.size as f64 / 1e6;
    println!(
        "  [{label}] pull {:.1} MB: {t:?} ({:.1} MB/s)",
        mb,
        mb / t.as_secs_f64()
    );
}

/// Direct USB (adb server must be stopped): every read-only check, cancel, speeds; then the
/// USB connection is released, the adb server is started and must report the identical
/// listing (parity) — leaving the server running as before.
#[tokio::test]
#[ignore]
async fn usb_smoke_then_server_parity() {
    assert!(
        server::running_server_version(server_port()).await.is_err(),
        "stop the adb server first (adb kill-server): it owns the USB interface"
    );
    let t = Instant::now();
    let devs = usb::hub().list_devices().await.expect("usb list_devices");
    println!("usb devices ({:?}): {devs:?}", t.elapsed());
    let me = devs
        .iter()
        .find(|d| d.serial == serial())
        .expect("phone listed over USB");
    assert_eq!(
        me.state,
        DeviceState::Device,
        "not authorized: the phone asks „USB-Debugging zulassen?“"
    );

    let dev = usb_dev();
    let a = smoke("usb", &dev).await;
    cancel_mid_file(&dev, &a).await;
    // Thumbnail workers: several streams in parallel over the one connection.
    let ids: Vec<u64> = a
        .iter()
        .filter(|m| m.mime == "image/jpeg")
        .take(6)
        .map(|m| m.id)
        .collect();
    let t = Instant::now();
    let tasks: Vec<_> = ids
        .iter()
        .map(|&id| tokio::spawn(async move { usb_dev().media_thumbnail(id, false).await }))
        .collect();
    for t in tasks {
        let r = t.await.unwrap();
        assert!(
            r.expect("parallel thumbnail")
                .starts_with(&[0xFF, 0xD8, 0xFF])
        );
    }
    println!("  ok 6 parallel thumbnails in {:?}", t.elapsed());
    let ghost = UsbDevice::new("NOPE-NOT-A-SERIAL");
    assert!(matches!(
        ghost.list_media().await,
        Err(DeviceError::Disconnected)
    ));
    speeds("usb", &dev, &a).await;

    // Hand the phone to the adb server and compare.
    usb::hub().disconnect_all().await;
    let s = srv();
    let b = smoke("adb-server", &s).await;
    assert_eq!(a.len(), b.len(), "same count");
    assert_eq!(a, b, "identical listing usb vs adb-server");
    let sdevs = server::list_devices(server_port(), None).await.unwrap();
    let sme = sdevs.iter().find(|d| d.serial == serial()).unwrap();
    assert_eq!(sme.model, me.model, "same model spelling");
    speeds("adb-server", &s, &b).await;
}

/// Read-only: `df -k /data` gives a plausible user-data partition on every backend.
async fn check_storage<D: Device>(dev: &D) {
    let s = dev.storage().await.expect("storage");
    println!(
        "storage: total {} GB, free {} GB",
        s.total_bytes / 1_000_000_000,
        s.free_bytes / 1_000_000_000
    );
    assert!(s.total_bytes > 8_000_000_000, "implausibly small: {s:?}");
    assert!(s.free_bytes <= s.total_bytes);
}

#[tokio::test]
#[ignore]
async fn cli_storage() {
    check_storage(&cli()).await;
}

#[tokio::test]
#[ignore]
async fn server_storage() {
    check_storage(&srv()).await;
}

#[tokio::test]
#[ignore]
async fn usb_storage() {
    check_storage(&usb_dev()).await;
}

/// WRITES to the phone: moves ONE probe image to the Android trash via the adb-server backend.
/// Runs only when PXLBLDR_TRASH_PROBE_ID is set, and refuses unless that id's path is the
/// controller-pushed probe file `/storage/emulated/0/Pictures/pxlbldr-probe.jpg`.
#[tokio::test]
#[ignore]
async fn server_trash_probe_only() {
    let Ok(id) = std::env::var("PXLBLDR_TRASH_PROBE_ID") else {
        return;
    };
    let id: u64 = id.parse().expect("numeric id");
    let dev = srv();
    let media = dev.list_media().await.expect("list");
    let item = media.iter().find(|m| m.id == id).expect("probe id listed");
    assert_eq!(
        item.path, "/storage/emulated/0/Pictures/pxlbldr-probe.jpg",
        "refusing: not the probe"
    );
    assert!(!dev.is_trashed(id).await.unwrap());
    dev.trash(id).await.expect("trash");
    assert!(dev.is_trashed(id).await.unwrap(), "not confirmed in trash");
}

/// WRITES to the phone: USB twin of `server_trash_probe_only` (same guard). Runs only when
/// PXLBLDR_TRASH_PROBE_ID is set and refuses unless that id's path is the controller-pushed
/// probe file `/storage/emulated/0/Pictures/pxlbldr-probe.jpg`. Needs the adb server stopped.
#[tokio::test]
#[ignore]
async fn usb_trash_probe_only() {
    let Ok(id) = std::env::var("PXLBLDR_TRASH_PROBE_ID") else {
        return;
    };
    let id: u64 = id.parse().expect("numeric id");
    let dev = usb_dev();
    let media = dev.list_media().await.expect("list");
    let item = media.iter().find(|m| m.id == id).expect("probe id listed");
    assert_eq!(
        item.path, "/storage/emulated/0/Pictures/pxlbldr-probe.jpg",
        "refusing: not the probe"
    );
    assert!(!dev.is_trashed(id).await.unwrap());
    dev.trash(id).await.expect("trash");
    assert!(dev.is_trashed(id).await.unwrap(), "not confirmed in trash");
}

/// WRITES to the phone: batch trash (`trash_many` + `remaining`) on probe files only. Runs only
/// when PXLBLDR_TRASH_PROBE_IDS (comma-separated) is set; refuses unless EVERY id is a
/// controller-pushed `/storage/emulated/0/Pictures/pxlbldr-probe-*.jpg`. The last id is the
/// control: it is NOT trashed and must stay visible. Afterwards exactly the trashed probes are
/// gone from the library and nothing else changed.
async fn trash_many_probe_only<D: Device>(dev: &D) {
    let Ok(ids) = std::env::var("PXLBLDR_TRASH_PROBE_IDS") else {
        return;
    };
    let ids: Vec<u64> = ids
        .split(',')
        .map(|s| s.trim().parse().expect("numeric id"))
        .collect();
    assert!(
        ids.len() >= 2,
        "need at least one probe to trash and one control"
    );
    let before = dev.list_media().await.expect("list");
    for id in &ids {
        let item = before
            .iter()
            .find(|m| m.id == *id)
            .expect("probe id listed");
        assert!(
            item.path
                .starts_with("/storage/emulated/0/Pictures/pxlbldr-probe-")
                && item.path.ends_with(".jpg"),
            "refusing: {} is not a probe",
            item.path
        );
    }
    let (control, to_trash) = ids.split_last().unwrap();
    // Batch stat_hash on the probes (read-only) as well.
    let paths: Vec<&str> = ids
        .iter()
        .map(|id| before.iter().find(|m| m.id == *id).unwrap().path.as_str())
        .collect();
    let infos = dev.stat_hash_many(&paths).await;
    assert!(infos.iter().all(Result::is_ok), "{infos:?}");

    let t = Instant::now();
    dev.trash_many(to_trash).await.expect("trash_many");
    let left = dev.remaining(&ids).await.expect("remaining");
    println!(
        "trash_many({}) + remaining: {:?}",
        to_trash.len(),
        t.elapsed()
    );
    assert_eq!(
        left,
        [*control].into_iter().collect(),
        "only the control may remain"
    );

    let after = dev.list_media().await.expect("list");
    let before_ids: std::collections::HashSet<u64> = before.iter().map(|m| m.id).collect();
    let after_ids: std::collections::HashSet<u64> = after.iter().map(|m| m.id).collect();
    let gone: std::collections::HashSet<u64> = before_ids.difference(&after_ids).copied().collect();
    assert_eq!(
        gone,
        to_trash.iter().copied().collect(),
        "exactly the probes left the library"
    );
}

#[tokio::test]
#[ignore]
async fn server_trash_many_probe_only() {
    trash_many_probe_only(&srv()).await;
}

#[tokio::test]
#[ignore]
async fn usb_trash_many_probe_only() {
    trash_many_probe_only(&usb_dev()).await;
}
