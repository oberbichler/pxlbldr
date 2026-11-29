//! One adb connection to a device (after CNXN), multiplexing service streams.
//!
//! - `OPEN(local, 0, "service\0")` → device answers `OKAY(remote, local)` (or `CLSE` = refused).
//! - Data: `WRTE(local, remote, bytes)`; the receiver acknowledges each WRTE with `OKAY`.
//!   Without `delayed_ack` (we do not announce it) only ONE WRTE per direction and stream is in
//!   flight: we send the next WRTE only after the device's OKAY, and we OKAY the device's WRTE
//!   only after its bytes went into the stream buffer (back-pressure for slow consumers).
//! - `CLSE(local, remote)` closes a stream from either side.
//!
//! Each OPEN hands the caller one half of a `tokio::io::duplex` pair; a small task per stream
//! pumps bytes between the other half and the connection. Service-level code (shell v2, sync)
//! therefore runs unchanged on these streams (see `service.rs`).
//!
//! Losing the device (read/write error, unplug) kills the connection: every stream's pump ends,
//! callers see EOF / broken pipe, which the service layer reports as `Disconnected`.
use super::auth::{android_pubkey_payload, key_comment, sign_token};
use super::proto::{
    A_AUTH, A_CLSE, A_CNXN, A_OKAY, A_OPEN, A_STLS, A_VERSION, A_WRTE, AUTH_RSAPUBLICKEY,
    AUTH_SIGNATURE, AUTH_TOKEN, DeviceBanner, MAX_PAYLOAD, Message, host_banner, parse_banner,
};
use crate::device::DeviceError;
use crate::device::service::Transport;
use rsa::RsaPrivateKey;
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::sync::{mpsc, oneshot, watch};

/// Buffer of each stream's duplex pipe (≥ one max-size WRTE keeps the pump flowing).
const STREAM_BUF: usize = 2 << 20;
/// How long the device may take to accept an OPEN.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// How long one handshake step may take before the user is involved.
const HANDSHAKE_STEP_TIMEOUT: Duration = Duration::from_secs(10);

/// Reads whole adb messages from the device.
pub trait MsgReader: Send + 'static {
    fn read(&mut self) -> impl Future<Output = std::io::Result<Message>> + Send;
}

/// Writes whole adb messages to the device.
pub trait MsgWriter: Send + 'static {
    fn write(&mut self, m: Message) -> impl Future<Output = std::io::Result<()>> + Send;
}

// ---------------------------------------------------------------------------------------------
// Handshake
// ---------------------------------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum HandshakeError {
    #[error("device I/O: {0}")]
    Io(#[from] std::io::Error),
    /// The public key was sent and the user did not tap „Zulassen“ in time.
    #[error("USB debugging not allowed on the phone (yet)")]
    Unauthorized,
    #[error("adb handshake: {0}")]
    Protocol(String),
}

/// Result of a successful CNXN exchange.
#[derive(Debug, Clone)]
pub struct Connected {
    pub banner: DeviceBanner,
    /// Max payload per message we may send (device's max_data, capped at ours).
    pub max_data: usize,
    /// Whether the user had to allow the key on the phone.
    pub prompted: bool,
}

async fn read_timeout<R: MsgReader>(r: &mut R, t: Duration) -> Result<Message, HandshakeError> {
    match tokio::time::timeout(t, r.read()).await {
        Ok(m) => Ok(m?),
        Err(_) => Err(HandshakeError::Unauthorized),
    }
}

