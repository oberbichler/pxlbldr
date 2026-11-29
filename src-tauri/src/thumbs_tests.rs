// Tests for `thumbs` (included via `#[path]` from thumbs.rs).
use super::*;
use crate::device::fake::{FakeDevice, media};
use image::{DynamicImage, GenericImageView, ImageEncoder, RgbImage};
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

fn jpeg(w: u32, h: u32) -> Vec<u8> {
    let img = RgbImage::from_fn(w, h, |x, y| {
        image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
    });
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 70)
        .write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgb8)
        .unwrap();
    out
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let img = DynamicImage::ImageRgb8(RgbImage::new(w, h));
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

/// A JPEG of `w`×`h` with an APP1 Exif segment whose IFD1 carries a `tw`×`th` JPEG
/// thumbnail (JPEGInterchangeFormat / JPEGInterchangeFormatLength), little-endian TIFF.
fn jpeg_with_exif_thumb(w: u32, h: u32, tw: u32, th: u32) -> Vec<u8> {
    let thumb = jpeg(tw, th);
    let mut tiff: Vec<u8> = Vec::new();
    tiff.extend_from_slice(b"II*\0");
    tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 at 8
    // IFD0: 1 entry (Orientation = 1), next IFD -> IFD1.
    let ifd0_len = 2 + 12 + 4;
    let ifd1_off = 8 + ifd0_len as u32;
    tiff.extend_from_slice(&1u16.to_le_bytes());
    tiff.extend_from_slice(&0x0112u16.to_le_bytes());
    tiff.extend_from_slice(&3u16.to_le_bytes()); // SHORT
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&[1, 0, 0, 0]);
    tiff.extend_from_slice(&ifd1_off.to_le_bytes());
    // IFD1: 2 entries, next 0, then thumbnail data.
    let ifd1_len = 2 + 2 * 12 + 4;
    let data_off = ifd1_off + ifd1_len as u32;
    tiff.extend_from_slice(&2u16.to_le_bytes());
    for (tag, val) in [(0x0201u16, data_off), (0x0202u16, thumb.len() as u32)] {
        tiff.extend_from_slice(&tag.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes()); // LONG
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&val.to_le_bytes());
    }
    tiff.extend_from_slice(&0u32.to_le_bytes());
    tiff.extend_from_slice(&thumb);

    let mut payload = b"Exif\0\0".to_vec();
    payload.extend_from_slice(&tiff);
    let main = jpeg(w, h);
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
    out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&payload);
    out.extend_from_slice(&main[2..]); // main image without its SOI
    out
}

fn dims(bytes: &[u8]) -> (u32, u32) {
    image::load_from_memory(bytes).unwrap().dimensions()
}

// ---------- extract_exif_thumbnail ----------

#[test]
fn exif_thumbnail_found() {
    let f = jpeg_with_exif_thumb(400, 300, 160, 120);
    let t = extract_exif_thumbnail(&f).expect("thumbnail");
    assert_eq!(&t[..2], &[0xFF, 0xD8]);
    assert_eq!(dims(&t), (160, 120));
    // The fixture itself is a valid JPEG of the main size.
    assert_eq!(dims(&f), (400, 300));
}

#[test]
fn exif_thumbnail_from_truncated_head() {
    let f = jpeg_with_exif_thumb(1200, 900, 160, 120);
    let app1_end = 4 + u16::from_be_bytes([f[4], f[5]]) as usize;
    let head = &f[..app1_end + 10];
    assert!(extract_exif_thumbnail(head).is_some());
}

#[test]
fn plain_jpeg_has_no_exif_thumbnail() {
    assert!(extract_exif_thumbnail(&jpeg(64, 48)).is_none());
    assert!(extract_exif_thumbnail(&png(8, 8)).is_none());
    assert!(extract_exif_thumbnail(b"garbage").is_none());
    assert!(extract_exif_thumbnail(&[]).is_none());
}

// ---------- make_thumb ----------

#[test]
fn make_thumb_rotates_by_mediastore_degrees() {
    let src = jpeg(4000, 3000);
    assert_eq!(dims(&make_thumb(&src, 90, 320).unwrap()), (240, 320));
    assert_eq!(dims(&make_thumb(&src, 270, 320).unwrap()), (240, 320));
    assert_eq!(dims(&make_thumb(&src, 180, 320).unwrap()), (320, 240));
    assert_eq!(dims(&make_thumb(&src, 0, 320).unwrap()), (320, 240));
}

