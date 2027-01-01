//! Vault file format.
//!
//! The master passphrase is stretched with scrypt into a 256-bit key, and the
//! vault JSON is sealed with AES-256-GCM under a fresh random nonce on every
//! save. The header (format, version, KDF settings, cipher) is authenticated
//! as additional data, so it cannot be altered without failing decryption.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

use crate::error::{AppError, Result, wrong_passphrase};

pub type Key = Zeroizing<Vec<u8>>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    pub name: String,
    #[serde(rename = "N")]
    pub n: u64,
    pub r: u64,
    pub p: u64,
    /// base64, 16 bytes
    pub salt: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub format: String,
    pub v: u32,
    pub kdf: KdfParams,
    pub cipher: String,
    pub nonce: String,
    pub ct: String,
    pub tag: String,
}

const FORMAT: &str = "soffy-vault";
const VERSION: u32 = 1;
const CIPHER: &str = "aes-256-gcm";

const KEY_BYTES: usize = 32;
const NONCE_BYTES: usize = 12;
const TAG_BYTES: usize = 16;
const SALT_BYTES: usize = 16;

// ~128 MiB and a few hundred ms per guess on current hardware.
const DEFAULT_N: u64 = 1 << 17;
const DEFAULT_R: u64 = 8;
const DEFAULT_P: u64 = 1;

// Bounds for files that come from the sync backend: a tampered header must
// not be able to make us allocate gigabytes or work for minutes. scrypt needs
// about 128 * N * r bytes, so N * r <= 2^21 caps it at 256 MiB (twice the
// default).
const MAX_N: u64 = 1 << 20;
const MIN_N: u64 = 1 << 14;
const MAX_N_TIMES_R: u64 = 1 << 21;
const MAX_P: u64 = 2;

fn bad_vault(message: &str) -> AppError {
    AppError::new("BAD_VAULT", message)
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).expect("the system random source is unavailable");
    bytes
}

pub fn new_kdf_params() -> KdfParams {
    KdfParams {
        name: "scrypt".into(),
        n: DEFAULT_N,
        r: DEFAULT_R,
        p: DEFAULT_P,
        salt: BASE64.encode(random_bytes::<SALT_BYTES>()),
    }
}

fn assert_sane_kdf(kdf: &KdfParams) -> Result<()> {
    let ok = kdf.name == "scrypt"
        && kdf.n.is_power_of_two()
        && (MIN_N..=MAX_N).contains(&kdf.n)
        && (1..=16).contains(&kdf.r)
        && kdf.n * kdf.r <= MAX_N_TIMES_R
        && (1..=MAX_P).contains(&kdf.p)
        && BASE64
            .decode(&kdf.salt)
            .is_ok_and(|salt| salt.len() >= SALT_BYTES);
    if ok {
        Ok(())
    } else {
        Err(bad_vault("The vault file has unsupported key settings."))
    }
}

/// Heavy on purpose (memory and time): call it off the async runtime.
pub fn derive_key(passphrase: &str, kdf: &KdfParams) -> Result<Key> {
    assert_sane_kdf(kdf)?;
    let salt = BASE64
        .decode(&kdf.salt)
        .map_err(|_| bad_vault("The vault file is damaged."))?;
    let params = scrypt::Params::new(kdf.n.trailing_zeros() as u8, kdf.r as u32, kdf.p as u32)
        .map_err(|_| bad_vault("The vault file has unsupported key settings."))?;
    // The same passphrase typed on two keyboards must give the same key.
    let normalized = Zeroizing::new(passphrase.nfkc().collect::<String>());
    let mut key = Zeroizing::new(vec![0u8; KEY_BYTES]);
    scrypt::scrypt(normalized.as_bytes(), &salt, &params, &mut key)
        .map_err(|_| bad_vault("The vault file has unsupported key settings."))?;
    Ok(key)
}

fn header(kdf: &KdfParams) -> Vec<u8> {
    // Field order is fixed here, not taken from the parsed file.
    serde_json::to_vec(&(
        FORMAT, VERSION, &kdf.name, kdf.n, kdf.r, kdf.p, &kdf.salt, CIPHER,
    ))
    .expect("a tuple of strings and numbers always serializes")
}

fn cipher(key: &[u8]) -> Result<Aes256Gcm> {
    Aes256Gcm::new_from_slice(key).map_err(|_| wrong_passphrase())
}

pub fn seal(key: &[u8], kdf: &KdfParams, plaintext: &[u8]) -> Result<Envelope> {
    let nonce = random_bytes::<NONCE_BYTES>();
    let aad = header(kdf);
    let mut sealed = cipher(key)?
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| bad_vault("The vault could not be encrypted."))?;
    let tag = sealed.split_off(sealed.len() - TAG_BYTES);
    Ok(Envelope {
        format: FORMAT.into(),
        v: VERSION,
        kdf: kdf.clone(),
        cipher: CIPHER.into(),
        nonce: BASE64.encode(nonce),
        ct: BASE64.encode(sealed),
        tag: BASE64.encode(tag),
    })
}

