use aes::cipher::block_padding::Pkcs7;
use aes::cipher::{BlockModeDecrypt, KeyIvInit};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use russh::keys::ssh_key::LineEnding;
use russh::keys::{Algorithm, EcdsaCurve, HashAlg, PrivateKey, PublicKey, decode_secret_key};
use sha2::{Digest, Sha256};

use crate::error::{AppError, Result, invalid};
use crate::types::KeyAlgorithm;

// Not called here: depending on it switches on the older ciphers (SHA-1 key
// stretching, 3DES) that OpenSSL and ssh-keygen still write into encrypted
// PKCS#8 files, so those keys can be imported.
use pkcs5 as _;

/// `SHA256:...` as OpenSSH prints it, from a raw SSH public key blob.
pub fn fingerprint_of(public_blob: &[u8]) -> String {
    format!(
        "SHA256:{}",
        STANDARD_NO_PAD.encode(Sha256::digest(public_blob))
    )
}

pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyDetails {
    pub key_type: String,
    pub public_key: String,
    pub fingerprint: String,
}

fn looks_encrypted(private_key: &str) -> bool {
    private_key.contains("ENCRYPTED")
}

const LEGACY_ENCRYPTED: &str = "Proc-Type: 4,ENCRYPTED";

/// The key OpenSSL derives for its old PEM encryption: MD5 over passphrase
/// and salt, chained until there are enough bytes.
fn legacy_key(passphrase: &str, salt: &[u8], length: usize) -> Vec<u8> {
    let mut key: Vec<u8> = Vec::new();
    let mut block: Vec<u8> = Vec::new();
    while key.len() < length {
        let mut hash = md5::Context::new();
        hash.consume(&block);
        hash.consume(passphrase);
        hash.consume(salt);
        block = hash.finalize().0.to_vec();
        key.extend_from_slice(&block);
    }
    key.truncate(length);
    key
}

/// Turns an old-style encrypted PEM key (`DEK-Info:` header) into the same
/// key without encryption. None when the passphrase does not fit or the
/// file uses a cipher nobody writes any more.
fn decrypt_legacy_pem(pem: &str, passphrase: &str) -> Option<String> {
    let mut lines = pem.lines().map(str::trim);
    let begin = lines.find(|line| line.starts_with("-----BEGIN "))?;
    let mut cipher = None;
    let mut body = String::new();
    for line in lines {
        if line.starts_with("-----END ") {
            break;
        }
        match line.strip_prefix("DEK-Info:") {
            Some(info) => cipher = info.trim().split_once(','),
            None if !line.contains(':') => body.push_str(line),
            None => {}
        }
    }
    let (name, iv) = cipher?;
    let iv: Vec<u8> = (0..iv.len())
        .step_by(2)
        .map(|at| {
            iv.get(at..at + 2)
                .and_then(|byte| u8::from_str_radix(byte, 16).ok())
        })
        .collect::<Option<_>>()?;
    let mut data = STANDARD.decode(body).ok()?;
    let key = |length| legacy_key(passphrase, iv.get(..8).unwrap_or(&[]), length);

    macro_rules! decrypt {
        ($cipher:ty, $key_bytes:expr) => {
            cbc::Decryptor::<$cipher>::new_from_slices(&key($key_bytes), &iv)
                .ok()?
                .decrypt_padded::<Pkcs7>(&mut data)
                .ok()?
                .to_vec()
        };
    }
    let plain = match name.trim().to_uppercase().as_str() {
        "AES-128-CBC" => decrypt!(aes::Aes128, 16),
        "AES-192-CBC" => decrypt!(aes::Aes192, 24),
        "AES-256-CBC" => decrypt!(aes::Aes256, 32),
        "DES-EDE3-CBC" => decrypt!(des::TdesEde3, 24),
        _ => return None,
    };

    let label = begin
        .trim_start_matches("-----BEGIN ")
        .trim_end_matches('-');
    let encoded = STANDARD.encode(plain);
    let wrapped: Vec<&str> = (0..encoded.len())
        .step_by(64)
        .map(|at| &encoded[at..encoded.len().min(at + 64)])
        .collect();
    Some(format!(
        "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
        wrapped.join("\n")
    ))
}

