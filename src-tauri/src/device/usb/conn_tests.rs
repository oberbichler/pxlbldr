//! Handshake, multiplexing and flow control against an in-memory fake adbd, and the shared
//! service layer (`ServiceDevice`) running on top of USB-style streams.
use super::*;
use crate::device::common::{list_media_cmd, read_head_cmd, stat_hash_cmd};
use crate::device::service::ServiceDevice;
use crate::device::usb::auth::tests::test_key;
use crate::device::usb::proto::{A_CLSE, A_OKAY, A_OPEN, A_WRTE};
use crate::device::{Device, DeviceError};
use rsa::traits::PublicKeyParts;
use rsa::{BigUint, RsaPublicKey};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};

const ROW: &str = "Row: 0 _id=1000000021, _data=/storage/emulated/0/DCIM/Camera/a.jpg, relative_path=DCIM/Camera/, _display_name=a.jpg, _size=4, datetaken=1, date_modified=2, width=1, height=1, mime_type=image/jpeg, orientation=NULL, duration=NULL\n";

// ---- in-memory message pipes -----------------------------------------------------------------

struct ChanReader(mpsc::UnboundedReceiver<Message>);
struct ChanWriter(mpsc::UnboundedSender<Message>);

impl MsgReader for ChanReader {
    async fn read(&mut self) -> std::io::Result<Message> {
        self.0
            .recv()
            .await
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "unplugged"))
    }
}

impl MsgWriter for ChanWriter {
    async fn write(&mut self, m: Message) -> std::io::Result<()> {
        self.0
            .send(m)
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "unplugged"))
    }
}

// ---- fake adbd ---------------------------------------------------------------------------------

#[derive(Default)]
struct FakeAdbd {
    /// Public keys the phone already trusts.
    trusted: Vec<RsaPublicKey>,
    /// Tap „Zulassen“ when the public key arrives.
    allow_on_prompt: bool,
    /// Device max_data announced in CNXN.
    max_data: u32,
    shell: HashMap<String, (Vec<u8>, Vec<u8>, u8)>,
    files: HashMap<String, (Vec<u8>, i64)>,
    /// RECV of this path sends some data and then "unplugs" the phone.
    unplug_path: Option<String>,
    // observations
    signatures_ok: AtomicUsize,
    pubkey: Mutex<Option<Vec<u8>>>,
    violations: Mutex<Vec<String>>,
    max_parallel: AtomicUsize,
    open_now: AtomicUsize,
    closed_by_host: Mutex<HashSet<u32>>,
    seen: Mutex<Vec<String>>,
}

impl FakeAdbd {
    fn phone() -> Self {
        Self {
            trusted: vec![test_key().to_public_key()],
            max_data: 4096,
            ..Self::default()
        }
    }

    fn violation(&self, v: String) {
        self.violations.lock().unwrap().push(v);
    }
}

fn shell_packet(id: u8, data: &[u8]) -> Vec<u8> {
    let mut v = vec![id];
    v.extend_from_slice(&(data.len() as u32).to_le_bytes());
    v.extend_from_slice(data);
    v
}

fn sync_packet(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut v = id.to_vec();
    v.extend_from_slice(&(data.len() as u32).to_le_bytes());
    v.extend_from_slice(data);
    v
}

fn sta2(error: u32, mode: u32, size: u64, mtime: i64) -> Vec<u8> {
    let mut v = b"STA2".to_vec();
    v.extend(error.to_le_bytes());
    v.extend(1u64.to_le_bytes());
    v.extend(2u64.to_le_bytes());
    v.extend(mode.to_le_bytes());
    v.extend(1u32.to_le_bytes());
    v.extend(0u32.to_le_bytes());
    v.extend(0u32.to_le_bytes());
    v.extend(size.to_le_bytes());
    v.extend(mtime.to_le_bytes());
    v.extend(mtime.to_le_bytes());
    v.extend(mtime.to_le_bytes());
    v
}