/// CNXN + AUTH: sign the device's token with each key; if all are rejected, send the first
/// key's public key (the phone asks „USB-Debugging zulassen?“), call `on_prompt` and wait up to
/// `user_wait` for the CNXN.
pub async fn handshake<R: MsgReader, W: MsgWriter>(
    r: &mut R,
    w: &mut W,
    keys: &[RsaPrivateKey],
    user_wait: Duration,
    on_prompt: impl FnOnce(),
) -> Result<Connected, HandshakeError> {
    w.write(Message::new(
        A_CNXN,
        A_VERSION,
        MAX_PAYLOAD,
        host_banner().into_bytes(),
    ))
    .await?;
    let mut next_key = 0;
    let mut on_prompt = Some(on_prompt);
    let mut prompted = false;
    loop {
        let wait = if prompted {
            user_wait
        } else {
            HANDSHAKE_STEP_TIMEOUT
        };
        let m = match read_timeout(r, wait).await {
            Err(HandshakeError::Unauthorized) if !prompted => {
                return Err(HandshakeError::Protocol(
                    "device did not answer CNXN".into(),
                ));
            }
            other => other?,
        };
        match m.command {
            A_CNXN => {
                return Ok(Connected {
                    banner: parse_banner(&m.data),
                    max_data: m.arg1.clamp(4096, MAX_PAYLOAD) as usize,
                    prompted,
                });
            }
            A_AUTH if m.arg0 == AUTH_TOKEN && !prompted => {
                if let Some(key) = keys.get(next_key) {
                    next_key += 1;
                    let sig = sign_token(key, &m.data).map_err(HandshakeError::Protocol)?;
                    w.write(Message::new(A_AUTH, AUTH_SIGNATURE, 0, sig))
                        .await?;
                } else {
                    let key = keys
                        .first()
                        .ok_or_else(|| HandshakeError::Protocol("no adb key".into()))?;
                    let payload = android_pubkey_payload(&key.to_public_key(), &key_comment())
                        .map_err(HandshakeError::Protocol)?;
                    w.write(Message::new(A_AUTH, AUTH_RSAPUBLICKEY, 0, payload))
                        .await?;
                    prompted = true;
                    if let Some(f) = on_prompt.take() {
                        f();
                    }
                }
            }
            A_STLS => {
                return Err(HandshakeError::Protocol(
                    "device requires TLS (not supported over USB)".into(),
                ));
            }
            _ => {} // stale traffic from an earlier session, further tokens while prompting
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Connection
// ---------------------------------------------------------------------------------------------

#[derive(Debug)]
enum Incoming {
    Okay,
    Data(Vec<u8>),
    Close,
}

type OpenReply = Result<(u32, mpsc::UnboundedReceiver<Incoming>), ()>;

enum Slot {
    Opening(oneshot::Sender<OpenReply>),
    Open(mpsc::UnboundedSender<Incoming>),
}

struct Inner {
    out: mpsc::UnboundedSender<Message>,
    streams: Mutex<HashMap<u32, Slot>>,
    next_id: AtomicU32,
    dead: watch::Sender<bool>,
}

impl Inner {
    fn send(&self, m: Message) {
        let _ = self.out.send(m);
    }

    fn kill(&self) {
        self.dead.send_replace(true);
        // Dropping the slots ends every stream pump and fails pending opens.
        self.streams
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }

    fn remove(&self, local: u32) -> Option<Slot> {
        self.streams
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&local)
    }

    fn dispatch(&self, m: Message) {
        let mut streams = self.streams.lock().unwrap_or_else(|p| p.into_inner());
        let (remote, local) = (m.arg0, m.arg1);
        match m.command {
            A_OKAY => match streams.remove(&local) {
                Some(Slot::Opening(reply)) => {
                    let (tx, rx) = mpsc::unbounded_channel();
                    if reply.send(Ok((remote, rx))).is_ok() {
                        streams.insert(local, Slot::Open(tx));
                    } else {
                        // Opener gave up (timeout): close the device side again.
                        self.send(Message::new(A_CLSE, local, remote, vec![]));
                    }
                }
                Some(Slot::Open(tx)) => {
                    let _ = tx.send(Incoming::Okay);
                    streams.insert(local, Slot::Open(tx));
                }
                None => {}
            },
            A_WRTE => match streams.get(&local) {
                Some(Slot::Open(tx)) => {
                    let _ = tx.send(Incoming::Data(m.data));
                }
                _ => self.send(Message::new(A_CLSE, 0, remote, vec![])),
            },
            A_CLSE => match streams.remove(&local) {
                Some(Slot::Opening(reply)) => {
                    let _ = reply.send(Err(()));
                }
                Some(Slot::Open(tx)) => {
                    let _ = tx.send(Incoming::Close);
                }
                None => {}
            },
            A_CNXN => {
                // The device restarted its side: all streams are void.
                drop(streams);
                self.kill();
            }
            _ => {}
        }
    }
}

/// A live adb connection. Cheap to share (`Arc`); dropped connections close nothing on the
/// device by themselves — call `close` (or lose the device).
pub struct Connection {
    inner: Arc<Inner>,
    pub banner: DeviceBanner,
    max_data: usize,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("banner", &self.banner)
            .field("max_data", &self.max_data)
            .field("alive", &self.is_alive())
            .finish()
    }
}

impl Connection {
    /// Starts the reader and writer tasks for an already handshaken device.
    pub fn start<R: MsgReader, W: MsgWriter>(mut r: R, mut w: W, c: &Connected) -> Arc<Self> {
        let (out, mut out_rx) = mpsc::unbounded_channel::<Message>();
        let (dead, _) = watch::channel(false);
        let inner = Arc::new(Inner {
            out,
            streams: Mutex::new(HashMap::new()),
            next_id: AtomicU32::new(1),
            dead,
        });

        let wi = inner.clone();
        let mut wdead = inner.dead.subscribe();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    m = out_rx.recv() => {
                        let Some(m) = m else { break };
                        if w.write(m).await.is_err() {
                            wi.kill();
                            break;
                        }
                    }
                    () = until_dead(&mut wdead) => break,
                }
            }
        });

        let ri = inner.clone();
        let mut rdead = inner.dead.subscribe();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    m = r.read() => match m {
                        Ok(m) => ri.dispatch(m),
                        Err(_) => {
                            ri.kill();
                            break;
                        }
                    },
                    () = until_dead(&mut rdead) => break,
                }
            }
        });

        Arc::new(Self {
            inner,
            banner: c.banner.clone(),
            max_data: c.max_data,
        })
    }

    pub fn is_alive(&self) -> bool {
        !*self.inner.dead.borrow()
    }

    /// Resolves once the connection is dead.
    pub async fn closed(&self) {
        until_dead(&mut self.inner.dead.subscribe()).await;
    }

    /// Kills the connection (all streams end).
    pub fn close(&self) {
        self.inner.kill();
    }

    pub fn supports(&self, name: &str) -> bool {
        self.banner.features.iter().any(|f| f == name)
    }

    /// Opens a service stream. Refused by the device ⇒ `Command`; connection lost ⇒
    /// `Disconnected`.
    pub async fn open(&self, service: &str) -> Result<DuplexStream, DeviceError> {
        if !self.is_alive() {
            return Err(DeviceError::Disconnected);
        }
        let local = self.inner.next_id.fetch_add(1, Ordering::Relaxed).max(1);
        let (tx, rx) = oneshot::channel();
        self.inner
            .streams
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(local, Slot::Opening(tx));
        let mut svc = service.as_bytes().to_vec();
        svc.push(0);
        self.inner.send(Message::new(A_OPEN, local, 0, svc));
        let (remote, inbox) = match tokio::time::timeout(OPEN_TIMEOUT, rx).await {
            Ok(Ok(Ok(v))) => v,
            Ok(Ok(Err(()))) => {
                return Err(DeviceError::Command(format!(
                    "device refused service {service:?}"
                )));
            }
            Ok(Err(_)) => return Err(DeviceError::Disconnected),
            Err(_) => {
                // The device stopped answering: start over with a fresh connection.
                self.inner.remove(local);
                self.inner.kill();
                return Err(DeviceError::Disconnected);
            }
        };
        let (app, side) = tokio::io::duplex(STREAM_BUF);
        tokio::spawn(pump(
            self.inner.clone(),
            local,
            remote,
            side,
            inbox,
            self.max_data,
        ));
        Ok(app)
    }
}