#[test]
fn make_thumb_outputs_jpeg_and_never_upscales() {
    let out = make_thumb(&png(100, 50), 0, 320).unwrap();
    assert_eq!(&out[..2], &[0xFF, 0xD8]);
    assert_eq!(dims(&out), (100, 50));
    assert_eq!(
        dims(&make_thumb(&png(100, 50), 90, 320).unwrap()),
        (50, 100)
    );
}

#[test]
fn make_thumb_ignores_embedded_exif_orientation() {
    // Our fixture's IFD0 says Orientation=1; patch it to 6 (rotate 90). MediaStore (0) wins.
    let mut f = jpeg_with_exif_thumb(400, 300, 160, 120);
    let pos = f.windows(2).position(|w| w == [0x12, 0x01]).unwrap();
    f[pos + 8] = 6;
    assert_eq!(dims(&make_thumb(&f, 0, 320).unwrap()), (320, 240));
}

#[test]
fn make_thumb_undecodable_is_unsupported() {
    assert!(matches!(
        make_thumb(b"not an image", 0, 320),
        Err(ThumbError::Unsupported)
    ));
}

// ---------- thumb_from_exif (aspect check) ----------

#[test]
fn exif_thumb_used_only_when_aspect_matches() {
    let f = jpeg_with_exif_thumb(4000, 3000, 160, 120);
    let t = thumb_from_exif(&f, 4000, 3000, 0).expect("4:3 matches");
    assert_eq!(dims(&t), (160, 120));
    // 90°: thumb is stored unrotated like the main image (MediaStore w/h are stored dims).
    assert_eq!(
        dims(&thumb_from_exif(&f, 4000, 3000, 90).unwrap()),
        (120, 160)
    );
    // Some providers report display dims; accept the swap for 90/270.
    assert!(thumb_from_exif(&f, 3000, 4000, 90).is_some());
    assert!(thumb_from_exif(&f, 3000, 4000, 0).is_none());
    assert!(thumb_from_exif(&f, 1920, 1080, 0).is_none()); // 16:9 crop, 4:3 thumb
    assert!(thumb_from_exif(&f, 4150, 3000, 0).is_some()); // within 5%
    assert!(thumb_from_exif(&f, 0, 0, 0).is_none()); // unknown dims: can't verify
}

#[test]
fn exif_thumb_scaled_down_to_max_edge() {
    let f = jpeg_with_exif_thumb(4000, 3000, 400, 300);
    assert_eq!(
        dims(&thumb_from_exif(&f, 4000, 3000, 0).unwrap()),
        (320, 240)
    );
}

// ---------- URI + responses ----------

#[test]
fn parse_uris() {
    assert_eq!(
        parse_thumb_uri("thumb://localhost/0A1B2C3D4E5F6G/1000000021"),
        Some(("0A1B2C3D4E5F6G".into(), 1000000021))
    );
    assert_eq!(
        parse_thumb_uri("http://thumb.localhost/0A1B2C3D4E5F6G/42"),
        Some(("0A1B2C3D4E5F6G".into(), 42))
    );
    assert_eq!(
        parse_thumb_uri("https://original.localhost/S/7?x=1"),
        Some(("S".into(), 7))
    );
    assert_eq!(
        parse_thumb_uri("original://localhost/192.168.1.5%3A5555/7"),
        Some(("192.168.1.5:5555".into(), 7))
    );
    assert_eq!(parse_thumb_uri("thumb://localhost/S/abc"), None);
    assert_eq!(parse_thumb_uri("thumb://localhost/S"), None);
    assert_eq!(parse_thumb_uri("thumb://localhost//7"), None);
    assert_eq!(parse_thumb_uri("thumb://localhost/S/7/x"), None);
    assert_eq!(parse_thumb_uri("thumb://evil.com/S/7"), None);
    assert_eq!(parse_thumb_uri("http://example.com/S/7"), None);
    assert_eq!(parse_thumb_uri("garbage"), None);
}

#[test]
fn responses() {
    let r = image_response(vec![1, 2, 3], "image/jpeg");
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "image/jpeg");
    assert_eq!(r.headers()["cache-control"], "max-age=31536000, immutable");
    assert_eq!(r.body(), &vec![1, 2, 3]);
    let n = not_found();
    assert_eq!(n.status(), 404);
    assert!(n.body().is_empty());
}

// ---------- LIFO limiter ----------