/// Reads a private key in any of the forms people have lying around
/// (OpenSSH, PEM, PKCS#8, PuTTY), decrypting it when a passphrase is given.
pub fn parse_private_key(private_key: &str, passphrase: Option<&str>) -> Result<PrivateKey> {
    let passphrase = passphrase.filter(|p| !p.is_empty());
    if let (true, Some(passphrase)) = (private_key.contains(LEGACY_ENCRYPTED), passphrase) {
        // A wrong passphrase decrypts to noise, which is no key either.
        return decrypt_legacy_pem(private_key, passphrase)
            .and_then(|plain| decode_secret_key(&plain, None).ok())
            .ok_or_else(|| AppError::new("KEY_BAD_PASSPHRASE", "Wrong passphrase for this key."));
    }
    let err = match decode_secret_key(private_key, passphrase) {
        Ok(key) => return Ok(key),
        Err(err) => err,
    };

    let needs_passphrase = || {
        AppError::new(
            "KEY_NEEDS_PASSPHRASE",
            "This key is encrypted. Enter its passphrase.",
        )
    };
    if matches!(err, russh::keys::Error::KeyIsEncrypted) {
        return Err(needs_passphrase());
    }
    if passphrase.is_none() && looks_encrypted(private_key) {
        return Err(needs_passphrase());
    }
    if passphrase.is_some() {
        // The same key without the passphrase tells whether it was the
        // passphrase that did not fit or the key that is unusable.
        let encrypted = matches!(
            decode_secret_key(private_key, None),
            Err(russh::keys::Error::KeyIsEncrypted)
        ) || looks_encrypted(private_key);
        if encrypted {
            return Err(AppError::new(
                "KEY_BAD_PASSPHRASE",
                "Wrong passphrase for this key.",
            ));
        }
    }
    if PublicKey::from_openssh(private_key.trim()).is_ok() {
        return Err(invalid("That is a public key. Paste the private key."));
    }
    Err(invalid(format!("Not a usable private key ({err}).")))
}

/// Validates a private key and derives its public half.
pub fn inspect_private_key(private_key: &str, passphrase: Option<&str>) -> Result<KeyDetails> {
    let key = parse_private_key(private_key, passphrase)?;
    let public = key.public_key();
    Ok(KeyDetails {
        key_type: public.algorithm().as_str().to_owned(),
        public_key: public
            .to_openssh()
            .map_err(|err| invalid(format!("Not a usable private key ({err}).")))?,
        fingerprint: fingerprint(public),
    })
}

/// A new key pair as (private key in OpenSSH form, public key line). RSA
/// takes seconds: call it off the async runtime.
pub fn generate_key_pair(algorithm: KeyAlgorithm, comment: &str) -> Result<(String, String)> {
    let algorithm = match algorithm {
        KeyAlgorithm::Ed25519 => Algorithm::Ed25519,
        KeyAlgorithm::Ecdsa => Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP256,
        },
        // 4096 bits; the hash is chosen per signature, not stored in the key.
        KeyAlgorithm::Rsa => Algorithm::Rsa { hash: None },
    };
    let failed = |err: russh::keys::ssh_key::Error| {
        AppError::new("KEYGEN", format!("Could not generate the key: {err}"))
    };
    let mut key =
        PrivateKey::random(&mut russh::keys::key::safe_rng(), algorithm).map_err(failed)?;
    key.set_comment(comment);
    let private = key.to_openssh(LineEnding::LF).map_err(failed)?;
    let public = key.public_key().to_openssh().map_err(failed)?;
    Ok((private.to_string(), public))
}
