//! Framing tests (in-memory duplex) and end-to-end tests of `AdbServerDevice` against a fake
//! adb server on a local TCP port.
use super::*;
use crate::device::Device;
use crate::device::common::*;
use crate::device::service::*;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
use tokio::net::TcpListener;

// ---- framing -------------------------------------------------------------------------------

#[test]
fn request_encoding() {
    assert_eq!(encode_request("host:version").unwrap(), b"000chost:version");
    assert_eq!(encode_request("").unwrap(), b"0000");
    let long = "x".repeat(0x1ab);
    assert!(encode_request(&long).unwrap().starts_with(b"01ab"));
    assert!(matches!(
        encode_request(&"x".repeat(0x10000)),
        Err(DeviceError::Command(_))
    ));
}

#[tokio::test]
async fn status_okay_fail_and_garbage() {
    let mut r: &[u8] = b"OKAY";
    assert!(read_status(&mut r).await.is_ok());

    let mut r: &[u8] = b"FAIL001adevice 'NOPE' not found";
    assert!(matches!(
        read_status(&mut r).await,
        Err(DeviceError::Disconnected)
    ));
    for msg in ["device offline", "no devices/emulators found"] {
        let framed = format!("FAIL{:04x}{msg}", msg.len());
        let mut r = framed.as_bytes();
        assert!(
            matches!(read_status(&mut r).await, Err(DeviceError::Disconnected)),
            "{msg}"
        );
    }
    let msg = "device unauthorized.\nThis adb server's $ADB_VENDOR_KEYS is not set";
    let framed = format!("FAIL{:04x}{msg}", msg.len());
    let mut r = framed.as_bytes();
    assert!(
        matches!(read_status(&mut r).await, Err(DeviceError::Command(m)) if m.starts_with("device unauthorized"))
    );

    let mut r: &[u8] = b"WHAT";
    assert!(matches!(
        read_status(&mut r).await,
        Err(DeviceError::Parse(_))
    ));
    // Connection closed before a status ⇒ disconnected.
    let mut r: &[u8] = b"OK";
    assert!(matches!(
        read_status(&mut r).await,
        Err(DeviceError::Disconnected)
    ));
    let mut r: &[u8] = b"FAIL00zz";
    assert!(matches!(
        read_status(&mut r).await,
        Err(DeviceError::Parse(_))
    ));
}

#[tokio::test]
async fn hex_block() {
    let mut r: &[u8] = b"0004abcdrest";
    assert_eq!(read_hex_block(&mut r).await.unwrap(), "abcd");
    assert_eq!(r, b"rest");
}

fn shell_packet(id: u8, data: &[u8]) -> Vec<u8> {
    let mut v = vec![id];
    v.extend_from_slice(&(data.len() as u32).to_le_bytes());
    v.extend_from_slice(data);
    v
}

/// Writes `bytes` to the client in `chunk`-sized pieces (forces split packets across reads).
async fn feed(bytes: Vec<u8>, chunk: usize) -> tokio::io::DuplexStream {
    let (client, mut server) = duplex(chunk.max(1));
    tokio::spawn(async move {
        for c in bytes.chunks(chunk.max(1)) {
            if server.write_all(c).await.is_err() {
                return;
            }
        }
    });
    client
}

#[tokio::test]
async fn shell_v2_demux_split_across_reads() {
    let mut bytes = Vec::new();
    bytes.extend(shell_packet(1, b"hello "));
    bytes.extend(shell_packet(2, b"warn\n"));
    bytes.extend(shell_packet(1, &[0xFF, 0x00, 0xD8, b'\n', b'\r']));
    bytes.extend(shell_packet(5, b"ignored")); // window size: ignored
    bytes.extend(shell_packet(1, b"")); // empty packet
    bytes.extend(shell_packet(3, &[7]));
    bytes.extend(shell_packet(1, b"after exit is not read"));
    for chunk in [1, 3, 5, 7, 4096] {
        let mut c = feed(bytes.clone(), chunk).await;
        let o = read_shell_v2(&mut c).await.unwrap();
        assert_eq!(o.stdout, b"hello \xFF\x00\xD8\n\r", "chunk {chunk}");
        assert_eq!(o.stderr, b"warn\n");
        assert_eq!(o.exit, Some(7));
    }
}

