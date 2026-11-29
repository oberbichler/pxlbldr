//! adb transport messages (AOSP `packages/modules/adb/protocol.txt`).
//!
//! Every message is a 24-byte little-endian header
//! `command, arg0, arg1, data_length, data_check, magic (= command ^ 0xffffffff)` followed by
//! `data_length` payload bytes.

pub const A_SYNC: u32 = 0x434e5953;
pub const A_CNXN: u32 = 0x4e584e43;
pub const A_OPEN: u32 = 0x4e45504f;
pub const A_OKAY: u32 = 0x59414b4f;
pub const A_CLSE: u32 = 0x45534c43;
pub const A_WRTE: u32 = 0x45545257;
pub const A_AUTH: u32 = 0x48545541;
pub const A_STLS: u32 = 0x534c5453;

/// Protocol version with "no payload checksum" (devices skip `data_check`).
pub const A_VERSION: u32 = 0x0100_0001;
/// Our max payload per message (1 MiB, like the adb host).
pub const MAX_PAYLOAD: u32 = 1024 * 1024;

pub const AUTH_TOKEN: u32 = 1;
pub const AUTH_SIGNATURE: u32 = 2;
pub const AUTH_RSAPUBLICKEY: u32 = 3;

pub const HEADER_LEN: usize = 24;

/// Features we implement (the device only uses services/features both sides announce).
pub const HOST_FEATURES: &[&str] = &["shell_v2", "cmd", "stat_v2", "ls_v2"];

#[derive(Clone, PartialEq, Eq)]
pub struct Message {
    pub command: u32,
    pub arg0: u32,
    pub arg1: u32,
    pub data: Vec<u8>,
}

impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}({:#x}, {:#x}, {} bytes)",
            command_name(self.command),
            self.arg0,
            self.arg1,
            self.data.len()
        )
    }
}

pub fn command_name(c: u32) -> String {
    let b = c.to_le_bytes();
    if b.iter().all(u8::is_ascii_uppercase) {
        String::from_utf8_lossy(&b).into_owned()
    } else {
        format!("{c:#010x}")
    }
}

/// Legacy `data_check`: the byte sum of the payload (ignored by devices for version
/// ≥ 0x01000001, filled anyway because it is cheap).
pub fn checksum(data: &[u8]) -> u32 {
    data.iter().fold(0u32, |s, &b| s.wrapping_add(b as u32))
}

impl Message {
    pub fn new(command: u32, arg0: u32, arg1: u32, data: impl Into<Vec<u8>>) -> Self {
        Self {
            command,
            arg0,
            arg1,
            data: data.into(),
        }
    }

    pub fn header(&self) -> [u8; HEADER_LEN] {
        let mut h = [0u8; HEADER_LEN];
        let words = [
            self.command,
            self.arg0,
            self.arg1,
            self.data.len() as u32,
            checksum(&self.data),
            self.command ^ 0xffff_ffff,
        ];
        for (i, w) in words.iter().enumerate() {
            h[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        h
    }

    /// Header + payload in one buffer.
    pub fn encode(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(HEADER_LEN + self.data.len());
        v.extend_from_slice(&self.header());
        v.extend_from_slice(&self.data);
        v
    }
}

/// A decoded header (payload follows separately).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub command: u32,
    pub arg0: u32,
    pub arg1: u32,
    pub data_length: u32,
    pub data_check: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HeaderError {
    #[error("bad adb header magic for command {0}")]
    Magic(String),
    #[error("adb payload too large: {0} bytes")]
    TooLarge(u32),
}

pub fn decode_header(b: &[u8; HEADER_LEN]) -> Result<Header, HeaderError> {
    let w = |i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().expect("4 bytes"));
    let h = Header {
        command: w(0),
        arg0: w(1),
        arg1: w(2),
        data_length: w(3),
        data_check: w(4),
    };
    if w(5) != h.command ^ 0xffff_ffff {
        return Err(HeaderError::Magic(command_name(h.command)));
    }
    // Devices never exceed 1 MiB (MAX_PAYLOAD); allow some slack, refuse garbage.
    if h.data_length > 16 * MAX_PAYLOAD {
        return Err(HeaderError::TooLarge(h.data_length));
    }
    Ok(h)
}

/// `host::features=…` (our CNXN payload).
pub fn host_banner() -> String {
    format!("host::features={}", HOST_FEATURES.join(","))
}

/// The device's CNXN payload, e.g.
/// `device::ro.product.name=shiba;ro.product.model=Pixel 8;ro.product.device=shiba;features=shell_v2,…`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceBanner {
    /// `device`, `bootloader`, `recovery`, `sideload`, …
    pub kind: String,
    pub product: Option<String>,
    pub model: Option<String>,
    pub device: Option<String>,
    pub features: Vec<String>,
}