/// Device side of one service, on a plain byte stream.
async fn serve(
    fake: Arc<FakeAdbd>,
    svc: String,
    mut io: DuplexStream,
    unplug: Arc<tokio::sync::Notify>,
) {
    if let Some(cmd) = svc.strip_prefix("shell,v2,raw:") {
        fake.seen.lock().unwrap().push(cmd.to_string());
        if cmd.starts_with("sleep ") {
            return std::future::pending().await;
        }
        let mut close = [0u8; 5];
        if io.read_exact(&mut close).await.is_err() {
            return;
        }
        assert_eq!(close, [4, 0, 0, 0, 0]);
        let (out, err, exit) = fake.shell.get(cmd).cloned().unwrap_or((
            vec![],
            format!("sh: {cmd}: not found\n").into_bytes(),
            127,
        ));
        let mut b = Vec::new();
        for c in out.chunks(3000) {
            b.extend(shell_packet(1, c));
        }
        if !err.is_empty() {
            b.extend(shell_packet(2, &err));
        }
        b.extend(shell_packet(3, &[exit]));
        let _ = io.write_all(&b).await;
    } else if svc == "sync:" {
        loop {
            let mut hdr = [0u8; 8];
            if io.read_exact(&mut hdr).await.is_err() {
                return;
            }
            let len = u32::from_le_bytes(hdr[4..8].try_into().unwrap()) as usize;
            let mut p = vec![0u8; len];
            io.read_exact(&mut p).await.unwrap();
            let path = String::from_utf8(p).unwrap();
            match &hdr[..4] {
                b"STA2" => {
                    let r = match fake.files.get(&path) {
                        Some((b, m)) => sta2(0, 0o100660, b.len() as u64, *m),
                        None => sta2(2, 0, 0, 0),
                    };
                    io.write_all(&r).await.unwrap();
                }
                b"RECV" => {
                    let (bytes, _) = fake.files.get(&path).cloned().unwrap();
                    let unplug_here = fake.unplug_path.as_deref() == Some(path.as_str());
                    for (i, c) in bytes.chunks(64 * 1024).enumerate() {
                        if unplug_here && i == 2 {
                            unplug.notify_one();
                            return;
                        }
                        if io.write_all(&sync_packet(b"DATA", c)).await.is_err() {
                            return;
                        }
                    }
                    let _ = io.write_all(&sync_packet(b"DONE", b"")).await;
                }
                b"QUIT" => return,
                _ => panic!("unexpected sync request"),
            }
        }
    } else if svc == "echo:" {
        let mut buf = vec![0u8; 10_000];
        loop {
            match io.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    if io.write_all(&buf[..n]).await.is_err() {
                        return;
                    }
                }
            }
        }
    }
}

/// Device-side stream pump: sends WRTE only after the host's OKAY, OKAYs host data after a
/// small delay (so a host that does not wait would be caught).
async fn device_pump(
    fake: Arc<FakeAdbd>,
    host_id: u32,
    dev_id: u32,
    side: DuplexStream,
    mut inbox: mpsc::UnboundedReceiver<Incoming>,
    out: mpsc::UnboundedSender<Message>,
    unacked: Arc<Mutex<HashSet<u32>>>,
) {
    let (mut rd, mut wr) = tokio::io::split(side);
    let mut buf = vec![0u8; fake.max_data as usize];
    let mut awaiting = false;
    loop {
        tokio::select! {
            m = inbox.recv() => match m {
                None | Some(Incoming::Close) => return,
                Some(Incoming::Okay) => awaiting = false,
                Some(Incoming::Data(d)) => {
                    if wr.write_all(&d).await.is_err() { return; }
                    tokio::time::sleep(Duration::from_millis(1)).await;
                    unacked.lock().unwrap().remove(&dev_id);
                    let _ = out.send(Message::new(A_OKAY, dev_id, host_id, vec![]));
                }
            },
            n = rd.read(&mut buf), if !awaiting => match n {
                Ok(0) | Err(_) => {
                    let _ = out.send(Message::new(A_CLSE, dev_id, host_id, vec![]));
                    return;
                }
                Ok(n) => {
                    let _ = out.send(Message::new(A_WRTE, dev_id, host_id, buf[..n].to_vec()));
                    awaiting = true;
                }
            },
        }
    }
}