/// Fails with WRONG_PASSPHRASE when the key does not fit (or the file was altered).
pub fn open(key: &[u8], env: &Envelope) -> Result<Zeroizing<Vec<u8>>> {
    let damaged = || bad_vault("The vault file is damaged.");
    let nonce: [u8; NONCE_BYTES] = BASE64
        .decode(&env.nonce)
        .ok()
        .and_then(|n| n.try_into().ok())
        .ok_or_else(damaged)?;
    let tag = BASE64.decode(&env.tag).map_err(|_| damaged())?;
    if tag.len() != TAG_BYTES {
        return Err(damaged());
    }
    let mut sealed = BASE64.decode(&env.ct).map_err(|_| damaged())?;
    sealed.extend_from_slice(&tag);
    let aad = header(&env.kdf);
    cipher(key)?
        .decrypt(
            &Nonce::from(nonce),
            Payload {
                msg: &sealed,
                aad: &aad,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| wrong_passphrase())
}

pub fn parse_envelope(text: &str) -> Result<Envelope> {
    let raw: serde_json::Value =
        serde_json::from_str(text).map_err(|_| bad_vault("The vault file is not valid."))?;
    let env: Envelope = serde_json::from_value(raw)
        .ok()
        .filter(|env: &Envelope| env.format == FORMAT && env.v == VERSION && env.cipher == CIPHER)
        .ok_or_else(|| {
            bad_vault("The vault file is not a Soffy vault, or is from a newer version.")
        })?;
    assert_sane_kdf(&env.kdf)?;
    Ok(env)
}

pub fn serialize(env: &Envelope) -> String {
    serde_json::to_string(env).expect("an envelope always serializes")
}

pub fn encode_key(key: &[u8]) -> String {
    BASE64.encode(key)
}

pub fn decode_key(text: &str) -> Option<Key> {
    BASE64.decode(text).ok().map(Zeroizing::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Light settings so the unit tests stay fast; the store tests use the real ones.
    fn light_kdf() -> KdfParams {
        KdfParams {
            n: MIN_N,
            ..new_kdf_params()
        }
    }

    #[test]
    fn round_trips_and_rejects_the_wrong_key() {
        let kdf = light_kdf();
        let key = derive_key("correct horse", &kdf).unwrap();
        let envelope = seal(&key, &kdf, b"secret").unwrap();
        assert_eq!(open(&key, &envelope).unwrap().as_slice(), b"secret");

        let other = derive_key("wrong horse", &kdf).unwrap();
        assert_eq!(
            open(&other, &envelope).unwrap_err().code,
            "WRONG_PASSPHRASE"
        );
    }

    #[test]
    fn detects_tampering_with_the_ciphertext_or_the_header() {
        let kdf = light_kdf();
        let key = derive_key("correct horse", &kdf).unwrap();
        let envelope = seal(&key, &kdf, b"secret").unwrap();

        let mut flipped = BASE64.decode(&envelope.ct).unwrap();
        flipped[0] ^= 1;
        assert!(
            open(
                &key,
                &Envelope {
                    ct: BASE64.encode(flipped),
                    ..envelope.clone()
                }
            )
            .is_err()
        );
        let other_kdf = KdfParams { p: 2, ..kdf };
        assert!(
            open(
                &key,
                &Envelope {
                    kdf: other_kdf,
                    ..envelope
                }
            )
            .is_err()
        );
    }

    #[test]
    fn a_passphrase_opens_the_vault_however_it_was_typed() {
        let kdf = light_kdf();
        // "é" precomposed and as "e" + combining accent; a full-width "A".
        let composed = derive_key("caf\u{e9} A", &kdf).unwrap();
        let decomposed = derive_key("cafe\u{301} \u{ff21}", &kdf).unwrap();
        assert_eq!(composed, decomposed);
    }

    fn file(kdf: serde_json::Value) -> String {
        let mut base = serde_json::json!({
            "name": "scrypt", "N": 1 << 17, "r": 8, "p": 1, "salt": "AAAAAAAAAAAAAAAAAAAAAA=="
        });
        base.as_object_mut()
            .unwrap()
            .extend(kdf.as_object().unwrap().clone());
        serde_json::json!({
            "format": "soffy-vault", "v": 1, "cipher": "aes-256-gcm",
            "nonce": "", "ct": "", "tag": "", "kdf": base
        })
        .to_string()
    }

    #[test]
    fn refuses_key_settings_that_would_take_gigabytes_or_minutes() {
        use serde_json::json;
        assert!(parse_envelope(&file(json!({}))).is_ok()); // what this app writes
        assert!(parse_envelope(&file(json!({ "N": 1 << 18 }))).is_ok()); // twice the memory
        for heavy in [
            json!({ "N": 1u64 << 30 }),
            json!({ "N": 1 << 20, "r": 16 }),
            json!({ "N": 1 << 19 }),
            json!({ "p": 4 }),
            json!({ "N": 1 << 12 }),
            json!({ "N": 100_000 }),
            json!({ "name": "pbkdf2" }),
            json!({ "salt": "AAAA" }),
        ] {
            let err = parse_envelope(&file(heavy)).unwrap_err();
            assert!(err.message.contains("unsupported key settings"), "{err}");
        }
    }

    #[test]
    fn refuses_files_that_are_not_a_vault() {
        assert_eq!(parse_envelope("not json").unwrap_err().code, "BAD_VAULT");
        assert_eq!(parse_envelope("{}").unwrap_err().code, "BAD_VAULT");
        let newer = file(serde_json::json!({})).replace("\"v\":1", "\"v\":2");
        assert!(
            parse_envelope(&newer)
                .unwrap_err()
                .message
                .contains("newer version")
        );
    }

    /// A vault written by the first releases: the format on disk and in
    /// people's Google Drive must keep opening.
    #[test]
    fn opens_a_vault_written_by_the_first_release() {
        let text = include_str!("../../tests/fixtures/vault-v1.json");
        let env = parse_envelope(text).unwrap();
        let key = derive_key("correct horse", &env.kdf).unwrap();
        let plain = open(&key, &env).unwrap();
        let data: serde_json::Value = serde_json::from_slice(&plain).unwrap();
        assert_eq!(data["hosts"][0]["label"], "fixture host");
    }
}
