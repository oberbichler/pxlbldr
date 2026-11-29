//! Thumbnails and originals for the grid/viewer, served via the `thumb://` and `original://`
//! protocols (registered by the app in `lib.rs`; this module provides the pure helpers).
//!
//! Strategy for `ThumbService::get` (cache file `<cache>/thumbs/<serial>/<id>-<size>-<modified_s>.jpg`):
//! 1. cache hit → bytes;
//! 2. mime not JPEG/PNG/WebP (video, HEIC, DNG, GIF …) → MediaStore's thumbnail via
//!    `media_thumbnail` (never a pull); failure → `Unsupported`;
//! 3. `read_head(128 KiB)`: if that is the whole file, decode it directly; for JPEG, use the
//!    EXIF IFD1 thumbnail if its aspect ratio matches the item's (±5 %);
//! 4. otherwise MediaStore's thumbnail if its aspect matches the item's display aspect, else `pull` to a temp file, decode, resize.
//!
//! Orientation: `RawMedia.orientation` holds MediaStore **degrees** (0/90/180/270), which is
//! authoritative. EXIF orientation tags inside the file are ignored (the `image` crate does not
//! apply them on decode, and we never call `apply_orientation`). MediaStore `width`/`height`
//! are the *stored* (unrotated) pixel dimensions — verified on the Pixel 8 (a WhatsApp JPEG
//! with orientation=90 lists 3840×2160 and its SOF says 3840×2160) — so the EXIF thumbnail,
//! which is also stored unrotated, is compared against them directly; for 90/270 the swapped
//! ratio is accepted too in case a provider reports display dimensions.
//!
//! Device access (head reads and pulls, for thumbnails and originals) is limited to
//! `DEVICE_SLOTS` concurrent operations; waiting requests are served newest-first (LIFO) so
//! the tiles the user is looking at right now win. Nothing is ever written to the phone.
use crate::device::{Device, DeviceError, RawMedia};
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::oneshot;

pub const MAX_EDGE: u32 = 320;
pub const HEAD_BYTES: usize = 128 * 1024;
pub const DEVICE_SLOTS: usize = 3;
pub const ORIGINALS_CAP: u64 = 2 * 1024 * 1024 * 1024;
const JPEG_QUALITY: u8 = 80;
const ASPECT_TOLERANCE: f64 = 0.05;
const CACHE_CONTROL: &str = "max-age=31536000, immutable";
const TMP_PREFIX: &str = ".tmp-";