async fn until_dead(rx: &mut watch::Receiver<bool>) {
    loop {
        let dead = *rx.borrow_and_update();
        if dead || rx.changed().await.is_err() {
            return;
        }
    }
}

/// Moves bytes between one stream's duplex half and the connection, with adb flow control.
async fn pump(
    inner: Arc<Inner>,
    local: u32,
    remote: u32,
    side: DuplexStream,
    mut inbox: mpsc::UnboundedReceiver<Incoming>,
    max_data: usize,
) {
    let (mut rd, mut wr) = tokio::io::split(side);
    let mut buf = vec![0u8; max_data];
    let mut awaiting_okay = false;
    let close = |inner: &Inner| {
        if inner.remove(local).is_some() {
            inner.send(Message::new(A_CLSE, local, remote, vec![]));
        }
    };
    loop {
        tokio::select! {
            biased;
            msg = inbox.recv() => match msg {
                // Connection gone or device closed the stream: dropping `side` gives the
                // caller EOF after the buffered bytes.
                None | Some(Incoming::Close) => return,
                Some(Incoming::Okay) => awaiting_okay = false,
                Some(Incoming::Data(d)) => {
                    if wr.write_all(&d).await.is_err() {
                        // Caller dropped its half (e.g. cancelled pull).
                        return close(&inner);
                    }
                    inner.send(Message::new(A_OKAY, local, remote, vec![]));
                }
            },
            n = rd.read(&mut buf), if !awaiting_okay => match n {
                Ok(0) | Err(_) => return close(&inner),
                Ok(n) => {
                    inner.send(Message::new(A_WRTE, local, remote, buf[..n].to_vec()));
                    awaiting_okay = true;
                }
            },
        }
    }
}

impl Transport for Arc<Connection> {
    type Stream = DuplexStream;

    async fn open(&self, service: &str) -> Result<DuplexStream, DeviceError> {
        Connection::open(self, service).await
    }

    async fn has_feature(&self, name: &str) -> Result<bool, DeviceError> {
        Ok(self.supports(name))
    }
}

#[cfg(test)]
#[path = "conn_tests.rs"]
mod tests;