#[tokio::test]
async fn shell_v2_eof_without_exit_and_mid_packet() {
    // EOF at a packet boundary: no exit code.
    let mut c = feed(shell_packet(1, b"partial"), 2).await;
    let o = read_shell_v2(&mut c).await.unwrap();
    assert_eq!((o.stdout.as_slice(), o.exit), (&b"partial"[..], None));
    // EOF inside a header or payload ⇒ disconnected.
    let mut p = shell_packet(1, b"abcdef");
    p.truncate(8);
    let mut c = feed(p, 3).await;
    assert!(matches!(
        read_shell_v2(&mut c).await,
        Err(DeviceError::Disconnected)
    ));
    let mut c = feed(vec![1, 0, 0], 3).await;
    assert!(matches!(
        read_shell_v2(&mut c).await,
        Err(DeviceError::Disconnected)
    ));
}

fn sta2_reply(error: u32, mode: u32, size: u64, mtime: i64) -> Vec<u8> {
    let mut v = b"STA2".to_vec();
    v.extend(error.to_le_bytes());
    v.extend(1u64.to_le_bytes()); // dev
    v.extend(2u64.to_le_bytes()); // ino
    v.extend(mode.to_le_bytes());
    v.extend(1u32.to_le_bytes()); // nlink
    v.extend(0u32.to_le_bytes()); // uid
    v.extend(0u32.to_le_bytes()); // gid
    v.extend(size.to_le_bytes());
    v.extend(5i64.to_le_bytes()); // atime
    v.extend(mtime.to_le_bytes());
    v.extend(6i64.to_le_bytes()); // ctime
    assert_eq!(v.len(), 72);
    v
}

/// A duplex whose server side answers with `reply` after reading `expect_req` bytes.
async fn exchange(expect_req: Vec<u8>, reply: Vec<u8>) -> tokio::io::DuplexStream {
    let (client, mut server) = duplex(7);
    tokio::spawn(async move {
        let mut got = vec![0u8; expect_req.len()];
        server.read_exact(&mut got).await.unwrap();
        assert_eq!(got, expect_req);
        for c in reply.chunks(5) {
            server.write_all(c).await.unwrap();
        }
    });
    client
}

#[tokio::test]
async fn sync_stat_v2_v1_and_errors() {
    let path = "/sdcard/a b.jpg";
    let req2 = sync_packet(b"STA2", path.as_bytes());
    let big = 5_000_000_000u64; // > 4 GiB needs stat_v2
    let mut c = exchange(req2.clone(), sta2_reply(0, 0o100660, big, 1_737_883_604)).await;
    let st = sync_stat(&mut c, path, true).await.unwrap();
    assert_eq!(
        st,
        SyncStat {
            mode: 0o100660,
            size: big,
            mtime: 1_737_883_604
        }
    );

    let mut c = exchange(req2.clone(), sta2_reply(2, 0, 0, 0)).await;
    assert!(
        matches!(sync_stat(&mut c, path, true).await, Err(DeviceError::Command(m)) if m == "failed to stat remote object '/sdcard/a b.jpg': No such file or directory")
    );
    let mut c = exchange(req2.clone(), sta2_reply(13, 0, 0, 0)).await;
    assert!(
        matches!(sync_stat(&mut c, path, true).await, Err(DeviceError::Command(m)) if m.contains("errno 13"))
    );
    let mut c = exchange(req2, sync_packet(b"FAIL", b"nope")).await;
    assert!(
        matches!(sync_stat(&mut c, path, true).await, Err(DeviceError::Command(m)) if m == "nope")
    );

    let req1 = sync_packet(b"STAT", path.as_bytes());
    let mut v1 = b"STAT".to_vec();
    v1.extend(0o100644u32.to_le_bytes());
    v1.extend(1234u32.to_le_bytes());
    v1.extend(99u32.to_le_bytes());
    let mut c = exchange(req1.clone(), v1).await;
    assert_eq!(
        sync_stat(&mut c, path, false).await.unwrap(),
        SyncStat {
            mode: 0o100644,
            size: 1234,
            mtime: 99
        }
    );
    let mut zero = b"STAT".to_vec();
    zero.extend([0u8; 12]);
    let mut c = exchange(req1, zero).await;
    assert!(matches!(
        sync_stat(&mut c, path, false).await,
        Err(DeviceError::Command(_))
    ));
}