#[derive(thiserror::Error, Debug)]
pub enum ThumbError {
    /// Video, HEIC, DNG, or anything the decoder can't handle. The protocol answers 404.
    #[error("unsupported media")]
    Unsupported,
    #[error(transparent)]
    Device(#[from] DeviceError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// The pulled file doesn't match the listing (changed on the phone since listing).
    #[error("file changed on device: {0}")]
    Changed(String),
}

// ---------------------------------------------------------------------------------------------
// Pure image helpers
// ---------------------------------------------------------------------------------------------

/// The EXIF IFD1 JPEG thumbnail (JPEGInterchangeFormat/-Length) of a JPEG, from the file's
/// head (it lives inside APP1, so the first 128 KiB suffice).
pub fn extract_exif_thumbnail(head: &[u8]) -> Option<Vec<u8>> {
    use exif::{In, Reader, Tag};
    if !head.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let exif = Reader::new()
        .continue_on_error(true)
        .read_from_container(&mut Cursor::new(head))
        .or_else(|e| e.distill_partial_result(|_| {}))
        .ok()?;
    let off = exif
        .get_field(Tag::JPEGInterchangeFormat, In::THUMBNAIL)?
        .value
        .get_uint(0)? as usize;
    let len = exif
        .get_field(Tag::JPEGInterchangeFormatLength, In::THUMBNAIL)?
        .value
        .get_uint(0)? as usize;
    let data = exif.buf().get(off..off.checked_add(len)?)?;
    data.starts_with(&[0xFF, 0xD8]).then(|| data.to_vec())
}

/// Decode (JPEG/PNG/WebP), downscale to fit `max_edge` (never upscale), rotate clockwise by
/// `orientation` degrees, encode JPEG q80. EXIF orientation inside `data` is ignored.
pub fn make_thumb(data: &[u8], orientation: u16, max_edge: u32) -> Result<Vec<u8>, ThumbError> {
    let img = image::load_from_memory(data).map_err(|_| ThumbError::Unsupported)?;
    let img = if img.width() > max_edge || img.height() > max_edge {
        img.thumbnail(max_edge, max_edge)
    } else {
        img
    };
    let img = match orientation {
        90 => img.rotate90(),
        180 => img.rotate180(),
        270 => img.rotate270(),
        _ => img,
    };
    let rgb = img.to_rgb8();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode_image(&rgb)
        .map_err(|_| ThumbError::Unsupported)?;
    Ok(out)
}

/// Thumbnail from the EXIF thumbnail in `head`, only if its aspect ratio matches the item's
/// `width`×`height` within ±5 % (else it may show a different crop). `None` → caller falls back.
pub fn thumb_from_exif(head: &[u8], width: u32, height: u32, orientation: u16) -> Option<Vec<u8>> {
    if width == 0 || height == 0 {
        return None;
    }
    let t = extract_exif_thumbnail(head)?;
    let (tw, th) = image::ImageReader::new(Cursor::new(&t))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    if tw == 0 || th == 0 {
        return None;
    }
    let rt = tw as f64 / th as f64;
    let close = |w: u32, h: u32| ((rt / (w as f64 / h as f64)) - 1.0).abs() <= ASPECT_TOLERANCE;
    let ok = close(width, height) || (matches!(orientation, 90 | 270) && close(height, width));
    if !ok {
        return None;
    }
    make_thumb(&t, orientation, MAX_EDGE).ok()
}

/// Formats we decode ourselves from the file; everything else (video, HEIC, DNG, GIF …) goes
/// through MediaStore's thumbnail.
fn decodable_mime(mime: &str) -> bool {
    matches!(mime, "image/jpeg" | "image/png" | "image/webp")
}

/// True if a (display-oriented) MediaStore thumbnail's aspect matches the item's display
/// aspect (stored width/height, swapped for 90/270) within ±5 %.
pub fn media_thumb_matches(thumb: &[u8], width: u32, height: u32, orientation: u16) -> bool {
    if width == 0 || height == 0 {
        return false;
    }
    let Some((tw, th)) = image::ImageReader::new(Cursor::new(thumb))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
    else {
        return false;
    };
    if tw == 0 || th == 0 {
        return false;
    }
    let (w, h) = if matches!(orientation, 90 | 270) {
        (height, width)
    } else {
        (width, height)
    };
    ((tw as f64 / th as f64) / (w as f64 / h as f64) - 1.0).abs() <= ASPECT_TOLERANCE
}

// ---------------------------------------------------------------------------------------------
// Protocol helpers
// ---------------------------------------------------------------------------------------------

/// Parse `<scheme>://localhost/<serial>/<id>` (macOS/Linux) or
/// `http(s)://<scheme>.localhost/<serial>/<id>` (Windows). Works for `thumb` and `original`.
/// The serial may be percent-encoded (e.g. `192.168.1.5%3A5555`).
pub fn parse_thumb_uri(uri: &str) -> Option<(String, u64)> {
    let (scheme, rest) = uri.split_once("://")?;
    let rest = rest.split(['?', '#']).next()?;
    let (host, path) = rest.split_once('/')?;
    let host_ok = match scheme {
        "http" | "https" => host
            .strip_suffix(".localhost")
            .is_some_and(|s| !s.is_empty() && !s.contains('.')),
        _ => host == "localhost",
    };
    if !host_ok {
        return None;
    }
    let mut segs = path.split('/');
    let serial = percent_decode(segs.next()?)?;
    let id = segs.next()?.parse().ok()?;
    if serial.is_empty() || segs.next().is_some() {
        return None;
    }
    Some((serial, id))
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// 200 with `Content-Type: mime` and a one-year immutable cache header.
pub fn image_response(bytes: Vec<u8>, mime: &str) -> tauri::http::Response<Vec<u8>> {
    use tauri::http::header::{self, HeaderValue};
    let ct = HeaderValue::from_str(mime)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    tauri::http::Response::builder()
        .status(200)
        .header(header::CONTENT_TYPE, ct)
        .header(header::CACHE_CONTROL, CACHE_CONTROL)
        .body(bytes)
        .unwrap_or_else(|_| not_found())
}

/// 404 with an empty body (the UI shows a placeholder icon).
pub fn not_found() -> tauri::http::Response<Vec<u8>> {
    let mut r = tauri::http::Response::new(Vec::new());
    *r.status_mut() = tauri::http::StatusCode::NOT_FOUND;
    r
}

// ---------------------------------------------------------------------------------------------
// LIFO concurrency limiter
// ---------------------------------------------------------------------------------------------

/// Counting limiter whose waiters are woken newest-first. Cancel-safe: a waiter dropped after
/// being handed a permit passes it on.
pub(crate) struct LifoLimiter {
    max: usize,
    st: Mutex<LifoState>,
}

struct LifoState {
    active: usize,
    waiters: Vec<oneshot::Sender<()>>,
}

pub(crate) struct Permit<'a> {
    lim: &'a LifoLimiter,
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.lim.release();
    }
}

