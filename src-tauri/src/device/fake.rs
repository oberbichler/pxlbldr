//! In-memory `Device` for tests. Interior mutability so tests can change state
//! (e.g. `modify`) while the device is borrowed by an export run.
use super::{Device, DeviceError, RawMedia, RemoteFileInfo};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// `pull_with` writes (and reports progress) in pieces of this size.
pub const PULL_CHUNK: usize = 1000;

#[derive(Default)]
struct State {
    items: Vec<RawMedia>,
    files: HashMap<String, (Vec<u8>, i64)>,
    trashed: HashSet<u64>,
    corrupt: HashSet<String>,
    fail: HashSet<String>,
    fail_trash: HashSet<u64>,
    silent_trash: HashSet<u64>,
    media_thumbs: HashMap<(u64, bool), Vec<u8>>,
    pull_delay: HashMap<String, Duration>,
    fail_stat: HashSet<String>,
    fail_stat_many: bool,
    pulls_running: usize,
    stats: Stats,
}

/// Call counters, for tests that check how the device was used.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub pulls: usize,
    /// Most `pull_with` calls running at the same time.
    pub max_parallel_pulls: usize,
    pub stat_hash: usize,
    pub stat_hash_many: usize,
}

/// Counts a running pull until dropped (also when the pull future is dropped on cancel).
struct Running<'a>(&'a FakeDevice);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.st().pulls_running -= 1;
    }
}

#[derive(Default)]
pub struct FakeDevice {
    state: Mutex<State>,
}

impl FakeDevice {
    pub fn new() -> Self {
        Self::default()
    }

    fn st(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    pub fn add(&self, mut item: RawMedia, bytes: Vec<u8>, mtime_s: i64) {
        item.size = bytes.len() as u64;
        item.modified_s = mtime_s;
        let mut st = self.st();
        st.files.insert(item.path.clone(), (bytes, mtime_s));
        st.items.push(item);
    }

    /// Next `pull` of `path` writes the content with one byte flipped.
    pub fn corrupt_pull(&self, path: &str) {
        self.st().corrupt.insert(path.to_string());
    }

    /// `pull` of `path` writes a partial file, then fails with `Disconnected`.
    pub fn fail_pull(&self, path: &str) {
        self.st().fail.insert(path.to_string());
    }

    /// `pull_with` of `path` sleeps `per_chunk` before each `PULL_CHUNK` piece (to make
    /// copies overlap and finish out of order).
    pub fn delay_pull(&self, path: &str, per_chunk: Duration) {
        self.st().pull_delay.insert(path.to_string(), per_chunk);
    }

    /// `stat_hash` (alone or within `stat_hash_many`) of `path` fails with a command error.
    pub fn fail_stat(&self, path: &str) {
        self.st().fail_stat.insert(path.to_string());
    }

    /// Every `stat_hash_many` call fails as a whole (like a broken shell call); single
    /// `stat_hash` calls still work.
    pub fn fail_stat_many(&self) {
        self.st().fail_stat_many = true;
    }

    pub fn stats(&self) -> Stats {
        self.st().stats
    }

    fn info(&self, path: &str) -> Result<RemoteFileInfo, DeviceError> {
        if self.st().fail_stat.contains(path) {
            return Err(DeviceError::Command(format!("stat failed: {path}")));
        }
        let (bytes, mtime_s) = self.get(path)?;
        Ok(RemoteFileInfo {
            size: bytes.len() as u64,
            mtime_s,
            sha256: hex::encode(Sha256::digest(&bytes)),
        })
    }

    /// Replace the content of `path` on the "phone" (mtime unchanged).
    pub fn modify(&self, path: &str, bytes: Vec<u8>) {
        let mut st = self.st();
        let size = bytes.len() as u64;
        if let Some(f) = st.files.get_mut(path) {
            f.0 = bytes;
        }
        if let Some(m) = st.items.iter_mut().find(|m| m.path == path) {
            m.size = size;
        }
    }

    /// Configure the MediaStore thumbnail returned for `(id, video)`; unset ids give `Err`.
    pub fn set_media_thumb(&self, id: u64, video: bool, bytes: Vec<u8>) {
        self.st().media_thumbs.insert((id, video), bytes);
    }

    /// `trash(id)` fails with a command error (item stays untrashed).
    pub fn fail_trash(&self, id: u64) {
        self.st().fail_trash.insert(id);
    }

    /// `trash(id)` reports success but does nothing (so `is_trashed` stays false).
    pub fn silent_trash(&self, id: u64) {
        self.st().silent_trash.insert(id);
    }

    /// Ids currently in the trash, sorted.
    pub fn trashed_ids(&self) -> Vec<u64> {
        let mut v: Vec<u64> = self.st().trashed.iter().copied().collect();
        v.sort_unstable();
        v
    }

    fn get(&self, path: &str) -> Result<(Vec<u8>, i64), DeviceError> {
        self.st()
            .files
            .get(path)
            .cloned()
            .ok_or_else(|| DeviceError::Command(format!("no such file: {path}")))
    }
}

impl Device for FakeDevice {
    async fn list_media(&self) -> Result<Vec<RawMedia>, DeviceError> {
        let st = self.st();
        Ok(st
            .items
            .iter()
            .filter(|m| !st.trashed.contains(&m.id))
            .cloned()
            .collect())
    }