fn data_stream(content: &[u8], chunk: usize) -> Vec<u8> {
    let mut v = Vec::new();
    for c in content.chunks(chunk) {
        v.extend(sync_packet(b"DATA", c));
    }
    v.extend(sync_packet(b"DONE", b""));
    v
}

#[tokio::test]
async fn sync_recv_chunks_progress_and_boundaries() {
    let content: Vec<u8> = (0..(SYNC_DATA_MAX * 2 + 17))
        .map(|i| (i % 251) as u8)
        .collect();
    for (chunk, read) in [(SYNC_DATA_MAX, 3), (1000, 4096), (1, 64)] {
        let small: Vec<u8> = if chunk == 1 {
            content[..300].to_vec()
        } else {
            content.clone()
        };
        let mut c = feed(data_stream(&small, chunk), read).await;
        let mut out = Vec::new();
        let seen = std::sync::Mutex::new(Vec::new());
        let n = sync_recv(
            &mut c,
            &mut out,
            &|b| seen.lock().unwrap().push(b),
            &AtomicBool::new(false),
        )
        .await
        .unwrap();
        assert_eq!(n, small.len() as u64);
        assert_eq!(out, small);
        let seen = seen.into_inner().unwrap();
        assert_eq!(seen.len(), small.len().div_ceil(chunk));
        assert_eq!(*seen.last().unwrap(), small.len() as u64);
        assert!(seen.windows(2).all(|w| w[0] < w[1]));
    }
}

#[tokio::test]
async fn sync_recv_fail_oversize_and_eof() {
    let mut bytes = sync_packet(b"DATA", b"abc");
    bytes.extend(sync_packet(b"FAIL", b"open failed: Permission denied"));
    let mut c = feed(bytes, 4).await;
    let mut out = Vec::new();
    let r = sync_recv(&mut c, &mut out, &|_| {}, &AtomicBool::new(false)).await;
    assert!(matches!(r, Err(DeviceError::Command(m)) if m == "open failed: Permission denied"));

    let mut bad = b"DATA".to_vec();
    bad.extend(((SYNC_DATA_MAX + 1) as u32).to_le_bytes());
    let mut c = feed(bad, 8).await;
    let r = sync_recv(&mut c, &mut out, &|_| {}, &AtomicBool::new(false)).await;
    assert!(matches!(r, Err(DeviceError::Parse(_))));

    let mut trunc = sync_packet(b"DATA", &[1u8; 100]);
    trunc.truncate(50);
    let mut c = feed(trunc, 8).await;
    let r = sync_recv(&mut c, &mut out, &|_| {}, &AtomicBool::new(false)).await;
    assert!(matches!(r, Err(DeviceError::Disconnected)));

    let mut c = feed(b"WHAT\0\0\0\0".to_vec(), 8).await;
    let r = sync_recv(&mut c, &mut out, &|_| {}, &AtomicBool::new(false)).await;
    assert!(matches!(r, Err(DeviceError::Parse(_))));
}

#[tokio::test]
async fn sync_recv_cancel_mid_stream() {
    let content = vec![9u8; 10_000];
    let mut c = feed(data_stream(&content, 1000), 512).await;
    let cancel = AtomicBool::new(false);
    let mut out = Vec::new();
    let r = sync_recv(
        &mut c,
        &mut out,
        &|b| {
            if b >= 3000 {
                cancel.store(true, Ordering::SeqCst)
            }
        },
        &cancel,
    )
    .await;
    assert!(matches!(r, Err(DeviceError::Cancelled)));
    assert_eq!(out.len(), 3000);
}

#[test]
fn fail_messages_classified_like_cli_stderr() {
    // Same classification as `classify` on CLI stderr (parity).
    for (msg, disconnected) in [
        ("device 'X' not found", true),
        ("device offline", true),
        ("no devices/emulators found", true),
        ("device not found", true),
        ("closed", false),
        ("unknown host service", false),
    ] {
        let server = fail_error(msg);
        let cli = classify(false, b"", msg.as_bytes()).unwrap_err();
        assert_eq!(
            matches!(server, DeviceError::Disconnected),
            disconnected,
            "{msg}"
        );
        assert_eq!(format!("{server:?}"), format!("{cli:?}"), "{msg}");
    }
}