struct Waiter<'a> {
    lim: &'a LifoLimiter,
    rx: Option<oneshot::Receiver<()>>,
}

impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        if let Some(mut rx) = self.rx.take() {
            rx.close();
            if rx.try_recv().is_ok() {
                // Granted but never used: hand it on.
                self.lim.release();
            }
        }
    }
}

impl LifoLimiter {
    pub fn new(max: usize) -> Self {
        Self {
            max: max.max(1),
            st: Mutex::new(LifoState {
                active: 0,
                waiters: Vec::new(),
            }),
        }
    }

    pub async fn acquire(&self) -> Permit<'_> {
        loop {
            let rx = {
                let mut st = self.st.lock().unwrap();
                if st.active < self.max {
                    st.active += 1;
                    return Permit { lim: self };
                }
                let (tx, rx) = oneshot::channel();
                st.waiters.push(tx);
                rx
            };
            let mut w = Waiter {
                lim: self,
                rx: Some(rx),
            };
            let got = w.rx.as_mut().expect("set above").await;
            w.rx = None;
            if got.is_ok() {
                return Permit { lim: self }; // permit transferred, `active` unchanged
            }
        }
    }

    fn release(&self) {
        let mut st = self.st.lock().unwrap();
        while let Some(tx) = st.waiters.pop() {
            if tx.send(()).is_ok() {
                return;
            }
        }
        st.active -= 1;
    }
}

/// Per-key async mutexes so concurrent requests for the same file coalesce.
#[derive(Default)]
struct KeyLocks {
    map: Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>,
}

impl KeyLocks {
    async fn lock(&self, key: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let m = {
            let mut map = self.map.lock().unwrap();
            map.retain(|_, w| w.strong_count() > 0);
            match map.get(key).and_then(Weak::upgrade) {
                Some(m) => m,
                None => {
                    let m = Arc::new(tokio::sync::Mutex::new(()));
                    map.insert(key.to_string(), Arc::downgrade(&m));
                    m
                }
            }
        };
        m.lock_owned().await
    }
}

// ---------------------------------------------------------------------------------------------
// Service
// ---------------------------------------------------------------------------------------------

/// Thumbnail + original cache for one connected device. Workers are not spawned: requests run
/// on the caller's task and queue on a LIFO limiter, so this works on any tokio runtime
/// (including Tauri's) and construction needs no runtime at all.
pub struct ThumbService<D: Device> {
    dev: Arc<D>,
    serial: String,
    thumbs_dir: PathBuf,
    originals_root: PathBuf,
    originals_dir: PathBuf,
    slots: LifoLimiter,
    cpu: tokio::sync::Semaphore,
    locks: KeyLocks,
    unsupported: Mutex<HashSet<String>>,
    originals_cap: u64,
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Filesystem-safe directory name for a serial (wireless serials contain `:`).
fn safe_component(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn original_ext(item: &RawMedia) -> String {
    let from_name = item
        .name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase());
    if let Some(e) = from_name
        .filter(|e| !e.is_empty() && e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric()))
    {
        return e;
    }
    match item.mime.as_str() {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/heic" => "heic",
        "video/mp4" => "mp4",
        _ => "bin",
    }
    .into()
}