/// Runs the fake phone on the device ends of the pipes.
async fn run_adbd(
    fake: Arc<FakeAdbd>,
    mut rx: mpsc::UnboundedReceiver<Message>,
    tx: mpsc::UnboundedSender<Message>,
) {
    let banner = b"device::ro.product.name=fake;ro.product.model=Fake Phone;ro.product.device=fake;features=shell_v2,cmd,stat_v2".to_vec();
    let token = [7u8; 20];
    // Handshake.
    loop {
        let Some(m) = rx.recv().await else { return };
        match (m.command, m.arg0) {
            (A_CNXN, _) => {
                assert!(String::from_utf8_lossy(&m.data).starts_with("host::features="));
                let _ = tx.send(Message::new(A_AUTH, AUTH_TOKEN, 0, token.to_vec()));
            }
            (A_AUTH, AUTH_SIGNATURE) => {
                let ok = fake
                    .trusted
                    .iter()
                    .any(|k| super::super::auth::verify_token(k, &token, &m.data));
                if ok {
                    fake.signatures_ok.fetch_add(1, Ordering::SeqCst);
                    let _ = tx.send(Message::new(
                        A_CNXN,
                        A_VERSION,
                        fake.max_data,
                        banner.clone(),
                    ));
                    break;
                }
                let _ = tx.send(Message::new(A_AUTH, AUTH_TOKEN, 0, token.to_vec()));
            }
            (A_AUTH, AUTH_RSAPUBLICKEY) => {
                *fake.pubkey.lock().unwrap() = Some(m.data.clone());
                if fake.allow_on_prompt {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    let _ = tx.send(Message::new(
                        A_CNXN,
                        A_VERSION,
                        fake.max_data,
                        banner.clone(),
                    ));
                    break;
                }
            }
            _ => fake.violation(format!("unexpected handshake message {m:?}")),
        }
    }
    // Streams.
    let unplug = Arc::new(tokio::sync::Notify::new());
    let unacked: Arc<Mutex<HashSet<u32>>> = Arc::default();
    let mut streams: HashMap<u32, mpsc::UnboundedSender<Incoming>> = HashMap::new();
    let mut next = 100u32;
    loop {
        let m = tokio::select! {
            m = rx.recv() => match m { Some(m) => m, None => return },
            () = unplug.notified() => return, // drops both pipe ends
        };
        if m.data.len() > fake.max_data as usize {
            fake.violation(format!("host payload {} > max_data", m.data.len()));
        }
        match m.command {
            A_OPEN => {
                let svc = String::from_utf8(m.data[..m.data.len() - 1].to_vec()).unwrap();
                assert_eq!(*m.data.last().unwrap(), 0, "service is NUL-terminated");
                if !(svc.starts_with("shell,v2,raw:") || svc == "sync:" || svc == "echo:") {
                    let _ = tx.send(Message::new(A_CLSE, 0, m.arg0, vec![]));
                    continue;
                }
                next += 1;
                let id = next;
                let n = fake.open_now.fetch_add(1, Ordering::SeqCst) + 1;
                fake.max_parallel.fetch_max(n, Ordering::SeqCst);
                let (itx, irx) = mpsc::unbounded_channel();
                streams.insert(id, itx);
                let (svc_io, side) = tokio::io::duplex(64 * 1024);
                let _ = tx.send(Message::new(A_OKAY, id, m.arg0, vec![]));
                tokio::spawn(device_pump(
                    fake.clone(),
                    m.arg0,
                    id,
                    side,
                    irx,
                    tx.clone(),
                    unacked.clone(),
                ));
                let (f, u) = (fake.clone(), unplug.clone());
                tokio::spawn(async move {
                    serve(f.clone(), svc, svc_io, u).await;
                    // Give the pump time to flush before counting the stream as done.
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    f.open_now.fetch_sub(1, Ordering::SeqCst);
                });
            }
            A_WRTE => {
                let id = m.arg1;
                if !unacked.lock().unwrap().insert(id) {
                    fake.violation(format!("second WRTE on stream {id} before OKAY"));
                }
                if let Some(s) = streams.get(&id) {
                    let _ = s.send(Incoming::Data(m.data));
                }
            }
            A_OKAY => {
                if let Some(s) = streams.get(&m.arg1) {
                    let _ = s.send(Incoming::Okay);
                }
            }
            A_CLSE => {
                fake.closed_by_host.lock().unwrap().insert(m.arg1);
                if let Some(s) = streams.remove(&m.arg1) {
                    let _ = s.send(Incoming::Close);
                }
            }
            _ => fake.violation(format!("unexpected message {m:?}")),
        }
    }
}