// ---- fake adb server ------------------------------------------------------------------------

const SERIAL: &str = "FAKE123";

/// What the fake phone answers to one shell command.
#[derive(Clone)]
enum Reply {
    Shell {
        stdout: Vec<u8>,
        stderr: Vec<u8>,
        exit: u8,
    },
    /// Some stdout, then the connection drops (unplugged).
    Drop,
}

#[derive(Default)]
struct Phone {
    shell: HashMap<String, Reply>,
    files: HashMap<String, (Vec<u8>, i64)>,
    features: String,
    /// Shell commands received (to prove the exact command strings).
    seen: std::sync::Mutex<Vec<String>>,
    connections: AtomicUsize,
}

async fn read_req(s: &mut TcpStream) -> Option<String> {
    let mut len = [0u8; 4];
    s.read_exact(&mut len).await.ok()?;
    let n = usize::from_str_radix(std::str::from_utf8(&len).ok()?, 16).ok()?;
    let mut buf = vec![0u8; n];
    s.read_exact(&mut buf).await.ok()?;
    String::from_utf8(buf).ok()
}

async fn okay_str(s: &mut TcpStream, data: &str) {
    let msg = format!("OKAY{:04x}{data}", data.len());
    s.write_all(msg.as_bytes()).await.unwrap();
}

async fn fail(s: &mut TcpStream, msg: &str) {
    let m = format!("FAIL{:04x}{msg}", msg.len());
    s.write_all(m.as_bytes()).await.unwrap();
}

/// Writes in small pieces so packets are split across the client's reads.
async fn dribble(s: &mut TcpStream, bytes: &[u8]) {
    for c in bytes.chunks(4093) {
        if s.write_all(c).await.is_err() {
            return;
        }
    }
}

async fn serve_conn(phone: Arc<Phone>, mut s: TcpStream) {
    phone.connections.fetch_add(1, Ordering::SeqCst);
    let Some(req) = read_req(&mut s).await else {
        return;
    };
    if req == "host:version" {
        return okay_str(&mut s, "0029").await;
    }
    if req == "host:devices-l" {
        let l = format!(
            "{SERIAL}               device usb:1-1 product:p model:Fake_Phone device:d transport_id:3\n"
        );
        return okay_str(&mut s, &l).await;
    }
    if req == format!("host-serial:{SERIAL}:features") {
        return okay_str(&mut s, &phone.features).await;
    }
    if req.starts_with("host-serial:") {
        return fail(&mut s, "device 'GHOST' not found").await;
    }
    if req != format!("host:transport:{SERIAL}") {
        return fail(&mut s, &format!("device '{}' not found", &req[15..])).await;
    }
    s.write_all(b"OKAY").await.unwrap();
    let Some(svc) = read_req(&mut s).await else {
        return;
    };
    if let Some(cmd) = svc.strip_prefix("shell,v2,raw:") {
        phone.seen.lock().unwrap().push(cmd.to_string());
        s.write_all(b"OKAY").await.unwrap();
        let mut close = [0u8; 5];
        s.read_exact(&mut close).await.unwrap();
        assert_eq!(close, [4, 0, 0, 0, 0], "client closes stdin");
        match phone.shell.get(cmd).cloned() {
            Some(Reply::Shell {
                stdout,
                stderr,
                exit,
            }) => {
                let mut b = Vec::new();
                for c in stdout.chunks(3000) {
                    b.extend(shell_packet(1, c));
                }
                if !stderr.is_empty() {
                    b.extend(shell_packet(2, &stderr));
                }
                b.extend(shell_packet(3, &[exit]));
                dribble(&mut s, &b).await;
            }
            Some(Reply::Drop) => dribble(&mut s, &shell_packet(1, b"half")).await,
            None => {
                let mut b =
                    shell_packet(2, format!("/system/bin/sh: {cmd}: not found\n").as_bytes());
                b.extend(shell_packet(3, &[127]));
                dribble(&mut s, &b).await;
            }
        }
    } else if let Some(cmd) = svc.strip_prefix("shell:") {
        phone.seen.lock().unwrap().push(format!("v1:{cmd}"));
        s.write_all(b"OKAY").await.unwrap();
        if let Some(Reply::Shell { stdout, .. }) = phone.shell.get(cmd) {
            dribble(&mut s, stdout).await;
        }
    } else if svc == "sync:" {
        s.write_all(b"OKAY").await.unwrap();
        loop {
            let mut hdr = [0u8; 8];
            if s.read_exact(&mut hdr).await.is_err() {
                return;
            }
            let len = u32::from_le_bytes(hdr[4..8].try_into().unwrap()) as usize;
            let mut p = vec![0u8; len];
            s.read_exact(&mut p).await.unwrap();
            let path = String::from_utf8(p).unwrap();
            match &hdr[..4] {
                b"STA2" => {
                    let r = match phone.files.get(&path) {
                        Some((b, m)) => sta2_reply(0, 0o100660, b.len() as u64, *m),
                        None if path.ends_with('/') => sta2_reply(0, 0o040770, 4096, 1),
                        None => sta2_reply(2, 0, 0, 0),
                    };
                    s.write_all(&r).await.unwrap();
                }
                b"RECV" => {
                    let (bytes, _) = phone.files.get(&path).cloned().unwrap();
                    for c in bytes.chunks(SYNC_DATA_MAX) {
                        // Client may cancel and hang up mid-stream.
                        if s.write_all(&sync_packet(b"DATA", c)).await.is_err() {
                            return;
                        }
                    }
                    let _ = s.write_all(&sync_packet(b"DONE", b"")).await;
                }
                b"QUIT" => return,
                _ => panic!("unexpected sync request"),
            }
        }
    } else {
        fail(&mut s, "unknown service").await;
    }
}

