use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use tokio::sync::broadcast;

use super::crypto::{
    self, Envelope, KdfParams, Key, decode_key, derive_key, encode_key, new_kdf_params, open,
    parse_envelope, seal,
};
use super::merge::{decode, empty_vault, encode};
use crate::error::{AppError, Result, invalid, locked, wrong_passphrase};
use crate::types::{VaultData, VaultStatus};

/// Where the derived key is kept for "stay unlocked on this device" (the OS keychain).
pub trait KeyCache: Send + Sync {
    fn available(&self) -> bool;
    fn save(&self, payload: &str) -> std::result::Result<(), String>;
    fn load(&self) -> std::result::Result<Option<String>, String>;
    fn clear(&self) -> std::result::Result<(), String>;
}

pub struct NoKeyCache;

impl KeyCache for NoKeyCache {
    fn available(&self) -> bool {
        false
    }
    fn save(&self, _payload: &str) -> std::result::Result<(), String> {
        Ok(())
    }
    fn load(&self) -> std::result::Result<Option<String>, String> {
        Ok(None)
    }
    fn clear(&self) -> std::result::Result<(), String> {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeOrigin {
    Local,
    Sync,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaultEvent {
    Changed(ChangeOrigin),
    Unlocked,
    Locked,
}

#[derive(Serialize, Deserialize)]
struct CachedKey {
    salt: String,
    key: String,
}

struct Session {
    key: Key,
    kdf: KdfParams,
    data: VaultData,
}

pub const MIN_PASSPHRASE_LENGTH: usize = 8;

fn check_passphrase(passphrase: &str) -> Result<()> {
    if passphrase.chars().count() < MIN_PASSPHRASE_LENGTH {
        return Err(invalid(format!(
            "The master passphrase needs at least {MIN_PASSPHRASE_LENGTH} characters."
        )));
    }
    Ok(())
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// scrypt takes ~128 MiB and a few hundred ms: keep it off the async workers.
pub async fn derive(passphrase: &str, kdf: &KdfParams) -> Result<Key> {
    let (passphrase, kdf) = (zeroize::Zeroizing::new(passphrase.to_owned()), kdf.clone());
    tokio::task::spawn_blocking(move || derive_key(&passphrase, &kdf))
        .await
        .map_err(|_| AppError::new("BAD_VAULT", "Deriving the vault key failed."))?
}

/// The encrypted vault on disk plus, while unlocked, its decrypted contents in
/// memory. Announces `VaultEvent`s to whoever subscribed.
pub struct VaultStore {
    dir: PathBuf,
    key_cache: Arc<dyn KeyCache>,
    session: Mutex<Option<Session>>,
    /// Held across a change and its write, so two quick edits cannot
    /// interleave on disk.
    writing: tokio::sync::Mutex<()>,
    events: broadcast::Sender<VaultEvent>,
}

impl VaultStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self::with_key_cache(dir, Arc::new(NoKeyCache))
    }

    pub fn with_key_cache(dir: impl Into<PathBuf>, key_cache: Arc<dyn KeyCache>) -> Self {
        Self {
            dir: dir.into(),
            key_cache,
            session: Mutex::new(None),
            writing: tokio::sync::Mutex::new(()),
            events: broadcast::channel(64).0,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<VaultEvent> {
        self.events.subscribe()
    }

    fn emit(&self, event: VaultEvent) {
        let _ = self.events.send(event);
    }

    fn file(&self) -> PathBuf {
        self.dir.join("vault.json")
    }

    pub fn exists(&self) -> bool {
        self.file().exists()
    }

    pub fn unlocked(&self) -> bool {
        self.lock_session().is_some()
    }

    pub fn can_remember(&self) -> bool {
        self.key_cache.available()
    }

    pub fn status(&self) -> VaultStatus {
        VaultStatus {
            exists: self.exists(),
            unlocked: self.unlocked(),
            can_remember: self.can_remember(),
        }
    }

    fn lock_session(&self) -> MutexGuard<'_, Option<Session>> {
        // A panic while holding the lock leaves the data as it was: usable.
        self.session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Looks at the contents without copying them. Keep `look` short: it
    /// holds the lock.
    pub fn read<T>(&self, look: impl FnOnce(&VaultData) -> T) -> Result<T> {
        match self.lock_session().as_ref() {
            Some(session) => Ok(look(&session.data)),
            None => Err(locked()),
        }
    }

    /// A copy of the contents.
    pub fn data(&self) -> Result<VaultData> {
        self.read(VaultData::clone)
    }

    pub async fn create(&self, passphrase: &str, remember: bool) -> Result<()> {
        let _writing = self.writing.lock().await;
        if self.exists() {
            return Err(invalid("A vault already exists on this device."));
        }
        check_passphrase(passphrase)?;
        let kdf = new_kdf_params();
        let key = derive(passphrase, &kdf).await?;
        *self.lock_session() = Some(Session {
            key,
            kdf,
            data: empty_vault(),
        });
        self.persist(true).await?;
        self.remember(remember).await;
        self.emit(VaultEvent::Unlocked);
        Ok(())
    }

    pub async fn unlock(&self, passphrase: &str, remember: bool) -> Result<()> {
        let _writing = self.writing.lock().await;
        let env = self.read_envelope().await?;
        let key = derive(passphrase, &env.kdf).await?;
        let data = decode(&open(&key, &env)?)?;
        *self.lock_session() = Some(Session {
            key,
            kdf: env.kdf,
            data,
        });
        self.remember(remember).await;
        self.emit(VaultEvent::Unlocked);
        Ok(())
    }

    /// Opens the vault with the key kept in the OS keychain, if there is one.
    pub async fn try_auto_unlock(&self) -> bool {
        if !self.exists() || !self.key_cache.available() {
            return false;
        }
        let _writing = self.writing.lock().await;
        match self.auto_unlock().await {
            Some(session) => {
                *self.lock_session() = Some(session);
                self.emit(VaultEvent::Unlocked);
                true
            }
            None => false,
        }
    }

    async fn auto_unlock(&self) -> Option<Session> {
        let cached = self.cache(|cache| cache.load()).await.ok()??;
        let opened = async {
            let cached: CachedKey = serde_json::from_str(&cached).ok()?;
            let env = self.read_envelope().await.ok()?;
            if env.kdf.salt != cached.salt {
                return None;
            }
            let key = decode_key(&cached.key)?;
            let data = decode(&open(&key, &env).ok()?).ok()?;
            Some(Session {
                key,
                kdf: env.kdf,
                data,
            })
        }
        .await;
        if opened.is_none() {
            // A key that no longer opens the file is of no use to anyone.
            let _ = self.cache(|cache| cache.clear()).await;
        }
        opened
    }

    /// `forget` also drops the key kept in the OS keychain.
    pub async fn lock(&self, forget: bool) {
        // Waits for a write in progress.
        let _writing = self.writing.lock().await;
        *self.lock_session() = None;
        if forget {
            let _ = self.cache(|cache| cache.clear()).await;
        }
        self.emit(VaultEvent::Locked);
    }

    pub async fn verify_passphrase(&self, passphrase: &str) -> Result<()> {
        let kdf = self.with_session(|session| session.kdf.clone())?;
        let candidate = derive(passphrase, &kdf).await?;
        let same = self.with_session(|session| bool::from(candidate.ct_eq(&session.key)))?;
        if same {
            Ok(())
        } else {
            Err(wrong_passphrase())
        }
    }

    pub async fn change_passphrase(&self, current: &str, next: &str) -> Result<()> {
        self.verify_passphrase(current).await?;
        check_passphrase(next)?;
        let kdf = new_kdf_params();
        let key = derive(next, &kdf).await?;

        let _writing = self.writing.lock().await;
        let had_cache = self.has_cached_key().await;
        self.with_session_mut(|session| {
            session.key = key;
            session.kdf = kdf;
        })?;
        // A copy that the old passphrase still opens must not stay behind.
        self.persist(false).await?;
        self.remember(had_cache).await;
        self.emit(VaultEvent::Changed(ChangeOrigin::Local));
        Ok(())
    }

    /// Applies a change, writes it to disk, then announces it. A change that
    /// fails leaves the vault exactly as it was.
    pub async fn mutate<T>(
        &self,
        change: impl FnOnce(&mut VaultData, i64) -> Result<T>,
    ) -> Result<T> {
        let _writing = self.writing.lock().await;
        let result = {
            let mut guard = self.lock_session();
            let session = guard.as_mut().ok_or_else(locked)?;
            let mut draft = session.data.clone();
            let result = change(&mut draft, now_ms())?;
            session.data = draft;
            result
        };
        self.persist(true).await?;
        self.emit(VaultEvent::Changed(ChangeOrigin::Local));
        Ok(result)
    }

    /// Used by sync: swap in merged contents, optionally under another key.
    pub async fn replace(&self, data: VaultData, rekey: Option<(Key, KdfParams)>) -> Result<()> {
        let _writing = self.writing.lock().await;
        let rekeyed = rekey.is_some();
        let had_cache = rekeyed && self.has_cached_key().await;
        self.with_session_mut(|session| {
            session.data = data;
            if let Some((key, kdf)) = rekey {
                session.key = key;
                session.kdf = kdf;
            }
        })?;
        if rekeyed {
            self.remember(had_cache).await;
        }
        self.persist(!rekeyed).await?;
        self.emit(VaultEvent::Changed(ChangeOrigin::Sync));
        Ok(())
    }

    /// Decrypts a vault file that came from elsewhere with the current key.
    pub fn try_open(&self, env: &Envelope) -> Result<Option<VaultData>> {
        self.with_session(|session| {
            if env.kdf.salt != session.kdf.salt {
                return None;
            }
            decode(&open(&session.key, env).ok()?).ok()
        })
    }

    /// A freshly sealed copy of the current contents, ready to upload.
    pub fn sealed(&self) -> Result<String> {
        self.with_session(|session| {
            seal(&session.key, &session.kdf, &encode(&session.data))
                .map(|env| crypto::serialize(&env))
        })?
    }

    /// First run on another device: install a vault file fetched from the sync backend.
    pub async fn adopt(&self, envelope_text: &str, passphrase: &str, remember: bool) -> Result<()> {
        let _writing = self.writing.lock().await;
        if self.exists() {
            return Err(invalid("A vault already exists on this device."));
        }
        let env = parse_envelope(envelope_text)?;
        let key = derive(passphrase, &env.kdf).await?;
        let data = decode(&open(&key, &env)?)?;
        *self.lock_session() = Some(Session {
            key,
            kdf: env.kdf,
            data,
        });
        self.persist(true).await?;
        self.remember(remember).await;
        self.emit(VaultEvent::Unlocked);
        Ok(())
    }

    fn with_session<T>(&self, look: impl FnOnce(&Session) -> T) -> Result<T> {
        self.lock_session().as_ref().map(look).ok_or_else(locked)
    }

    fn with_session_mut<T>(&self, change: impl FnOnce(&mut Session) -> T) -> Result<T> {
        self.lock_session().as_mut().map(change).ok_or_else(locked)
    }

    async fn read_envelope(&self) -> Result<Envelope> {
        let text = tokio::fs::read_to_string(self.file())
            .await
            .map_err(|_| AppError::new("NO_VAULT", "There is no vault on this device yet."))?;
        parse_envelope(&text)
    }

    /// Keychain calls can block (macOS may ask the person first).
    async fn cache<T: Send + 'static>(
        &self,
        call: impl FnOnce(&dyn KeyCache) -> std::result::Result<T, String> + Send + 'static,
    ) -> std::result::Result<T, String> {
        let cache = self.key_cache.clone();
        tokio::task::spawn_blocking(move || call(cache.as_ref()))
            .await
            .map_err(|err| err.to_string())?
    }

    async fn has_cached_key(&self) -> bool {
        matches!(self.cache(|cache| cache.load()).await, Ok(Some(_)))
    }

    /// Best effort: the vault is open either way, it just may ask again next start.
    async fn remember(&self, on: bool) {
        if !self.key_cache.available() {
            return;
        }
        let payload = if on {
            self.with_session(|session| {
                serde_json::to_string(&CachedKey {
                    salt: session.kdf.salt.clone(),
                    key: encode_key(&session.key),
                })
                .ok()
            })
            .ok()
            .flatten()
        } else {
            None
        };
        let saved = match payload {
            Some(payload) => self.cache(move |cache| cache.save(&payload)).await,
            None => Err(String::new()),
        };
        if saved.is_err() {
            let _ = self.cache(|cache| cache.clear()).await;
        }
    }

    /// `keep_previous`: leave the file being replaced next to the new one as
    /// vault.json.bak. Callers hold `writing`.
    async fn persist(&self, keep_previous: bool) -> Result<()> {
        let text = self.sealed()?;
        let (dir, file) = (self.dir.clone(), self.file());
        tokio::task::spawn_blocking(move || write_atomic(&dir, &file, &text, keep_previous))
            .await
            .map_err(|err| err.to_string())
            .and_then(|written| written.map_err(|err| err.to_string()))
            .map_err(|err| AppError::new("IO", format!("Could not save the vault: {err}")))
    }
}

fn write_atomic(dir: &Path, file: &Path, text: &str, keep_previous: bool) -> std::io::Result<()> {
    use std::io::Write;

    std::fs::create_dir_all(dir)?;
    let tmp = file.with_extension("json.tmp");
    let backup = file.with_extension("json.bak");

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut out = options.open(&tmp)?;
    out.write_all(text.as_bytes())?;
    out.sync_all()?;
    drop(out);

    if keep_previous && file.exists() {
        let _ = std::fs::copy(file, &backup);
    }
    std::fs::rename(&tmp, file)?;
    if !keep_previous {
        match std::fs::remove_file(&backup) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
    }
    Ok(())
}