pub fn parse_banner(payload: &[u8]) -> DeviceBanner {
    let s = String::from_utf8_lossy(payload);
    let s = s.trim_end_matches('\0');
    let (kind, rest) = match s.split_once("::") {
        Some((k, r)) => (k, r),
        None => (s.split(':').next().unwrap_or(""), ""),
    };
    let mut b = DeviceBanner {
        kind: kind.to_string(),
        ..DeviceBanner::default()
    };
    for prop in rest.split(';') {
        let Some((k, v)) = prop.split_once('=') else {
            continue;
        };
        let v = v.to_string();
        match k {
            "ro.product.name" => b.product = Some(v),
            "ro.product.model" => b.model = Some(v),
            "ro.product.device" => b.device = Some(v),
            "features" => {
                b.features = v
                    .split(',')
                    .map(str::trim)
                    .filter(|f| !f.is_empty())
                    .map(String::from)
                    .collect()
            }
            _ => {}
        }
    }
    b
}

/// adb's `devices -l` spelling of a property value: everything except `[A-Za-z0-9._-]`
/// becomes `_` (`Pixel 8` → `Pixel_8`); `parse_devices` then shows `_` as space, so USB and
/// adb-server listings end up identical.
pub fn sanitize_prop(v: &str) -> String {
    v.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_constants_are_ascii() {
        assert_eq!(&A_CNXN.to_le_bytes(), b"CNXN");
        assert_eq!(&A_AUTH.to_le_bytes(), b"AUTH");
        assert_eq!(&A_OPEN.to_le_bytes(), b"OPEN");
        assert_eq!(&A_OKAY.to_le_bytes(), b"OKAY");
        assert_eq!(&A_WRTE.to_le_bytes(), b"WRTE");
        assert_eq!(&A_CLSE.to_le_bytes(), b"CLSE");
        assert_eq!(&A_SYNC.to_le_bytes(), b"SYNC");
        assert_eq!(&A_STLS.to_le_bytes(), b"STLS");
    }

    #[test]
    fn header_roundtrip_and_magic() {
        let m = Message::new(A_WRTE, 7, 0x1234, b"abc".to_vec());
        let h = m.header();
        assert_eq!(&h[0..4], b"WRTE");
        assert_eq!(u32::from_le_bytes(h[4..8].try_into().unwrap()), 7);
        assert_eq!(u32::from_le_bytes(h[8..12].try_into().unwrap()), 0x1234);
        assert_eq!(u32::from_le_bytes(h[12..16].try_into().unwrap()), 3);
        assert_eq!(u32::from_le_bytes(h[16..20].try_into().unwrap()), 294);
        assert_eq!(
            u32::from_le_bytes(h[20..24].try_into().unwrap()),
            A_WRTE ^ 0xffff_ffff
        );
        let d = decode_header(&h).unwrap();
        assert_eq!(
            d,
            Header {
                command: A_WRTE,
                arg0: 7,
                arg1: 0x1234,
                data_length: 3,
                data_check: 294
            }
        );
        let enc = m.encode();
        assert_eq!(&enc[..24], &h);
        assert_eq!(&enc[24..], b"abc");

        let mut bad = h;
        bad[20] ^= 1;
        assert!(matches!(decode_header(&bad), Err(HeaderError::Magic(c)) if c == "WRTE"));
        let mut huge = Message::new(A_WRTE, 0, 0, vec![]).header();
        huge[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            decode_header(&huge),
            Err(HeaderError::TooLarge(_))
        ));
    }

    #[test]
    fn cnxn_header_known_bytes() {
        // CNXN(A_VERSION, MAX_PAYLOAD, "host::\0") as sent by adb.
        let m = Message::new(A_CNXN, A_VERSION, MAX_PAYLOAD, b"host::\0".to_vec());
        let h = m.header();
        assert_eq!(
            h,
            [
                0x43, 0x4e, 0x58, 0x4e, 0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x10, 0x00, 0x07, 0x00,
                0x00, 0x00, 0x32, 0x02, 0x00, 0x00, 0xbc, 0xb1, 0xa7, 0xb1
            ]
        );
    }

    #[test]
    fn banner_parse() {
        let b = parse_banner(
            b"device::ro.product.name=shiba;ro.product.model=Pixel 8;ro.product.device=shiba;features=shell_v2,cmd,stat_v2,ls_v2\0",
        );
        assert_eq!(b.kind, "device");
        assert_eq!(b.model.as_deref(), Some("Pixel 8"));
        assert_eq!(b.product.as_deref(), Some("shiba"));
        assert_eq!(b.device.as_deref(), Some("shiba"));
        assert_eq!(b.features, ["shell_v2", "cmd", "stat_v2", "ls_v2"]);

        let r = parse_banner(b"recovery::");
        assert_eq!(r.kind, "recovery");
        assert!(r.features.is_empty() && r.model.is_none());
        assert_eq!(parse_banner(b"sideload").kind, "sideload");
        assert_eq!(sanitize_prop("Pixel 8"), "Pixel_8");
        assert_eq!(sanitize_prop("SM-G9.1_x"), "SM-G9.1_x");
    }

    #[test]
    fn host_banner_announces_shell_v2_and_stat_v2() {
        let b = host_banner();
        assert!(b.starts_with("host::features="));
        assert!(b.contains("shell_v2") && b.contains("stat_v2"));
        assert!(
            !b.contains("delayed_ack"),
            "we keep one WRTE in flight per stream"
        );
    }
}
