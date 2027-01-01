//! Small secrets a computer keeps outside the vault: the vault key for "stay
//! unlocked on this device", and the Google sign-in. Both go to the OS
//! keychain, and nothing is read or written until the person opts in, so
//! nobody sees a keychain prompt they did not ask for. A phone has its own
//! ways for both (`keystore.rs`, `google.rs`).

use soffy_core::vault::KeyCache;
use soffy_net::sync::TokenStore;

/// One entry, named by what it holds.
pub struct Keychain {
    service: &'static str,
    account: &'static str,
}

impl Keychain {
    /// An entry of the app itself.
    pub const fn new(account: &'static str) -> Self {
        Self {
            service: "Soffy",
            account,
        }
    }

    /// The same entry for a trial run (`SOFFY_DATA_DIR`), under a name of its
    /// own: a trial vault has another key, and must not replace the real one.
    pub const fn trial(account: &'static str) -> Self {
        Self {
            service: "Soffy trial run",
            account,
        }
    }
}

impl Keychain {
    fn entry(&self) -> Result<keyring::Entry, String> {
        keyring::Entry::new(self.service, self.account).map_err(|err| err.to_string())
    }

    /// Answered without touching the keychain. Linux has one only where a
    /// desktop session provides the Secret Service.
    fn expected(&self) -> bool {
        !cfg!(target_os = "linux") || std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
    }

    fn read(&self) -> Result<Option<String>, String> {
        match self.entry()?.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(err.to_string()),
        }
    }

    fn write(&self, secret: &str) -> Result<(), String> {
        if !self.expected() {
            return Err("This device has no keychain to keep that safely.".into());
        }
        self.entry()?
            .set_password(secret)
            .map_err(|err| err.to_string())
    }

    fn remove(&self) -> Result<(), String> {
        match self.entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(err.to_string()),
        }
    }
}

impl KeyCache for Keychain {
    fn available(&self) -> bool {
        self.expected()
    }

    fn save(&self, payload: &str) -> Result<(), String> {
        self.write(payload)
    }

    fn load(&self) -> Result<Option<String>, String> {
        self.read()
    }

    fn clear(&self) -> Result<(), String> {
        self.remove()
    }
}

impl TokenStore for Keychain {
    fn load(&self) -> Result<Option<String>, String> {
        self.read()
    }

    fn save(&self, token: &str) -> Result<(), String> {
        self.write(token)
    }

    fn clear(&self) -> Result<(), String> {
        self.remove()
    }
}