async fn fake_server(phone: Phone) -> (u16, Arc<Phone>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let phone = Arc::new(phone);
    let p = phone.clone();
    tokio::spawn(async move {
        while let Ok((s, _)) = listener.accept().await {
            tokio::spawn(serve_conn(p.clone(), s));
        }
    });
    (port, phone)
}

fn ok(stdout: &str) -> Reply {
    Reply::Shell {
        stdout: stdout.as_bytes().to_vec(),
        stderr: Vec::new(),
        exit: 0,
    }
}

fn phone() -> Phone {
    Phone {
        features: "shell_v2,cmd,stat_v2,ls_v2".into(),
        ..Phone::default()
    }
}

const ROW: &str = "Row: 0 _id=1000000021, _data=/storage/emulated/0/DCIM/Camera/a.jpg, relative_path=DCIM/Camera/, _display_name=a.jpg, _size=4, datetaken=1, date_modified=2, width=1, height=1, mime_type=image/jpeg, orientation=NULL, duration=NULL\n";

#[tokio::test]
async fn version_and_devices() {
    let (port, _) = fake_server(phone()).await;
    assert_eq!(server_version(port, None).await.unwrap(), 0x29);
    let d = list_devices(port, None).await.unwrap();
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].serial, SERIAL);
    assert_eq!(d[0].model.as_deref(), Some("Fake Phone"));
}

#[tokio::test]
async fn no_server_and_no_binary_is_adb_not_found() {
    // Bind then drop: nothing listens on this port any more.
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    assert!(matches!(
        server_version(port, None).await,
        Err(DeviceError::AdbNotFound)
    ));
    let d = AdbServerDevice::new(SERIAL, port, None);
    assert!(matches!(
        d.list_media().await,
        Err(DeviceError::AdbNotFound)
    ));
}