    async fn read_head(&self, path: &str, max: usize) -> Result<Vec<u8>, DeviceError> {
        let (mut bytes, _) = self.get(path)?;
        bytes.truncate(max);
        Ok(bytes)
    }

    async fn pull(&self, path: &str, local: &Path) -> Result<(), DeviceError> {
        self.pull_with(path, local, &|_| {}, &AtomicBool::new(false))
            .await
    }

    /// Writes in `PULL_CHUNK`-byte pieces, reporting progress after each and stopping with
    /// `Cancelled` (partial file left behind) once `cancel` is set.
    async fn pull_with(
        &self,
        path: &str,
        local: &Path,
        on_bytes: &(dyn Fn(u64) + Sync),
        cancel: &AtomicBool,
    ) -> Result<(), DeviceError> {
        if cancel.load(Ordering::SeqCst) {
            return Err(DeviceError::Cancelled);
        }
        let _running = {
            let mut st = self.st();
            st.stats.pulls += 1;
            st.pulls_running += 1;
            st.stats.max_parallel_pulls = st.stats.max_parallel_pulls.max(st.pulls_running);
            Running(self)
        };
        let (mut bytes, mtime) = self.get(path)?;
        let (corrupt, fail, delay) = {
            let st = self.st();
            (
                st.corrupt.contains(path),
                st.fail.contains(path),
                st.pull_delay.get(path).copied(),
            )
        };
        if fail {
            std::fs::write(local, &bytes[..bytes.len() / 2])?;
            return Err(DeviceError::Disconnected);
        }
        if corrupt && !bytes.is_empty() {
            let i = bytes.len() / 2;
            bytes[i] ^= 0xFF;
        }
        let mut f = std::fs::File::create(local)?;
        let mut written = 0u64;
        for chunk in bytes.chunks(PULL_CHUNK) {
            if let Some(d) = delay {
                tokio::time::sleep(d).await;
            }
            if cancel.load(Ordering::SeqCst) {
                return Err(DeviceError::Cancelled);
            }
            f.write_all(chunk)?;
            written += chunk.len() as u64;
            on_bytes(written);
        }
        drop(f);
        // Deliberately wrong mtime (real `pull -a` preserves it): tests must prove that
        // run_export itself sets the remote mtime instead of relying on the transport.
        crate::fsutil::set_mtime_secs(local, mtime - 1000)?;
        Ok(())
    }

    async fn stat_hash(&self, path: &str) -> Result<RemoteFileInfo, DeviceError> {
        self.st().stats.stat_hash += 1;
        self.info(path)
    }

    async fn stat_hash_many(&self, paths: &[&str]) -> Vec<Result<RemoteFileInfo, DeviceError>> {
        let fail_all = {
            let mut st = self.st();
            st.stats.stat_hash_many += 1;
            st.fail_stat_many
        };
        paths
            .iter()
            .map(|p| {
                if fail_all {
                    Err(DeviceError::Command("shell failed".into()))
                } else {
                    self.info(p)
                }
            })
            .collect()
    }

    async fn media_thumbnail(&self, id: u64, video: bool) -> Result<Vec<u8>, DeviceError> {
        self.st()
            .media_thumbs
            .get(&(id, video))
            .cloned()
            .ok_or_else(|| DeviceError::Command(format!("no media thumbnail: {id}")))
    }

    async fn trash(&self, id: u64) -> Result<(), DeviceError> {
        let mut st = self.st();
        if !st.items.iter().any(|m| m.id == id) {
            return Err(DeviceError::Command(format!("no such id: {id}")));
        }
        if st.fail_trash.contains(&id) {
            return Err(DeviceError::Command(format!("trash refused: {id}")));
        }
        if st.silent_trash.contains(&id) {
            return Ok(());
        }
        st.trashed.insert(id);
        Ok(())
    }

    async fn is_trashed(&self, id: u64) -> Result<bool, DeviceError> {
        Ok(self.st().trashed.contains(&id))
    }
}

/// Test helper: a `RawMedia` for `path` (`dir/name`).
pub fn media(id: u64, path: &str) -> RawMedia {
    let (dir, name) = path.rsplit_once('/').unwrap();
    RawMedia {
        id,
        path: path.to_string(),
        rel_dir: format!("{dir}/"),
        name: name.to_string(),
        size: 0,
        taken_ms: None,
        modified_s: 0,
        width: 1,
        height: 1,
        mime: "image/jpeg".into(),
        orientation: 0,
        duration_ms: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stat_modify_trash() {
        let d = FakeDevice::new();
        d.add(
            media(7, "DCIM/Camera/a.jpg"),
            b"hello".to_vec(),
            1_700_000_000,
        );
        let i = d.stat_hash("DCIM/Camera/a.jpg").await.unwrap();
        assert_eq!(i.size, 5);
        assert_eq!(i.mtime_s, 1_700_000_000);
        assert_eq!(
            i.sha256,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        d.modify("DCIM/Camera/a.jpg", b"hi".to_vec());
        assert_eq!(d.stat_hash("DCIM/Camera/a.jpg").await.unwrap().size, 2);
        assert_eq!(d.read_head("DCIM/Camera/a.jpg", 1).await.unwrap(), b"h");
        assert!(!d.is_trashed(7).await.unwrap());
        d.trash(7).await.unwrap();
        assert!(d.is_trashed(7).await.unwrap());
        assert!(d.list_media().await.unwrap().is_empty());
        assert!(d.trash(8).await.is_err());
        assert!(d.stat_hash("nope").await.is_err());
    }
}