/// Host-side pipe ends connected to a running fake phone.
fn plug(fake: Arc<FakeAdbd>) -> (ChanReader, ChanWriter) {
    let (to_dev, dev_rx) = mpsc::unbounded_channel();
    let (dev_tx, from_dev) = mpsc::unbounded_channel();
    tokio::spawn(run_adbd(fake, dev_rx, dev_tx));
    (ChanReader(from_dev), ChanWriter(to_dev))
}

async fn connected(fake: FakeAdbd) -> (Arc<Connection>, Arc<FakeAdbd>) {
    let fake = Arc::new(fake);
    let (mut r, mut w) = plug(fake.clone());
    let c = handshake(
        &mut r,
        &mut w,
        &[test_key()],
        Duration::from_secs(5),
        || panic!("must not prompt"),
    )
    .await
    .unwrap();
    (Connection::start(r, w, &c), fake)
}

// ---- handshake -------------------------------------------------------------------------------

#[tokio::test]
async fn known_key_connects_without_prompt() {
    let fake = Arc::new(FakeAdbd::phone());
    let (mut r, mut w) = plug(fake.clone());
    // A first, untrusted key is rejected; the second (trusted) one is accepted.
    // A different (untrusted) key; its size is irrelevant for signing.
    let other = RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 1024).unwrap();
    let c = handshake(
        &mut r,
        &mut w,
        &[other, test_key()],
        Duration::from_secs(5),
        || panic!("must not prompt"),
    )
    .await
    .unwrap();
    assert!(!c.prompted);
    assert_eq!(c.max_data, 4096);
    assert_eq!(c.banner.model.as_deref(), Some("Fake Phone"));
    assert!(c.banner.features.contains(&"shell_v2".to_string()));
    assert_eq!(fake.signatures_ok.load(Ordering::SeqCst), 1);
    assert!(fake.pubkey.lock().unwrap().is_none());
}

#[tokio::test]
async fn unknown_key_sends_android_pubkey_and_waits_for_user() {
    let fake = Arc::new(FakeAdbd {
        trusted: vec![],
        allow_on_prompt: true,
        ..FakeAdbd::phone()
    });
    let (mut r, mut w) = plug(fake.clone());
    let prompted = Arc::new(AtomicBool::new(false));
    let p = prompted.clone();
    let c = handshake(
        &mut r,
        &mut w,
        &[test_key()],
        Duration::from_secs(5),
        move || p.store(true, Ordering::SeqCst),
    )
    .await
    .unwrap();
    assert!(c.prompted && prompted.load(Ordering::SeqCst));
    // The payload is `<base64 of the mincrypt struct> pxlbldr@<host>\0` for OUR key.
    let payload = fake.pubkey.lock().unwrap().clone().unwrap();
    assert_eq!(*payload.last().unwrap(), 0);
    let s = std::str::from_utf8(&payload[..payload.len() - 1]).unwrap();
    let (b64, comment) = s.split_once(' ').unwrap();
    assert!(comment.starts_with("pxlbldr@"));
    use base64::Engine;
    let raw = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .unwrap();
    assert_eq!(&BigUint::from_bytes_le(&raw[8..264]), test_key().n());
}

#[tokio::test]
async fn user_not_allowing_is_unauthorized() {
    let fake = Arc::new(FakeAdbd {
        trusted: vec![],
        allow_on_prompt: false,
        ..FakeAdbd::phone()
    });
    let (mut r, mut w) = plug(fake.clone());
    let e = handshake(
        &mut r,
        &mut w,
        &[test_key()],
        Duration::from_millis(200),
        || {},
    )
    .await
    .unwrap_err();
    assert!(matches!(e, HandshakeError::Unauthorized), "{e:?}");
}

#[tokio::test]
async fn unplug_during_handshake_is_io_error() {
    let (dev_tx, from_dev) = mpsc::unbounded_channel::<Message>();
    let (to_dev, dev_rx) = mpsc::unbounded_channel();
    drop(dev_tx);
    drop(dev_rx);
    let (mut r, mut w) = (ChanReader(from_dev), ChanWriter(to_dev));
    let e = handshake(&mut r, &mut w, &[test_key()], Duration::from_secs(1), || {})
        .await
        .unwrap_err();
    assert!(matches!(e, HandshakeError::Io(_)), "{e:?}");
}

// ---- streams ---------------------------------------------------------------------------------