#[tokio::test]
async fn shell_commands_parity() {
    let mut p = phone();
    p.shell.insert(list_media_cmd(), ok(ROW));
    let hash = "ab".repeat(32);
    let path = "/storage/emulated/0/WhatsApp Images/it's.jpg";
    p.shell.insert(
        stat_hash_cmd(path),
        ok(&format!("4:1737883604\n{hash}  {path}\n")),
    );
    p.shell.insert(
        stat_hash_cmd("/missing"),
        Reply::Shell {
            stdout: Vec::new(),
            stderr: b"stat: '/missing': No such file or directory\n".to_vec(),
            exit: 1,
        },
    );
    p.shell.insert(is_trashed_cmd(5), ok("Row: 0 _id=5\n"));
    p.shell.insert(is_trashed_cmd(6), ok("No result found.\n"));
    p.shell.insert(
        is_trashed_cmd(7),
        Reply::Shell {
            stdout: Vec::new(),
            stderr: b"Error while accessing provider:media\njava.lang.IllegalArgumentException: Invalid token\n\tat x\n".to_vec(),
            exit: 0,
        },
    );
    p.shell.insert(
        is_trashed_cmd(8),
        ok("usage: adb shell content [subcommand]\n\n[ERROR] Unsupported argument: x\n"),
    );
    let binary: Vec<u8> = (0..=255u8).cycle().take(7000).collect();
    p.shell.insert(
        read_head_cmd(path, 7000),
        Reply::Shell {
            stdout: binary.clone(),
            stderr: Vec::new(),
            exit: 0,
        },
    );
    p.shell.insert(read_head_cmd("/gone", 10), Reply::Drop);
    let (port, phone) = fake_server(p).await;
    let d = AdbServerDevice::new(SERIAL, port, None);

    let m = d.list_media().await.unwrap();
    assert_eq!(m[0].id, 1000000021);
    let i = d.stat_hash(path).await.unwrap();
    assert_eq!((i.size, i.mtime_s, i.sha256), (4, 1737883604, hash));
    assert!(
        matches!(d.stat_hash("/missing").await, Err(DeviceError::Command(m)) if m == "stat: '/missing': No such file or directory")
    );
    assert!(!d.is_trashed(5).await.unwrap());
    assert!(d.is_trashed(6).await.unwrap());
    assert!(
        matches!(d.is_trashed(7).await, Err(DeviceError::Command(m)) if m.contains("Invalid token") && !m.contains("\tat"))
    );
    assert!(
        matches!(d.is_trashed(8).await, Err(DeviceError::Command(m)) if m == "[ERROR] Unsupported argument: x")
    );
    // Unknown command: non-zero exit ⇒ Command with stderr.
    assert!(
        matches!(d.is_trashed(9).await, Err(DeviceError::Command(m)) if m.contains("not found"))
    );
    assert_eq!(d.read_head(path, 7000).await.unwrap(), binary);
    // Stream ends without exit packet ⇒ transport gone.
    assert!(matches!(
        d.read_head("/gone", 10).await,
        Err(DeviceError::Disconnected)
    ));

    // Exactly the shared command strings (quoted once, as one string).
    let seen = phone.seen.lock().unwrap().clone();
    assert!(seen.contains(&format!(
        "stat -c %s:%Y {q} && sha256sum {q}",
        q = super::super::shell_quote(path)
    )));
    // Features were fetched once and cached.
    let features_calls = phone.connections.load(Ordering::SeqCst) - seen.len();
    assert_eq!(features_calls, 1);
}

#[tokio::test]
async fn unknown_serial_is_disconnected() {
    let (port, _) = fake_server(phone()).await;
    let ghost = AdbServerDevice::new("GHOST", port, None);
    assert!(matches!(
        ghost.list_media().await,
        Err(DeviceError::Disconnected)
    ));
    assert!(matches!(
        ghost.pull("/x", Path::new("/tmp/never")).await,
        Err(DeviceError::Disconnected)
    ));
}

#[tokio::test]
async fn media_thumbnail_validation() {
    let mut p = phone();
    let jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3];
    p.shell.insert(
        media_thumbnail_cmd(1, false),
        Reply::Shell {
            stdout: jpeg.clone(),
            stderr: Vec::new(),
            exit: 0,
        },
    );
    p.shell.insert(
        media_thumbnail_cmd(2, true),
        Reply::Shell {
            stdout: Vec::new(),
            stderr:
                b"Error while accessing provider:media\njava.io.FileNotFoundException: No item\n"
                    .to_vec(),
            exit: 0,
        },
    );
    p.shell.insert(media_thumbnail_cmd(3, true), Reply::Drop);
    let (port, _) = fake_server(p).await;
    let d = AdbServerDevice::new(SERIAL, port, None);
    assert_eq!(d.media_thumbnail(1, false).await.unwrap(), jpeg);
    assert!(
        matches!(d.media_thumbnail(2, true).await, Err(DeviceError::Command(m)) if m == "Error while accessing provider:media")
    );
    assert!(matches!(
        d.media_thumbnail(3, true).await,
        Err(DeviceError::Disconnected)
    ));
}