#[tokio::test]
async fn limiter_hands_permits_to_newest_waiter() {
    let lim = Arc::new(LifoLimiter::new(1));
    let held = lim.acquire().await;
    let order = Arc::new(Mutex::new(Vec::new()));
    let mut tasks = Vec::new();
    for i in 0..3 {
        let (lim, order) = (lim.clone(), order.clone());
        tasks.push(tokio::spawn(async move {
            let _p = lim.acquire().await;
            order.lock().unwrap().push(i);
        }));
        tokio::time::sleep(Duration::from_millis(20)).await; // enqueue in order 0,1,2
    }
    drop(held);
    for t in tasks {
        t.await.unwrap();
    }
    assert_eq!(*order.lock().unwrap(), vec![2, 1, 0]);
}

#[tokio::test]
async fn limiter_cancelled_waiter_does_not_leak_permit() {
    let lim = Arc::new(LifoLimiter::new(1));
    let held = lim.acquire().await;
    let l2 = lim.clone();
    let w = tokio::spawn(async move {
        let _p = l2.acquire().await;
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    w.abort();
    let _ = w.await;
    drop(held);
    tokio::time::timeout(Duration::from_secs(1), lim.acquire())
        .await
        .expect("permit available again");
}

// ---------- ThumbService ----------

/// FakeDevice wrapper counting operations and the peak number of concurrent ones.
#[derive(Default)]
struct Counting {
    inner: FakeDevice,
    heads: AtomicUsize,
    pulls: AtomicUsize,
    mthumbs: AtomicUsize,
    active: AtomicUsize,
    peak: AtomicUsize,
    delay_ms: u64,
}

impl Counting {
    async fn op<T>(&self, f: impl Future<Output = T>) -> T {
        let now = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        if self.delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
        }
        let r = f.await;
        self.active.fetch_sub(1, Ordering::SeqCst);
        r
    }
    fn heads(&self) -> usize {
        self.heads.load(Ordering::SeqCst)
    }
    fn pulls(&self) -> usize {
        self.pulls.load(Ordering::SeqCst)
    }
    fn mthumbs(&self) -> usize {
        self.mthumbs.load(Ordering::SeqCst)
    }
}

impl Device for Counting {
    async fn list_media(&self) -> Result<Vec<RawMedia>, DeviceError> {
        self.inner.list_media().await
    }
    async fn read_head(&self, path: &str, max: usize) -> Result<Vec<u8>, DeviceError> {
        self.heads.fetch_add(1, Ordering::SeqCst);
        self.op(self.inner.read_head(path, max)).await
    }
    async fn pull(&self, path: &str, local: &Path) -> Result<(), DeviceError> {
        self.pulls.fetch_add(1, Ordering::SeqCst);
        self.op(self.inner.pull(path, local)).await
    }
    async fn stat_hash(&self, path: &str) -> Result<crate::device::RemoteFileInfo, DeviceError> {
        self.inner.stat_hash(path).await
    }
    async fn media_thumbnail(&self, id: u64, video: bool) -> Result<Vec<u8>, DeviceError> {
        self.mthumbs.fetch_add(1, Ordering::SeqCst);
        self.op(self.inner.media_thumbnail(id, video)).await
    }
    async fn trash(&self, id: u64) -> Result<(), DeviceError> {
        self.inner.trash(id).await
    }
    async fn is_trashed(&self, id: u64) -> Result<bool, DeviceError> {
        self.inner.is_trashed(id).await
    }
}

/// Adds an item to the fake device and returns it as the device lists it.
fn add(
    dev: &Counting,
    id: u64,
    path: &str,
    mime: &str,
    w: u32,
    h: u32,
    bytes: Vec<u8>,
) -> RawMedia {
    let mut m = media(id, path);
    m.mime = mime.into();
    m.width = w;
    m.height = h;
    m.size = bytes.len() as u64;
    m.modified_s = 1_700_000_000;
    dev.inner.add(m.clone(), bytes, m.modified_s);
    m
}

/// Big padding so the file exceeds HEAD_BYTES (forces the EXIF or pull path).
fn big(mut jpeg: Vec<u8>) -> Vec<u8> {
    // Bytes after EOI are ignored by decoders.
    jpeg.extend(std::iter::repeat_n(0u8, HEAD_BYTES + 1));
    jpeg
}

fn service(dev: Arc<Counting>) -> (ThumbService<Counting>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    (
        ThumbService::new(dev, "SER".into(), dir.path().to_path_buf()),
        dir,
    )
}

#[tokio::test]
async fn get_uses_exif_thumb_without_pull_and_caches() {
    let dev = Arc::new(Counting::default());
    let it = add(
        &dev,
        1,
        "DCIM/Camera/a.jpg",
        "image/jpeg",
        4000,
        3000,
        big(jpeg_with_exif_thumb(4000, 3000, 160, 120)),
    );
    let (svc, dir) = service(dev.clone());
    let t = svc.get(&it).await.unwrap();
    assert_eq!(dims(&t), (160, 120));
    assert_eq!((dev.heads(), dev.pulls()), (1, 0));
    let cached = dir
        .path()
        .join(format!("thumbs/SER/1-{}-1700000000.jpg", it.size));
    assert_eq!(std::fs::read(&cached).unwrap(), t);
    // Cache hit: no device access.
    assert_eq!(svc.get(&it).await.unwrap(), t);
    assert_eq!((dev.heads(), dev.pulls()), (1, 0));
    // No temp files left behind.
    let names: Vec<_> = std::fs::read_dir(dir.path().join("thumbs/SER"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
}

#[tokio::test]
async fn get_falls_back_to_pull_when_exif_aspect_mismatches() {
    let dev = Arc::new(Counting::default());
    // Main image 640x360 (16:9), embedded thumb 4:3 -> must ignore and decode the full file.
    let it = add(
        &dev,
        2,
        "DCIM/Camera/b.jpg",
        "image/jpeg",
        640,
        360,
        big(jpeg_with_exif_thumb(640, 360, 160, 120)),
    );
    let (svc, _dir) = service(dev.clone());
    assert_eq!(dims(&svc.get(&it).await.unwrap()), (320, 180));
    assert_eq!((dev.heads(), dev.pulls()), (1, 1));
}

#[tokio::test]
async fn get_pulls_jpeg_without_exif_and_rotates() {
    let dev = Arc::new(Counting::default());
    let mut it = add(
        &dev,
        3,
        "WA/c.jpg",
        "image/jpeg",
        800,
        600,
        big(jpeg(800, 600)),
    );
    it.orientation = 90;
    let (svc, dir) = service(dev.clone());
    assert_eq!(dims(&svc.get(&it).await.unwrap()), (240, 320));
    assert_eq!((dev.heads(), dev.pulls()), (1, 1));
    let n = std::fs::read_dir(dir.path().join("thumbs/SER"))
        .unwrap()
        .count();
    assert_eq!(n, 1, "pull temp file removed");
}

#[tokio::test]
async fn small_files_are_read_via_head_only() {
    let dev = Arc::new(Counting::default());
    let it = add(
        &dev,
        4,
        "Pictures/Screenshots/s.png",
        "image/png",
        100,
        200,
        png(100, 200),
    );
    let (svc, _dir) = service(dev.clone());
    assert_eq!(dims(&svc.get(&it).await.unwrap()), (100, 200));
    assert_eq!((dev.heads(), dev.pulls()), (1, 0));
}

#[tokio::test]
async fn video_and_heic_use_media_thumbnail_never_pull() {
    let dev = Arc::new(Counting::default());
    let v = add(
        &dev,
        5,
        "DCIM/Camera/v.mp4",
        "video/mp4",
        1920,
        1080,
        vec![0; 10],
    );
    let h = add(
        &dev,
        6,
        "DCIM/Camera/h.heic",
        "image/heic",
        4000,
        3000,
        vec![0; 10],
    );
    let d = add(
        &dev,
        7,
        "DCIM/Camera/r.dng",
        "image/x-adobe-dng",
        4000,
        3000,
        vec![0; 10],
    );
    dev.inner.set_media_thumb(5, true, jpeg(180, 320));
    dev.inner.set_media_thumb(6, false, jpeg(400, 300));
    dev.inner.set_media_thumb(7, false, jpeg(400, 300));
    let (svc, _dir) = service(dev.clone());
    // Orientation is ignored: MediaStore thumbs are already display-oriented.
    let mut v = v;
    v.orientation = 90;
    assert_eq!(dims(&svc.get(&v).await.unwrap()), (180, 320));
    assert_eq!(dims(&svc.get(&h).await.unwrap()), (320, 240));
    assert_eq!(dims(&svc.get(&d).await.unwrap()), (320, 240));
    assert_eq!((dev.heads(), dev.pulls(), dev.mthumbs()), (0, 0, 3));
}

#[tokio::test]
async fn media_thumbnail_failure_is_unsupported_and_remembered() {
    let dev = Arc::new(Counting::default());
    let v = add(
        &dev,
        5,
        "DCIM/Camera/v.mp4",
        "video/mp4",
        1920,
        1080,
        vec![0; 10],
    );
    let (svc, _dir) = service(dev.clone());
    assert!(matches!(svc.get(&v).await, Err(ThumbError::Unsupported)));
    assert!(matches!(svc.get(&v).await, Err(ThumbError::Unsupported)));
    assert_eq!((dev.pulls(), dev.mthumbs()), (0, 1));
}

#[tokio::test]
async fn jpeg_without_exif_uses_media_thumb_when_aspect_matches() {
    let dev = Arc::new(Counting::default());
    let it = add(
        &dev,
        9,
        "x/a.jpg",
        "image/jpeg",
        4000,
        3000,
        big(jpeg(8, 6)),
    );
    dev.inner.set_media_thumb(9, false, jpeg(378, 284));
    let (svc, _dir) = service(dev.clone());
    assert_eq!(dims(&svc.get(&it).await.unwrap()), (320, 240));
    assert_eq!((dev.pulls(), dev.mthumbs()), (0, 1));
}

#[tokio::test]
async fn media_thumb_aspect_uses_display_orientation() {
    let dev = Arc::new(Counting::default());
    // Stored 4000x3000 with orientation 90 => display 3000x4000 (portrait thumb).
    let mut it = add(
        &dev,
        9,
        "x/a.jpg",
        "image/jpeg",
        4000,
        3000,
        big(jpeg(8, 6)),
    );
    it.orientation = 90;
    dev.inner.set_media_thumb(9, false, jpeg(378, 504));
    let (svc, _dir) = service(dev.clone());
    assert_eq!(dims(&svc.get(&it).await.unwrap()), (240, 320));
    assert_eq!(dev.pulls(), 0);
}

#[tokio::test]
async fn jpeg_falls_back_to_pull_when_media_thumb_aspect_differs() {
    let dev = Arc::new(Counting::default());
    let it = add(
        &dev,
        9,
        "x/a.jpg",
        "image/jpeg",
        4000,
        3000,
        big(jpeg(8, 6)),
    );
    dev.inner.set_media_thumb(9, false, jpeg(300, 400));
    let (svc, _dir) = service(dev.clone());
    assert_eq!(dims(&svc.get(&it).await.unwrap()), (8, 6));
    assert_eq!((dev.pulls(), dev.mthumbs()), (1, 1));
}

#[tokio::test]
async fn undecodable_is_unsupported_and_remembered() {
    let dev = Arc::new(Counting::default());
    let it = add(
        &dev,
        8,
        "x/bad.jpg",
        "image/jpeg",
        10,
        10,
        vec![0xFF, 0xD8, 1, 2, 3],
    );
    let (svc, _dir) = service(dev.clone());
    assert!(matches!(svc.get(&it).await, Err(ThumbError::Unsupported)));
    assert!(matches!(svc.get(&it).await, Err(ThumbError::Unsupported)));
    assert_eq!(dev.heads() + dev.pulls(), 1);
}

#[tokio::test]
async fn device_errors_propagate() {
    let dev = Arc::new(Counting::default());
    let mut it = media(9, "x/missing.jpg");
    it.size = 10;
    let (svc, _dir) = service(dev.clone());
    assert!(matches!(svc.get(&it).await, Err(ThumbError::Device(_))));
}

#[tokio::test]
async fn concurrent_gets_for_same_item_coalesce() {
    let dev = Arc::new(Counting {
        delay_ms: 30,
        ..Default::default()
    });
    let it = add(
        &dev,
        10,
        "a/x.jpg",
        "image/jpeg",
        800,
        600,
        big(jpeg(800, 600)),
    );
    let (svc, _dir) = service(dev.clone());
    let svc = Arc::new(svc);
    let mut ts = Vec::new();
    for _ in 0..5 {
        let (svc, it) = (svc.clone(), it.clone());
        ts.push(tokio::spawn(async move { svc.get(&it).await.unwrap() }));
    }
    let mut outs = Vec::new();
    for t in ts {
        outs.push(t.await.unwrap());
    }
    assert!(outs.windows(2).all(|w| w[0] == w[1]));
    assert_eq!((dev.heads(), dev.pulls()), (1, 1));
}

#[tokio::test]
async fn at_most_three_device_ops_at_once() {
    let dev = Arc::new(Counting {
        delay_ms: 20,
        ..Default::default()
    });
    let mut items = Vec::new();
    for i in 0..12 {
        items.push(add(
            &dev,
            100 + i,
            &format!("p/{i}.png"),
            "image/png",
            4,
            4,
            png(4, 4),
        ));
    }
    let (svc, _dir) = service(dev.clone());
    let svc = Arc::new(svc);
    let mut ts = Vec::new();
    for it in items {
        let svc = svc.clone();
        ts.push(tokio::spawn(async move { svc.get(&it).await.unwrap() }));
    }
    for t in ts {
        t.await.unwrap();
    }
    assert_eq!(dev.heads(), 12);
    assert_eq!(dev.peak.load(Ordering::SeqCst), 3);
}

// ---------- originals ----------

#[tokio::test]
async fn original_pulled_once_into_cache() {
    let dev = Arc::new(Counting::default());
    let it = add(
        &dev,
        20,
        "DCIM/Camera/V.MP4",
        "video/mp4",
        1,
        1,
        b"videodata".to_vec(),
    );
    let (svc, dir) = service(dev.clone());
    let p = svc.get_original(&it).await.unwrap();
    assert_eq!(p, dir.path().join("originals/SER/20-9-1700000000.mp4"));
    assert_eq!(std::fs::read(&p).unwrap(), b"videodata");
    assert_eq!(svc.get_original(&it).await.unwrap(), p);
    assert_eq!(dev.pulls(), 1);
    let n = std::fs::read_dir(dir.path().join("originals/SER"))
        .unwrap()
        .count();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn original_size_mismatch_is_error_and_not_cached() {
    let dev = Arc::new(Counting::default());
    let mut it = add(&dev, 21, "a/b.jpg", "image/jpeg", 1, 1, b"12345".to_vec());
    it.size = 99; // listing is stale
    let (svc, dir) = service(dev.clone());
    assert!(matches!(
        svc.get_original(&it).await,
        Err(ThumbError::Changed(_))
    ));
    let n = std::fs::read_dir(dir.path().join("originals/SER"))
        .unwrap()
        .count();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn originals_evicted_oldest_first_over_cap() {
    let dev = Arc::new(Counting::default());
    let a = add(&dev, 30, "a/a.jpg", "image/jpeg", 1, 1, vec![1; 100]);
    let b = add(&dev, 31, "a/b.jpg", "image/jpeg", 1, 1, vec![2; 100]);
    let c = add(&dev, 32, "a/c.jpg", "image/jpeg", 1, 1, vec![3; 100]);
    let (svc, _dir) = service(dev.clone());
    let svc = svc.with_originals_cap(250);
    let old = filetime::FileTime::from_unix_time(1_000_000, 0);
    let pa = svc.get_original(&a).await.unwrap();
    filetime::set_file_mtime(&pa, old).unwrap();
    let pb = svc.get_original(&b).await.unwrap();
    filetime::set_file_mtime(&pb, filetime::FileTime::from_unix_time(2_000_000, 0)).unwrap();
    // Access a again -> a becomes most recent, b is now oldest.
    assert_eq!(svc.get_original(&a).await.unwrap(), pa);
    let pc = svc.get_original(&c).await.unwrap();
    assert!(pa.exists());
    assert!(!pb.exists());
    assert!(pc.exists());
    assert_eq!(dev.pulls(), 3);
}

// ---------- real phone (read-only) ----------

/// `PXLBLDR_SERIAL=<serial> cargo test real_phone_exif_thumbnail -- --ignored`
#[tokio::test]
#[ignore]
async fn real_phone_exif_thumbnail() {
    use crate::device::AdbDevice;
    let serial = std::env::var("PXLBLDR_SERIAL").expect("PXLBLDR_SERIAL");
    let adb = crate::device::locate_adb(None).unwrap();
    let dev = AdbDevice::new(adb, serial);
    let items = dev.list_media().await.unwrap();
    let it = items
        .iter()
        .filter(|m| m.rel_dir == "DCIM/Camera/" && m.mime == "image/jpeg")
        .min_by_key(|m| m.id)
        .expect("a DCIM/Camera JPEG");
    let head = dev.read_head(&it.path, HEAD_BYTES).await.unwrap();
    let t = extract_exif_thumbnail(&head).expect("Pixel JPEG has an EXIF thumbnail");
    let (tw, th) = dims(&t);
    eprintln!(
        "{} {}x{} o={} -> exif thumb {tw}x{th}",
        it.path, it.width, it.height, it.orientation
    );
    assert!(thumb_from_exif(&head, it.width, it.height, it.orientation).is_some());
}