fn phone_with_data() -> FakeAdbd {
    let mut f = FakeAdbd::phone();
    let big: Vec<u8> = (0..300_000u32).map(|i| (i * 7 % 251) as u8).collect();
    let jpeg: Vec<u8> = [0xFF, 0xD8, 0xFF, 0xE1]
        .into_iter()
        .chain((0..20_000u32).map(|i| (i % 256) as u8))
        .collect();
    f.files
        .insert("/sdcard/DCIM/big file.mp4".into(), (big, 1_737_000_000));
    f.files
        .insert("/sdcard/unplug.bin".into(), (vec![1u8; 400_000], 5));
    f.unplug_path = Some("/sdcard/unplug.bin".into());
    f.shell
        .insert(list_media_cmd(), (ROW.as_bytes().to_vec(), vec![], 0));
    let h = "ab".repeat(32);
    f.shell.insert(
        stat_hash_cmd("/sdcard/a b.jpg"),
        (
            format!("4:1737000000\n{h}  /sdcard/a b.jpg\n").into_bytes(),
            vec![],
            0,
        ),
    );
    f.shell.insert(
        read_head_cmd("/sdcard/x.jpg", 30000),
        (jpeg.clone(), vec![], 0),
    );
    for id in 1..=6u64 {
        let cmd = crate::device::common::media_thumbnail_cmd(id, false);
        let mut t = jpeg.clone();
        t.push(id as u8);
        f.shell.insert(cmd, (t, vec![], 0));
    }
    f
}

#[tokio::test]
async fn services_run_over_usb_streams() {
    let (conn, fake) = connected(phone_with_data()).await;
    let dev = ServiceDevice::from_transport(conn.clone());

    let media = dev.list_media().await.unwrap();
    assert_eq!(media.len(), 1);
    assert_eq!(media[0].id, 1000000021);
    let i = dev.stat_hash("/sdcard/a b.jpg").await.unwrap();
    assert_eq!((i.size, i.mtime_s), (4, 1737000000));
    let head = dev.read_head("/sdcard/x.jpg", 30000).await.unwrap();
    assert_eq!(
        head.len(),
        20_004,
        "binary output reassembled across 4 KiB WRTEs"
    );
    assert!(head.starts_with(&[0xFF, 0xD8, 0xFF]));
    // Unknown command: exit 127 ⇒ Command error with stderr (same classification as adb).
    assert!(matches!(
        dev.read_head("/nope", 1).await,
        Err(DeviceError::Command(m)) if m.contains("not found")
    ));

    let dir = tempfile::tempdir().unwrap();
    let local = dir.path().join("big");
    let calls = AtomicU64::new(0);
    dev.pull_with(
        "/sdcard/DCIM/big file.mp4",
        &local,
        &|_| {
            calls.fetch_add(1, Ordering::SeqCst);
        },
        &AtomicBool::new(false),
    )
    .await
    .unwrap();
    let want = &fake.files["/sdcard/DCIM/big file.mp4"].0;
    assert_eq!(&std::fs::read(&local).unwrap(), want);
    let mt = filetime::FileTime::from_last_modification_time(&std::fs::metadata(&local).unwrap());
    assert_eq!(mt.unix_seconds(), 1_737_000_000);
    assert!(calls.load(Ordering::SeqCst) >= 4);
    assert!(matches!(
        dev.pull("/sdcard/missing.jpg", &dir.path().join("m")).await,
        Err(DeviceError::Command(m)) if m.contains("No such file or directory")
    ));
    assert!(
        fake.violations.lock().unwrap().is_empty(),
        "{:?}",
        fake.violations.lock().unwrap()
    );
    assert!(conn.is_alive());
}

#[tokio::test]
async fn parallel_streams_are_multiplexed() {
    let (conn, fake) = connected(phone_with_data()).await;
    let dev = Arc::new(ServiceDevice::from_transport(conn.clone()));
    let dir = tempfile::tempdir().unwrap();
    let mut tasks = Vec::new();
    for id in 1..=6u64 {
        let d = dev.clone();
        tasks.push(tokio::spawn(async move {
            (id, d.media_thumbnail(id, false).await)
        }));
    }
    let d = dev.clone();
    let local = dir.path().join("p");
    let l2 = local.clone();
    let pull = tokio::spawn(async move { d.pull("/sdcard/DCIM/big file.mp4", &l2).await });
    for t in tasks {
        let (id, r) = t.await.unwrap();
        let b = r.unwrap();
        assert_eq!(
            *b.last().unwrap(),
            id as u8,
            "stream {id} got its own bytes"
        );
        assert_eq!(b.len(), 20_005);
    }
    pull.await.unwrap().unwrap();
    assert_eq!(
        std::fs::read(&local).unwrap(),
        fake.files["/sdcard/DCIM/big file.mp4"].0
    );
    assert!(
        fake.max_parallel.load(Ordering::SeqCst) >= 3,
        "streams overlapped"
    );
    assert!(
        fake.violations.lock().unwrap().is_empty(),
        "{:?}",
        fake.violations.lock().unwrap()
    );
}

