//! Direct USB transport: talks the adb wire protocol to the phone's adb interface (class 0xFF,
//! subclass 0x42, protocol 0x01) with `nusb` (IOKit on macOS) — no `adb` program or server.
//!
//! - `UsbHub` (process-wide) keeps at most ONE connection per serial, shared by all callers
//!   (thumbnail workers run several streams in parallel over it). A dead connection (unplug,
//!   I/O error) is dropped and re-established on the next use.
//! - Listing: every USB device with an adb interface; serial = USB serial number (equals the
//!   adb serial on Pixel). State `device` once CNXN'd, `unauthorized` while the phone shows
//!   „USB-Debugging zulassen?“, `offline` if the interface cannot be claimed (e.g. another
//!   adb server owns it) or the handshake fails.
//! - Services run through `service.rs`, exactly like the adb-server backend.
pub mod auth;
pub mod conn;
pub mod proto;

use crate::device::service::{ServiceDevice, Transport};
use crate::device::{DeviceError, DeviceInfo, DeviceState};
use conn::{Connection, HandshakeError, MsgReader, MsgWriter, handshake};
use nusb::descriptors::TransferType;
use nusb::transfer::{Buffer, Bulk, In, Out, TransferError};
use proto::{HEADER_LEN, Message, decode_header, sanitize_prop};
use rsa::RsaPrivateKey;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::io::DuplexStream;
use tokio::sync::watch;

pub const ADB_CLASS: u8 = 0xFF;
pub const ADB_SUBCLASS: u8 = 0x42;
pub const ADB_PROTOCOL: u8 = 0x01;

/// How long the user has to tap „Zulassen“ before the attempt starts over.
const USER_AUTH_WAIT: Duration = Duration::from_secs(60);
/// How long `list_devices` waits for a fresh connection attempt before reporting its state.
const LIST_WAIT: Duration = Duration::from_secs(3);
/// How long an operation waits for the connection (handshake) to be established.
const CONNECT_WAIT: Duration = Duration::from_secs(15);
/// Pause after a failed attempt (busy interface, handshake error) before the next one.
const RETRY_PAUSE: Duration = Duration::from_secs(3);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

// ---------------------------------------------------------------------------------------------
// nusb message I/O
// ---------------------------------------------------------------------------------------------

fn transfer_err(e: TransferError) -> std::io::Error {
    use std::io::ErrorKind;
    let kind = match e {
        TransferError::Disconnected => ErrorKind::BrokenPipe,
        TransferError::Cancelled => ErrorKind::Interrupted,
        _ => ErrorKind::Other,
    };
    std::io::Error::new(kind, format!("USB transfer: {e}"))
}

/// Bulk IN → adb messages. Transfers are sized like the adb host does (header: one packet;
/// payload: its length rounded up to the max packet size), so a transfer never waits for
/// bytes of the next message; surplus bytes are kept anyway.
struct UsbReader {
    ep: nusb::Endpoint<Bulk, In>,
    pending: Vec<u8>,
    mps: usize,
    _intf: nusb::Interface,
}

impl UsbReader {
    async fn fill(&mut self, need: usize) -> std::io::Result<()> {
        while self.pending.len() < need {
            if self.ep.pending() == 0 {
                let want = need - self.pending.len();
                let len = want.div_ceil(self.mps).max(1) * self.mps;
                self.ep.submit(Buffer::new(len));
            }
            let c = self.ep.next_complete().await;
            c.status.map_err(transfer_err)?;
            self.pending.extend_from_slice(&c.buffer[..]);
        }
        Ok(())
    }
}

impl MsgReader for UsbReader {
    async fn read(&mut self) -> std::io::Result<Message> {
        self.fill(HEADER_LEN).await?;
        let hdr: [u8; HEADER_LEN] = self.pending[..HEADER_LEN].try_into().expect("24 bytes");
        let h = decode_header(&hdr)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let total = HEADER_LEN + h.data_length as usize;
        self.fill(total).await?;
        let data = self.pending[HEADER_LEN..total].to_vec();
        self.pending.drain(..total);
        Ok(Message {
            command: h.command,
            arg0: h.arg0,
            arg1: h.arg1,
            data,
        })
    }
}