fn remove_tmp_files(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(TMP_PREFIX) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

fn touch(path: &Path) {
    let _ = crate::fsutil::set_times(path, std::time::SystemTime::now());
}

/// Delete the least recently used originals (by mtime, which we touch on every access) under
/// `root/*/` until the total is ≤ `cap`. `keep` is never deleted.
fn evict_originals(root: &Path, cap: u64, keep: &Path) {
    let mut files = Vec::new();
    let mut total = 0u64;
    for dir in std::fs::read_dir(root).into_iter().flatten().flatten() {
        for e in std::fs::read_dir(dir.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let Ok(md) = e.metadata() else { continue };
            if !md.is_file() || e.file_name().to_string_lossy().starts_with(TMP_PREFIX) {
                continue;
            }
            total += md.len();
            let mtime = filetime::FileTime::from_last_modification_time(&md);
            files.push((mtime, md.len(), e.path()));
        }
    }
    if total <= cap {
        return;
    }
    files.sort();
    for (_, len, path) in files {
        if total <= cap {
            break;
        }
        if path == keep {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

impl<D: Device + 'static> ThumbService<D> {
    pub fn new(dev: Arc<D>, serial: String, cache_dir: PathBuf) -> Self {
        let comp = safe_component(&serial);
        let thumbs_dir = cache_dir.join("thumbs").join(&comp);
        let originals_root = cache_dir.join("originals");
        let originals_dir = originals_root.join(&comp);
        // Leftovers from a crash (partial pulls / writes).
        remove_tmp_files(&thumbs_dir);
        remove_tmp_files(&originals_dir);
        let cpus = std::thread::available_parallelism().map_or(2, |n| n.get());
        Self {
            dev,
            serial,
            thumbs_dir,
            originals_root,
            originals_dir,
            slots: LifoLimiter::new(DEVICE_SLOTS),
            cpu: tokio::sync::Semaphore::new(cpus.max(2)),
            locks: KeyLocks::default(),
            unsupported: Mutex::new(HashSet::new()),
            originals_cap: ORIGINALS_CAP,
        }
    }

    /// Override the 2 GB originals cap (tests).
    pub fn with_originals_cap(mut self, cap: u64) -> Self {
        self.originals_cap = cap;
        self
    }

    pub fn serial(&self) -> &str {
        &self.serial
    }

    fn file_stem(item: &RawMedia) -> String {
        format!("{}-{}-{}", item.id, item.size, item.modified_s)
    }

    fn tmp_path(dir: &Path) -> PathBuf {
        let n = TMP_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        dir.join(format!("{TMP_PREFIX}{}-{n}", std::process::id()))
    }

    /// JPEG thumbnail bytes (≤ 320 px edge) for `item`.
    pub async fn get(&self, item: &RawMedia) -> Result<Vec<u8>, ThumbError> {
        let stem = Self::file_stem(item);
        let path = self.thumbs_dir.join(format!("{stem}.jpg"));
        if let Ok(b) = tokio::fs::read(&path).await {
            return Ok(b);
        }
        let key = format!("t/{stem}");
        let _g = self.locks.lock(&key).await;
        if self.unsupported.lock().unwrap().contains(&key) {
            return Err(ThumbError::Unsupported);
        }
        if let Ok(b) = tokio::fs::read(&path).await {
            return Ok(b); // produced by a concurrent request while we waited
        }
        match self.generate(item).await {
            Ok(bytes) => {
                self.write_atomic(&path, &bytes).await?;
                Ok(bytes)
            }
            Err(ThumbError::Unsupported) => {
                self.unsupported.lock().unwrap().insert(key);
                Err(ThumbError::Unsupported)
            }
            Err(e) => Err(e),
        }
    }

    async fn generate(&self, item: &RawMedia) -> Result<Vec<u8>, ThumbError> {
        let o = item.orientation;
        if !decodable_mime(&item.mime) {
            // Video, HEIC, DNG …: MediaStore's thumbnail is already display-oriented.
            let video = item.mime.starts_with("video/");
            let bytes = match self.media_thumb(item.id, video).await {
                Ok(b) => b,
                Err(DeviceError::Command(_)) => return Err(ThumbError::Unsupported),
                Err(e) => return Err(e.into()),
            };
            return self.cpu(move || make_thumb(&bytes, 0, MAX_EDGE)).await?;
        }
        let small = item.size > 0 && item.size <= HEAD_BYTES as u64;
        if small || item.mime == "image/jpeg" {
            let head = {
                let _p = self.slots.acquire().await;
                self.dev.read_head(&item.path, HEAD_BYTES).await?
            };
            if small && head.len() as u64 == item.size {
                return self.cpu(move || make_thumb(&head, o, MAX_EDGE)).await?;
            }
            let (w, h) = (item.width, item.height);
            if let Some(t) = self.cpu(move || thumb_from_exif(&head, w, h, o)).await? {
                return Ok(t);
            }
        }
        // Cheaper than pulling the full file: MediaStore's own thumbnail, if it shows the
        // same picture (display-oriented, so no rotation).
        if let Ok(bytes) = self.media_thumb(item.id, false).await {
            let (w, h) = (item.width, item.height);
            let t = self
                .cpu(move || {
                    media_thumb_matches(&bytes, w, h, o)
                        .then(|| make_thumb(&bytes, 0, MAX_EDGE).ok())
                        .flatten()
                })
                .await?;
            if let Some(t) = t {
                return Ok(t);
            }
        }
        tokio::fs::create_dir_all(&self.thumbs_dir).await?;
        let tmp = Self::tmp_path(&self.thumbs_dir);
        let pulled = {
            let _p = self.slots.acquire().await;
            self.dev.pull(&item.path, &tmp).await
        };
        let data = match pulled {
            Ok(()) => tokio::fs::read(&tmp).await.map_err(ThumbError::from),
            Err(e) => Err(e.into()),
        };
        let _ = tokio::fs::remove_file(&tmp).await;
        let data = data?;
        self.cpu(move || make_thumb(&data, o, MAX_EDGE)).await?
    }

    async fn media_thumb(&self, id: u64, video: bool) -> Result<Vec<u8>, DeviceError> {
        let _p = self.slots.acquire().await;
        self.dev.media_thumbnail(id, video).await
    }

    /// Run CPU-bound work off the async threads, bounded by the core count.
    async fn cpu<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, ThumbError> {
        let _p = self.cpu.acquire().await.expect("semaphore never closed");
        tokio::task::spawn_blocking(f)
            .await
            .map_err(|e| ThumbError::Io(std::io::Error::other(e)))
    }

    async fn write_atomic(&self, path: &Path, bytes: &[u8]) -> Result<(), ThumbError> {
        let dir = path.parent().expect("cache path has a parent");
        tokio::fs::create_dir_all(dir).await?;
        let tmp = Self::tmp_path(dir);
        let res = async {
            tokio::fs::write(&tmp, bytes).await?;
            tokio::fs::rename(&tmp, path).await
        }
        .await;
        if res.is_err() {
            let _ = tokio::fs::remove_file(&tmp).await;
        }
        Ok(res?)
    }

    /// Local copy of the full file for the viewer:
    /// `<cache>/originals/<serial>/<id>-<size>-<modified_s>.<ext>`. A read-only cache of copies
    /// (LRU, capped at 2 GB across all serials); never part of an export.
    pub async fn get_original(&self, item: &RawMedia) -> Result<PathBuf, ThumbError> {
        let stem = Self::file_stem(item);
        let path = self
            .originals_dir
            .join(format!("{stem}.{}", original_ext(item)));
        if tokio::fs::try_exists(&path).await? {
            touch(&path);
            return Ok(path);
        }
        let _g = self.locks.lock(&format!("o/{stem}")).await;
        if tokio::fs::try_exists(&path).await? {
            touch(&path);
            return Ok(path);
        }
        tokio::fs::create_dir_all(&self.originals_dir).await?;
        let tmp = Self::tmp_path(&self.originals_dir);
        let pulled = {
            let _p = self.slots.acquire().await;
            self.dev.pull(&item.path, &tmp).await
        };
        let res = async {
            pulled?;
            let len = tokio::fs::metadata(&tmp).await?.len();
            if len != item.size {
                return Err(ThumbError::Changed(format!(
                    "{}: expected {} bytes, got {len}",
                    item.path, item.size
                )));
            }
            tokio::fs::rename(&tmp, &path).await?;
            Ok(())
        }
        .await;
        if let Err(e) = res {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e);
        }
        touch(&path); // `pull -a` preserved the phone's mtime; LRU needs access time
        let (root, cap, keep) = (
            self.originals_root.clone(),
            self.originals_cap,
            path.clone(),
        );
        let _ = tokio::task::spawn_blocking(move || evict_originals(&root, cap, &keep)).await;
        Ok(path)
    }
}

#[cfg(test)]
#[path = "thumbs_tests.rs"]
mod tests;
