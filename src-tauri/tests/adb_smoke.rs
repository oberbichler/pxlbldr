//! READ-ONLY smoke test against a real phone. Never writes to the device (no `trash`).
//! Run: `PXLBLDR_SERIAL=<serial> cargo test --test adb_smoke -- --ignored --nocapture`
use pxlbldr_lib::device::{AdbDevice, Device, RawMedia, list_devices, locate_adb};
use sha2::{Digest, Sha256};

async fn check_pull(dev: &AdbDevice, m: &RawMedia, dir: &std::path::Path) -> Vec<u8> {
    let info = dev.stat_hash(&m.path).await.expect("stat_hash");
    assert_eq!(info.size, m.size, "size vs MediaStore for {}", m.path);
    let local = dir.join(format!("{}-{}", m.id, m.name));
    dev.pull(&m.path, &local).await.expect("pull");
    let bytes = std::fs::read(&local).unwrap();
    assert_eq!(bytes.len() as u64, info.size);
    assert_eq!(
        hex::encode(Sha256::digest(&bytes)),
        info.sha256,
        "{}",
        m.path
    );
    let mtime =
        filetime::FileTime::from_last_modification_time(&std::fs::metadata(&local).unwrap());
    assert_eq!(
        mtime.unix_seconds(),
        info.mtime_s,
        "pull -a preserves mtime"
    );
    println!(
        "ok {} size={} mtime={} sha256={}",
        m.path, info.size, info.mtime_s, info.sha256
    );
    bytes
}

#[tokio::test]
#[ignore]
async fn adb_smoke() {
    let serial = std::env::var("PXLBLDR_SERIAL").expect("set PXLBLDR_SERIAL");
    let adb = locate_adb(None).expect("adb");
    let devs = list_devices(&adb).await.expect("list_devices");
    println!("devices: {devs:?}");
    assert!(devs.iter().any(|d| d.serial == serial));
    let dev = AdbDevice::new(adb, serial);

    let media = dev.list_media().await.expect("list_media");
    println!("list_media: {} items", media.len());
    assert!(!media.is_empty());

    let dir = tempfile::tempdir().unwrap();
    let first = &media[0];
    let first_bytes = check_pull(&dev, first, dir.path()).await;
    let spaced = media
        .iter()
        .find(|m| m.path.contains(' ') && m.mime == "image/jpeg")
        .expect("an item whose path contains a space");
    check_pull(&dev, spaced, dir.path()).await;

    let jpeg = media.iter().find(|m| m.mime == "image/jpeg").unwrap();
    let head = dev.read_head(&jpeg.path, 131072).await.expect("read_head");
    assert!(head.starts_with(&[0xFF, 0xD8]), "{}", jpeg.path);
    assert_eq!(head.len() as u64, jpeg.size.min(131072));
    println!(
        "read_head {}: {} bytes, starts FF D8",
        jpeg.path,
        head.len()
    );

    // Binary safety: read_head bytes equal the prefix of the pulled file.
    let head = dev
        .read_head(&first.path, 131072)
        .await
        .expect("read_head first");
    let n = first_bytes.len().min(131072);
    assert_eq!(
        head,
        first_bytes[..n],
        "read_head is byte-identical to pull"
    );
    println!(
        "read_head {}: {} bytes identical to pulled prefix",
        first.path, n
    );

    // read_head on a missing file must be an error, not data.
    let missing = "/storage/emulated/0/DCIM/does not exist/nope.jpg";
    let r = dev.read_head(missing, 64).await;
    println!("read_head missing: {r:?}");
    assert!(matches!(
        r,
        Err(pxlbldr_lib::device::DeviceError::Command(_))
    ));

    // is_trashed is a read-only query: an existing row is not trashed.
    assert!(!dev.is_trashed(first.id).await.expect("is_trashed"));
    // Bogus id: no row ⇒ reported as trashed/gone.
    assert!(dev.is_trashed(1).await.expect("is_trashed bogus"));

    // Disconnected classification with a non-existent serial.
    let ghost = AdbDevice::new(dev.adb.clone(), "NOPE-NOT-A-SERIAL");
    assert!(matches!(
        ghost.list_media().await,
        Err(pxlbldr_lib::device::DeviceError::Disconnected)
    ));
}

#[tokio::test]
#[ignore]
async fn media_thumbnail_smoke() {
    let serial = std::env::var("PXLBLDR_SERIAL").expect("set PXLBLDR_SERIAL");
    let adb = locate_adb(None).expect("adb");
    let dev = AdbDevice::new(adb, serial);
    let media = dev.list_media().await.expect("list_media");
    let video = media
        .iter()
        .find(|m| m.mime.starts_with("video/"))
        .expect("a video on the phone");
    let t = dev
        .media_thumbnail(video.id, true)
        .await
        .expect("media_thumbnail");
    assert!(t.starts_with(&[0xFF, 0xD8, 0xFF]));
    println!("video {} thumbnail: {} bytes", video.path, t.len());
    // Unknown id => error (provider prints an exception with exit code 0).
    assert!(dev.media_thumbnail(999_999_999, true).await.is_err());
}

/// media_details-style EXIF parse of the first DCIM/Camera JPEG (read-only `head`).
#[tokio::test]
#[ignore]
async fn media_details_smoke() {
    use pxlbldr_lib::details::{DETAILS_HEAD_BYTES, details_from_head};
    let serial = std::env::var("PXLBLDR_SERIAL").expect("set PXLBLDR_SERIAL");
    let adb = locate_adb(None).expect("adb");
    let dev = AdbDevice::new(adb, serial);
    let media = dev.list_media().await.expect("list_media");
    let jpeg = media
        .iter()
        .find(|m| m.rel_dir == "DCIM/Camera/" && m.mime == "image/jpeg")
        .expect("a DCIM/Camera JPEG");
    let head = dev
        .read_head(&jpeg.path, DETAILS_HEAD_BYTES)
        .await
        .expect("read_head");
    let d = details_from_head(&head);
    println!("{}: {d:?}", jpeg.path);
    assert_eq!(d.make.as_deref(), Some("Google"));
    assert!(d.model.is_some() && d.f_number.is_some() && d.taken_local.is_some());

    let video = media.iter().find(|m| m.mime.starts_with("video/"));
    if let Some(v) = video {
        println!("video {} duration_ms={:?}", v.path, v.duration_ms);
        assert!(v.duration_ms.is_some_and(|d| d > 0));
    }
}