#[tokio::test]
async fn shell_v1_fallback_without_shell_v2() {
    let mut p = Phone {
        features: "cmd".into(),
        ..Phone::default()
    };
    p.shell.insert(is_trashed_cmd(5), ok("Row: 0 _id=5\n"));
    let (port, phone) = fake_server(p).await;
    let d = AdbServerDevice::new(SERIAL, port, None);
    assert!(!d.is_trashed(5).await.unwrap());
    assert_eq!(
        phone.seen.lock().unwrap()[0],
        format!("v1:{}", is_trashed_cmd(5))
    );
}

#[tokio::test]
async fn pull_with_progress_mtime_and_errors() {
    let mut p = phone();
    let content: Vec<u8> = (0..(SYNC_DATA_MAX * 3 + 5))
        .map(|i| (i * 7 % 256) as u8)
        .collect();
    let remote = "/storage/emulated/0/Android/media/com.whatsapp/WhatsApp/Media/WhatsApp Images/IMG-1 (2).jpg";
    p.files
        .insert(remote.to_string(), (content.clone(), 1_737_883_604));
    let (port, _) = fake_server(p).await;
    let d = AdbServerDevice::new(SERIAL, port, None);
    let tmp = tempfile::tempdir().unwrap();
    let local = tmp.path().join("out.jpg");
    std::fs::write(&local, vec![1u8; 1_000_000]).unwrap(); // overwritten + truncated

    let seen = std::sync::Mutex::new(Vec::new());
    d.pull_with(
        remote,
        &local,
        &|b| seen.lock().unwrap().push(b),
        &AtomicBool::new(false),
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(&local).unwrap(), content);
    let seen = seen.into_inner().unwrap();
    assert_eq!(seen.len(), 4);
    assert_eq!(*seen.last().unwrap(), content.len() as u64);
    let meta = std::fs::metadata(&local).unwrap();
    assert_eq!(
        filetime::FileTime::from_last_modification_time(&meta).unix_seconds(),
        1_737_883_604
    );

    // Plain pull works the same.
    let local2 = tmp.path().join("plain.jpg");
    d.pull(remote, &local2).await.unwrap();
    assert_eq!(std::fs::read(&local2).unwrap(), content);

    // Missing remote / directory ⇒ Command, nothing written.
    let local3 = tmp.path().join("missing.jpg");
    assert!(
        matches!(d.pull("/sdcard/nope.jpg", &local3).await, Err(DeviceError::Command(m)) if m.contains("No such file or directory"))
    );
    assert!(matches!(
        d.pull("/sdcard/DCIM/", &local3).await,
        Err(DeviceError::Command(_))
    ));
    assert!(!local3.exists());

    // Cancel mid-file.
    let cancel = AtomicBool::new(false);
    let local4 = tmp.path().join("cancel.jpg");
    let r = d
        .pull_with(
            remote,
            &local4,
            &|b| {
                if b >= SYNC_DATA_MAX as u64 {
                    cancel.store(true, Ordering::SeqCst)
                }
            },
            &cancel,
        )
        .await;
    assert!(matches!(r, Err(DeviceError::Cancelled)));
    // Already cancelled ⇒ nothing happens.
    let local5 = tmp.path().join("never.jpg");
    assert!(matches!(
        d.pull_with(remote, &local5, &|_| {}, &cancel).await,
        Err(DeviceError::Cancelled)
    ));
    assert!(!local5.exists());
}

/// Read-only: a broken query (unknown where-column) must be an error, not "no photos".
/// Run: `PXLBLDR_SERIAL=<serial> cargo test --lib broken_query -- --ignored --nocapture`
#[tokio::test]
#[ignore]
async fn server_broken_query_is_error() {
    let serial = std::env::var("PXLBLDR_SERIAL").expect("set PXLBLDR_SERIAL");
    let dev = AdbServerDevice::new(serial, server_port(), super::super::locate_adb(None).ok());
    let cmd = format!(
        "content query --uri {} --projection _id --where {}",
        super::super::common::MEDIA_URI,
        super::super::shell_quote("nosuchcol=1")
    );
    let r = dev.content(&cmd).await;
    println!("broken query: {r:?}");
    assert!(matches!(r, Err(DeviceError::Command(m)) if m.contains("Invalid token nosuchcol")));
}
