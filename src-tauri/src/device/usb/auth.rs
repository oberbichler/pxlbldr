//! adb RSA authentication (AOSP adb `auth.cpp`, `adb_auth_host.cpp`, `rsa_2048_key.cpp`).
//!
//! - The device sends `AUTH TOKEN` with 20 random bytes. The host signs them with
//!   `RSA_sign(NID_sha1, token)`, i.e. PKCS#1 v1.5 with the token treated as a SHA-1 digest
//!   (DigestInfo prefix + token), and answers `AUTH SIGNATURE`.
//! - If every key is rejected, the host sends `AUTH RSAPUBLICKEY` with its public key in
//!   Android's mincrypt format (base64 + ` user@host` + NUL); the phone then asks
//!   „USB-Debugging zulassen?“.
//!
//! Keys: `~/.android/adbkey` (read-only; the adb CLI's key, so a Mac that already allowed
//! adb needs no new prompt) and otherwise our own 2048-bit key `pxlbldr-adbkey` (0600) in the
//! app data dir, generated once.
use base64::Engine;
use rsa::pkcs1::DecodeRsaPrivateKey;
use rsa::pkcs8::{DecodePrivateKey, EncodePrivateKey, LineEnding};
use rsa::traits::PublicKeyParts;
use rsa::{BigUint, Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey};
use std::io::Write;
use std::path::{Path, PathBuf};

/// DER DigestInfo prefix for SHA-1 (RFC 8017 §9.2 note 1).
const SHA1_DIGEST_INFO: [u8; 15] = [
    0x30, 0x21, 0x30, 0x09, 0x06, 0x05, 0x2b, 0x0e, 0x03, 0x02, 0x1a, 0x05, 0x00, 0x04, 0x14,
];
pub const TOKEN_SIZE: usize = 20;
/// Android's public key format only knows 2048-bit keys.
pub const KEY_BITS: usize = 2048;
const KEY_WORDS: usize = KEY_BITS / 32;
pub const APP_KEY_FILE: &str = "pxlbldr-adbkey";

fn sha1_scheme() -> Pkcs1v15Sign {
    Pkcs1v15Sign {
        hash_len: Some(TOKEN_SIZE),
        prefix: SHA1_DIGEST_INFO.to_vec().into_boxed_slice(),
    }
}

/// `RSA_sign(NID_sha1, token)`.
pub fn sign_token(key: &RsaPrivateKey, token: &[u8]) -> Result<Vec<u8>, String> {
    if token.len() != TOKEN_SIZE {
        return Err(format!("unexpected AUTH token size {}", token.len()));
    }
    key.sign(sha1_scheme(), token).map_err(|e| e.to_string())
}

/// Checks a token signature (tests; mirrors adbd's `RSA_verify(NID_sha1, …)`).
pub fn verify_token(key: &RsaPublicKey, token: &[u8], sig: &[u8]) -> bool {
    key.verify(sha1_scheme(), token, sig).is_ok()
}

/// -1 / n0 mod 2^32 (Montgomery constant), by Newton iteration on the low word.
pub fn n0inv(n: &BigUint) -> u32 {
    let n0 = u32_digits(n).first().copied().unwrap_or(1);
    // x = n0 is correct to 3 bits for odd n0; each step doubles the correct bits.
    let mut x = n0;
    for _ in 0..5 {
        x = x.wrapping_mul(2u32.wrapping_sub(n0.wrapping_mul(x)));
    }
    x.wrapping_neg()
}

/// Little-endian 32-bit words of `v` (as many as needed, at least one).
fn u32_digits(v: &BigUint) -> Vec<u32> {
    v.to_bytes_le()
        .chunks(4)
        .map(|c| {
            let mut w = [0u8; 4];
            w[..c.len()].copy_from_slice(c);
            u32::from_le_bytes(w)
        })
        .collect()
}

fn words_le(v: &BigUint) -> [u32; KEY_WORDS] {
    let mut out = [0u32; KEY_WORDS];
    for (o, d) in out.iter_mut().zip(u32_digits(v)) {
        *o = d;
    }
    out
}