#[tokio::test]
async fn host_writes_are_chunked_and_flow_controlled() {
    let (conn, fake) = connected(phone_with_data()).await;
    let mut s = conn.open("echo:").await.unwrap();
    let data: Vec<u8> = (0..100_000u32).map(|i| (i % 253) as u8).collect();
    let (mut rd, mut wr) = tokio::io::split(&mut s);
    let d2 = data.clone();
    let (w, r) = tokio::join!(async move { wr.write_all(&d2).await }, async move {
        let mut back = vec![0u8; 100_000];
        rd.read_exact(&mut back).await.map(|_| back)
    });
    w.unwrap();
    assert_eq!(r.unwrap(), data);
    let v = fake.violations.lock().unwrap().clone();
    assert!(v.is_empty(), "{v:?}");
}

#[tokio::test]
async fn refused_service_is_command_error_and_connection_survives() {
    let (conn, _fake) = connected(phone_with_data()).await;
    assert!(matches!(
        conn.open("bogus:").await,
        Err(DeviceError::Command(m)) if m.contains("bogus:")
    ));
    let dev = ServiceDevice::from_transport(conn.clone());
    assert_eq!(dev.list_media().await.unwrap().len(), 1);
}

#[tokio::test]
async fn cancel_mid_pull_closes_only_that_stream() {
    let (conn, fake) = connected(phone_with_data()).await;
    let dev = ServiceDevice::from_transport(conn.clone());
    let dir = tempfile::tempdir().unwrap();
    let cancel = AtomicBool::new(false);
    let r = dev
        .pull_with(
            "/sdcard/DCIM/big file.mp4",
            &dir.path().join("c"),
            &|b| {
                if b >= 64 * 1024 {
                    cancel.store(true, Ordering::SeqCst);
                }
            },
            &cancel,
        )
        .await;
    assert!(matches!(r, Err(DeviceError::Cancelled)), "{r:?}");
    // The host closes the stream; the connection keeps working.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!fake.closed_by_host.lock().unwrap().is_empty());
    assert!(conn.is_alive());
    assert_eq!(dev.list_media().await.unwrap().len(), 1);
}

#[tokio::test]
async fn unplug_mid_stream_is_disconnected() {
    let (conn, _fake) = connected(phone_with_data()).await;
    let dev = ServiceDevice::from_transport(conn.clone());
    let dir = tempfile::tempdir().unwrap();
    let got = AtomicU64::new(0);
    let r = dev
        .pull_with(
            "/sdcard/unplug.bin",
            &dir.path().join("u"),
            &|b| got.store(b, Ordering::SeqCst),
            &AtomicBool::new(false),
        )
        .await;
    assert!(matches!(r, Err(DeviceError::Disconnected)), "{r:?}");
    assert!(
        got.load(Ordering::SeqCst) > 0,
        "some data arrived before the unplug"
    );
    tokio::time::timeout(Duration::from_secs(2), conn.closed())
        .await
        .expect("connection notices the unplug");
    assert!(!conn.is_alive());
    assert!(matches!(
        dev.list_media().await,
        Err(DeviceError::Disconnected)
    ));
    assert!(matches!(
        conn.open("sync:").await,
        Err(DeviceError::Disconnected)
    ));
}

#[tokio::test]
async fn unplug_while_shell_waits_is_disconnected() {
    let (conn, _fake) = connected(phone_with_data()).await;
    let dev = Arc::new(ServiceDevice::from_transport(conn.clone()));
    let d = dev.clone();
    let t = tokio::spawn(async move { d.content("sleep 1000").await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!t.is_finished());
    conn.close(); // like an unplug: the connection dies under the waiting stream
    let r = tokio::time::timeout(Duration::from_secs(2), t)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(r, Err(DeviceError::Disconnected)), "{r:?}");
}