/// adb messages → bulk OUT (header and payload as separate transfers, like the adb host).
struct UsbWriter {
    ep: nusb::Endpoint<Bulk, Out>,
    _intf: nusb::Interface,
}

impl MsgWriter for UsbWriter {
    async fn write(&mut self, m: Message) -> std::io::Result<()> {
        self.ep.submit(Buffer::from(m.header().to_vec()));
        let has_data = !m.data.is_empty();
        if has_data {
            self.ep.submit(Buffer::from(m.data));
        }
        for _ in 0..(1 + has_data as usize) {
            self.ep.next_complete().await.status.map_err(transfer_err)?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------------------------

/// A USB device exposing an adb interface.
#[derive(Debug, Clone)]
pub struct Found {
    pub serial: String,
    pub info: nusb::DeviceInfo,
    pub interface: u8,
}

fn adb_interface(info: &nusb::DeviceInfo) -> Option<u8> {
    info.interfaces()
        .find(|i| {
            i.class() == ADB_CLASS && i.subclass() == ADB_SUBCLASS && i.protocol() == ADB_PROTOCOL
        })
        .map(|i| i.interface_number())
}

/// All USB devices with an adb interface.
pub async fn scan() -> Result<Vec<Found>, DeviceError> {
    let devices = nusb::list_devices()
        .await
        .map_err(|e| DeviceError::Io(std::io::Error::other(e.to_string())))?;
    Ok(devices
        .filter_map(|info| {
            let interface = adb_interface(&info)?;
            let serial = info
                .serial_number()
                .filter(|s| !s.is_empty())
                .map(String::from)
                .unwrap_or_else(|| {
                    format!("usb-{:04x}-{:04x}", info.vendor_id(), info.product_id())
                });
            Some(Found {
                serial,
                info,
                interface,
            })
        })
        .collect())
}

#[derive(Debug, thiserror::Error)]
enum ConnectError {
    #[error("USB interface busy: {0}")]
    Busy(String),
    #[error(transparent)]
    Handshake(#[from] HandshakeError),
    #[error("{0}")]
    Other(String),
}

fn bulk_endpoints(intf: &nusb::Interface) -> Option<(u8, u8)> {
    let d = intf.descriptor()?;
    let bulk = || {
        d.endpoints()
            .filter(|e| e.transfer_type() == TransferType::Bulk)
    };
    let ep_in = bulk().find(|e| e.address() & 0x80 != 0)?.address();
    let ep_out = bulk().find(|e| e.address() & 0x80 == 0)?.address();
    Some((ep_in, ep_out))
}

async fn connect(
    found: &Found,
    keys: &[RsaPrivateKey],
    on_prompt: impl FnOnce(),
) -> Result<Arc<Connection>, ConnectError> {
    let dev = found
        .info
        .open()
        .await
        .map_err(|e| ConnectError::Busy(e.to_string()))?;
    let intf = dev
        .claim_interface(found.interface)
        .await
        .map_err(|e| ConnectError::Busy(e.to_string()))?;
    let (a_in, a_out) =
        bulk_endpoints(&intf).ok_or_else(|| ConnectError::Other("no bulk endpoints".into()))?;
    let ep_in = intf
        .endpoint::<Bulk, In>(a_in)
        .map_err(|e| ConnectError::Busy(e.to_string()))?;
    let ep_out = intf
        .endpoint::<Bulk, Out>(a_out)
        .map_err(|e| ConnectError::Busy(e.to_string()))?;
    let mut r = UsbReader {
        mps: ep_in.max_packet_size().max(64),
        ep: ep_in,
        pending: Vec::new(),
        _intf: intf.clone(),
    };
    let mut w = UsbWriter {
        ep: ep_out,
        _intf: intf,
    };
    let c = handshake(&mut r, &mut w, keys, USER_AUTH_WAIT, on_prompt).await?;
    if c.banner.kind != "device" {
        return Err(ConnectError::Other(format!(
            "device is in {} mode",
            c.banner.kind
        )));
    }
    Ok(Connection::start(r, w, &c))
}

// ---------------------------------------------------------------------------------------------
// Hub
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum SlotState {
    Connecting,
    /// Public key sent; the phone asks the user.
    Unauthorized,
    Ready(Arc<Connection>),
    /// Interface could not be claimed (another adb owns it) — or the handshake failed.
    Failed {
        busy: bool,
        reason: String,
    },
}

struct Slot {
    state: watch::Sender<SlotState>,
}

/// Process-wide registry of USB adb connections (one per serial).
pub struct UsbHub {
    slots: Mutex<HashMap<String, Arc<Slot>>>,
    key_dir: Mutex<Option<PathBuf>>,
    keys: tokio::sync::OnceCell<Arc<Vec<RsaPrivateKey>>>,
}

static HUB: OnceLock<UsbHub> = OnceLock::new();

pub fn hub() -> &'static UsbHub {
    HUB.get_or_init(|| UsbHub {
        slots: Mutex::new(HashMap::new()),
        key_dir: Mutex::new(None),
        keys: tokio::sync::OnceCell::new(),
    })
}

/// Where our own key (`pxlbldr-adbkey`) lives (the app data dir). Without it a generated key
/// is kept in memory only.
pub fn set_key_dir(dir: PathBuf) {
    *lock(&hub().key_dir) = Some(dir);
}

impl UsbHub {
    async fn keys(&self) -> Result<Arc<Vec<RsaPrivateKey>>, DeviceError> {
        self.keys
            .get_or_try_init(|| async {
                let app_key = lock(&self.key_dir)
                    .as_ref()
                    .map(|d| d.join(auth::APP_KEY_FILE));
                let keys = tokio::task::spawn_blocking(move || {
                    auth::load_keys(auth::adb_user_key_path().as_deref(), app_key.as_deref())
                })
                .await
                .map_err(|e| DeviceError::Command(e.to_string()))?
                .map_err(|e| DeviceError::Command(format!("adb key: {e}")))?;
                Ok(Arc::new(keys))
            })
            .await
            .cloned()
    }

    /// True while this process holds (or is establishing) a USB connection: then the adb
    /// interface is ours and an adb server could not use the phone anyway.
    pub fn has_connections(&self) -> bool {
        lock(&self.slots)
            .values()
            .any(|s| !matches!(*s.state.borrow(), SlotState::Failed { .. }))
    }

    /// Some phone's adb interface could not be claimed (another adb owns it).
    pub fn any_busy(&self) -> bool {
        lock(&self.slots)
            .values()
            .any(|s| matches!(*s.state.borrow(), SlotState::Failed { busy: true, .. }))
    }

    /// Slot for `found`, starting a connection attempt if there is none.
    fn ensure(&'static self, found: &Found) -> Arc<Slot> {
        let mut slots = lock(&self.slots);
        if let Some(s) = slots.get(&found.serial) {
            return s.clone();
        }
        let (tx, _) = watch::channel(SlotState::Connecting);
        let slot = Arc::new(Slot { state: tx });
        slots.insert(found.serial.clone(), slot.clone());
        tokio::spawn(self.run_slot(found.clone(), slot.clone()));
        slot
    }

    async fn run_slot(&'static self, found: Found, slot: Arc<Slot>) {
        let result = match self.keys().await {
            Ok(keys) => {
                let s = slot.clone();
                connect(&found, &keys, move || {
                    s.state.send_replace(SlotState::Unauthorized);
                })
                .await
            }
            Err(e) => Err(ConnectError::Other(e.to_string())),
        };
        match result {
            Ok(conn) => {
                slot.state.send_replace(SlotState::Ready(conn.clone()));
                conn.closed().await;
            }
            Err(e) => {
                let busy = matches!(e, ConnectError::Busy(_));
                slot.state.send_replace(SlotState::Failed {
                    busy,
                    reason: e.to_string(),
                });
                tokio::time::sleep(RETRY_PAUSE).await;
            }
        }
        let mut slots = lock(&self.slots);
        if slots
            .get(&found.serial)
            .is_some_and(|s| Arc::ptr_eq(s, &slot))
        {
            slots.remove(&found.serial);
        }
    }

    /// Waits up to `t` for `slot` to leave `Connecting`.
    async fn settle(slot: &Slot, t: Duration) -> SlotState {
        let mut rx = slot.state.subscribe();
        let _ = tokio::time::timeout(t, rx.wait_for(|s| !matches!(s, SlotState::Connecting))).await;
        rx.borrow().clone()
    }

    /// Phones with an adb interface, connecting to new ones (like `adb devices -l`).
    pub async fn list_devices(&'static self) -> Result<Vec<DeviceInfo>, DeviceError> {
        let found = scan().await?;
        let mut out = Vec::new();
        for f in &found {
            let slot = self.ensure(f);
            let state = Self::settle(&slot, LIST_WAIT).await;
            let (state, model) = match state {
                SlotState::Ready(c) if c.is_alive() => (
                    DeviceState::Device,
                    // Same spelling as `parse_devices` gives for `adb devices -l`.
                    c.banner
                        .model
                        .as_deref()
                        .map(|m| sanitize_prop(m).replace('_', " ")),
                ),
                SlotState::Unauthorized => (DeviceState::Unauthorized, None),
                _ => (DeviceState::Offline, None),
            };
            out.push(DeviceInfo {
                serial: f.serial.clone(),
                state,
                model,
            });
        }
        Ok(out)
    }

    /// Closes every USB connection and waits (≤ 5 s) until the interfaces are released, e.g.
    /// to hand the phone over to an adb server.
    pub async fn disconnect_all(&'static self) {
        let slots: Vec<Arc<Slot>> = lock(&self.slots).values().cloned().collect();
        for s in &slots {
            if let SlotState::Ready(c) = &*s.state.borrow() {
                c.close();
            }
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !lock(&self.slots).is_empty() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // Let the reader/writer tasks drop their endpoints.
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    /// The live connection to `serial` (connecting if needed).
    pub async fn connection(&'static self, serial: &str) -> Result<Arc<Connection>, DeviceError> {
        let existing = lock(&self.slots).get(serial).cloned();
        let slot = match existing {
            Some(s) => s,
            None => {
                let found = scan().await?;
                let f = found
                    .iter()
                    .find(|f| f.serial == serial)
                    .ok_or(DeviceError::Disconnected)?;
                self.ensure(f)
            }
        };
        match Self::settle(&slot, CONNECT_WAIT).await {
            SlotState::Ready(c) if c.is_alive() => Ok(c),
            SlotState::Unauthorized => Err(DeviceError::Unauthorized),
            _ => Err(DeviceError::Disconnected),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Device
// ---------------------------------------------------------------------------------------------

/// Service transport over the shared USB connection of one serial.
#[derive(Debug, Clone)]
pub struct UsbTransport {
    pub serial: String,
}

/// Device backend speaking adb directly over USB.
pub type UsbDevice = ServiceDevice<UsbTransport>;

impl UsbDevice {
    pub fn new(serial: impl Into<String>) -> Self {
        ServiceDevice::from_transport(UsbTransport {
            serial: serial.into(),
        })
    }
}

impl Transport for UsbTransport {
    type Stream = DuplexStream;

    async fn open(&self, service: &str) -> Result<DuplexStream, DeviceError> {
        hub().connection(&self.serial).await?.open(service).await
    }

    async fn has_feature(&self, name: &str) -> Result<bool, DeviceError> {
        Ok(hub().connection(&self.serial).await?.supports(name))
    }
}