/// Android's `RSAPublicKey` struct: `{ u32 len (= 64 words), u32 n0inv, u32 n[64],
/// u32 rr[64], u32 exponent }`, all little-endian; `rr = (2^2048)^2 mod n`.
pub fn android_pubkey_bytes(key: &RsaPublicKey) -> Result<Vec<u8>, String> {
    let n = key.n();
    if n.bits() != KEY_BITS {
        return Err(format!(
            "adb needs a {KEY_BITS}-bit RSA key (got {})",
            n.bits()
        ));
    }
    let e = u32_digits(key.e());
    let e = match e.as_slice() {
        [e] => *e,
        _ => return Err("unsupported RSA exponent".into()),
    };
    let rr = (BigUint::from(1u32) << (2 * KEY_BITS)) % n;
    let mut v = Vec::with_capacity(4 * (3 + 2 * KEY_WORDS));
    v.extend((KEY_WORDS as u32).to_le_bytes());
    v.extend(n0inv(n).to_le_bytes());
    for w in words_le(n) {
        v.extend(w.to_le_bytes());
    }
    for w in words_le(&rr) {
        v.extend(w.to_le_bytes());
    }
    v.extend(e.to_le_bytes());
    Ok(v)
}

/// Payload of `AUTH RSAPUBLICKEY`: `<base64 key> <user>@<host>\0`.
pub fn android_pubkey_payload(key: &RsaPublicKey, comment: &str) -> Result<Vec<u8>, String> {
    let b64 = base64::engine::general_purpose::STANDARD.encode(android_pubkey_bytes(key)?);
    let mut v = format!("{b64} {comment}").into_bytes();
    v.push(0);
    Ok(v)
}

/// ` pxlbldr@<hostname>` comment shown on the phone's key list.
pub fn key_comment() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: buf is valid for buf.len() bytes; gethostname NUL-terminates on success.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    let host = if rc == 0 {
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        String::from_utf8_lossy(&buf[..end]).into_owned()
    } else {
        "mac".to_string()
    };
    format!("pxlbldr@{host}")
}

/// PEM private key in PKCS#8 (`BEGIN PRIVATE KEY`, what current adb writes) or PKCS#1
/// (`BEGIN RSA PRIVATE KEY`, older adb).
pub fn parse_private_key_pem(pem: &str) -> Result<RsaPrivateKey, String> {
    if pem.contains("BEGIN RSA PRIVATE KEY") {
        RsaPrivateKey::from_pkcs1_pem(pem).map_err(|e| e.to_string())
    } else {
        RsaPrivateKey::from_pkcs8_pem(pem).map_err(|e| e.to_string())
    }
}

/// `$ANDROID_USER_HOME/adbkey` or `~/.android/adbkey` (like adb).
pub fn adb_user_key_path() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("ANDROID_USER_HOME") {
        return Some(PathBuf::from(d).join("adbkey"));
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".android").join("adbkey"))
}

fn read_key(path: &Path) -> Option<RsaPrivateKey> {
    let pem = std::fs::read_to_string(path).ok()?;
    parse_private_key_pem(&pem).ok()
}

fn generate_key() -> Result<RsaPrivateKey, String> {
    RsaPrivateKey::new(&mut rsa::rand_core::OsRng, KEY_BITS).map_err(|e| e.to_string())
}

/// Writes a new key to `path` (0600, never overwrites).
fn write_new_key(path: &Path, key: &RsaPrivateKey) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let pem = key
        .to_pkcs8_pem(LineEnding::LF)
        .map_err(|e| e.to_string())?;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| e.to_string())?;
    f.write_all(pem.as_bytes()).map_err(|e| e.to_string())
}

/// The keys to try, in order. `~/.android/adbkey` (if present and readable) comes first and
/// is never written. Our own key is used if it exists; it is generated (once, into
/// `app_key`) only when there is no adb key. Without a path the generated key lives in memory.
/// Blocking (key generation takes ~1 s): call from `spawn_blocking`.
pub fn load_keys(
    adb_key: Option<&Path>,
    app_key: Option<&Path>,
) -> Result<Vec<RsaPrivateKey>, String> {
    let mut keys: Vec<RsaPrivateKey> = adb_key.and_then(read_key).into_iter().collect();
    if let Some(own) = app_key.and_then(read_key) {
        keys.push(own);
    }
    if keys.is_empty() {
        let k = generate_key()?;
        if let Some(p) = app_key {
            write_new_key(p, &k)?;
        }
        keys.push(k);
    }
    Ok(keys)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use rsa::traits::PrivateKeyParts;
    use std::sync::OnceLock;

    /// One 2048-bit key for all tests (generation is the slow part).
    pub(crate) fn test_key() -> RsaPrivateKey {
        static K: OnceLock<RsaPrivateKey> = OnceLock::new();
        K.get_or_init(|| generate_key().unwrap()).clone()
    }

    #[test]
    fn signature_verifies_with_public_key() {
        let k = test_key();
        let token: Vec<u8> = (0..20u8).collect();
        let sig = sign_token(&k, &token).unwrap();
        assert_eq!(sig.len(), 256);
        assert!(verify_token(&k.to_public_key(), &token, &sig));
        let mut other = token.clone();
        other[0] ^= 1;
        assert!(!verify_token(&k.to_public_key(), &other, &sig));
        assert!(sign_token(&k, &[0u8; 19]).is_err());
    }

    #[test]
    fn signature_is_pkcs1_v15_sha1_digestinfo() {
        // Raw RSA "decrypt" of the signature with the public exponent must give
        // 00 01 FF.. 00 <DigestInfo(SHA-1)> <token> — exactly what OpenSSL's RSA_sign produces.
        let k = test_key();
        let token = [0xA5u8; 20];
        let sig = BigUint::from_bytes_be(&sign_token(&k, &token).unwrap());
        let em = sig.modpow(k.e(), k.n()).to_bytes_be();
        // Leading 0x00 is dropped by to_bytes_be.
        assert_eq!(em.len(), 255);
        assert_eq!(em[0], 0x01);
        let tail = 1 + SHA1_DIGEST_INFO.len() + 20;
        assert!(em[1..em.len() - tail].iter().all(|&b| b == 0xFF));
        assert_eq!(em[em.len() - tail], 0x00);
        assert_eq!(&em[em.len() - 35..em.len() - 20], &SHA1_DIGEST_INFO);
        assert_eq!(&em[em.len() - 20..], &token);
    }

    #[test]
    fn n0inv_small_vectors() {
        for n0 in [1u32, 3, 0xffff_ffff, 0x1234_5679, 0x8000_0001] {
            let inv = n0inv(&BigUint::from(n0));
            assert_eq!(n0.wrapping_mul(inv), u32::MAX, "n0={n0:#x}"); // n0 * n0inv ≡ -1
        }
    }

    #[test]
    fn android_pubkey_layout_cross_checked_with_bigint() {
        let k = test_key();
        let pk = k.to_public_key();
        let b = android_pubkey_bytes(&pk).unwrap();
        assert_eq!(b.len(), 524);
        let word = |i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        assert_eq!(word(0), 64);
        // Independently: n0inv = (2^32 - n^-1) mod 2^32 via modular inverse with modpow
        // (2^32 has φ = 2^31, so n^-1 = n^(2^31 - 1) mod 2^32).
        let two32 = BigUint::from(1u64 << 32);
        let n_mod = pk.n() % &two32;
        let inv = n_mod.modpow(&BigUint::from((1u64 << 31) - 1), &two32);
        let expect_n0inv = (&two32 - inv) % &two32;
        assert_eq!(BigUint::from(word(1)), expect_n0inv);
        // n as 64 LE words.
        let n_bytes_le: Vec<u8> = b[8..8 + 256].to_vec();
        assert_eq!(&BigUint::from_bytes_le(&n_bytes_le), pk.n());
        // rr = 2^4096 mod n, computed differently: modpow(2, 4096, n).
        let rr = BigUint::from_bytes_le(&b[264..264 + 256]);
        assert_eq!(
            rr,
            BigUint::from(2u32).modpow(&BigUint::from(4096u32), pk.n())
        );
        assert_eq!(word(130), 65537);

        let payload = android_pubkey_payload(&pk, "pxlbldr@test").unwrap();
        assert_eq!(*payload.last().unwrap(), 0);
        let s = std::str::from_utf8(&payload[..payload.len() - 1]).unwrap();
        let (b64, comment) = s.split_once(' ').unwrap();
        assert_eq!(comment, "pxlbldr@test");
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(b64)
                .unwrap(),
            b
        );
        // Not a 2048-bit key ⇒ refused.
        let small = RsaPublicKey::new(BigUint::from(3233u32), BigUint::from(17u32)).unwrap();
        assert!(android_pubkey_bytes(&small).is_err());
    }

    #[test]
    fn pem_pkcs8_and_pkcs1() {
        use rsa::pkcs1::EncodeRsaPrivateKey;
        let k = test_key();
        let p8 = k.to_pkcs8_pem(LineEnding::LF).unwrap();
        assert!(p8.starts_with("-----BEGIN PRIVATE KEY-----"));
        assert_eq!(parse_private_key_pem(&p8).unwrap().n(), k.n());
        let p1 = k.to_pkcs1_pem(LineEnding::LF).unwrap();
        assert!(p1.starts_with("-----BEGIN RSA PRIVATE KEY-----"));
        assert_eq!(parse_private_key_pem(&p1).unwrap().d(), k.d());
        assert!(parse_private_key_pem("garbage").is_err());
    }

    #[test]
    fn load_keys_prefers_adb_key_and_generates_own_once() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let adb = dir.path().join("android/adbkey");
        let own = dir.path().join("app/pxlbldr-adbkey");
        // adb key present: used read-only, nothing generated.
        std::fs::create_dir_all(adb.parent().unwrap()).unwrap();
        let k = test_key();
        std::fs::write(&adb, k.to_pkcs8_pem(LineEnding::LF).unwrap().as_bytes()).unwrap();
        let before = std::fs::read(&adb).unwrap();
        let keys = load_keys(Some(&adb), Some(&own)).unwrap();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].n(), k.n());
        assert!(!own.exists());
        assert_eq!(std::fs::read(&adb).unwrap(), before);

        // No adb key: own key generated with 0600 and reused afterwards.
        let missing = dir.path().join("nope/adbkey");
        let keys = load_keys(Some(&missing), Some(&own)).unwrap();
        assert_eq!(keys.len(), 1);
        let mode = std::fs::metadata(&own).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let again = load_keys(Some(&missing), Some(&own)).unwrap();
        assert_eq!(again[0].n(), keys[0].n());
        // Both present: adb key first.
        let both = load_keys(Some(&adb), Some(&own)).unwrap();
        assert_eq!(both.len(), 2);
        assert_eq!(both[0].n(), k.n());
    }

    /// Known vector: our encoding of `~/.android/adbkey` must equal adb's own
    /// `~/.android/adbkey.pub` (base64 part). Read-only; skipped without an adb key.
    #[test]
    #[ignore]
    fn android_pubkey_matches_adb_pub_file() {
        let Some(p) = adb_user_key_path() else { return };
        let Some(k) = read_key(&p) else { return };
        let pubfile = std::fs::read_to_string(p.with_extension("pub")).unwrap();
        let theirs = pubfile.split_whitespace().next().unwrap();
        let ours = base64::engine::general_purpose::STANDARD
            .encode(android_pubkey_bytes(&k.to_public_key()).unwrap());
        assert_eq!(ours, theirs);
        println!("adbkey.pub matches our Android public key encoding");
    }
}
