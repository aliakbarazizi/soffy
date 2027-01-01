//! "Stay unlocked on this device" on Android: what opens the vault is sealed
//! by a key of the Android Keystore, through a plugin of the app's own
//! (`KeystorePlugin.kt` in the Android project). This side carries the secret
//! over and back; where the seal cannot be opened any more, the vault asks
//! for its passphrase as it does without any of this.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::json;
use soffy_core::vault::KeyCache;
use tauri::plugin::mobile::PluginInvokeError;
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use tauri::{Manager, Wry};

/// The package the plugin's class lives in, and its name there.
const PACKAGE: &str = "app.soffy";
const CLASS: &str = "KeystorePlugin";

pub struct Keystore(PluginHandle<Wry>);

/// Loads the Kotlin half and keeps the way to it as app state, for `setup`
/// to hand to the services.
pub fn plugin() -> TauriPlugin<Wry> {
    Builder::new("keystore")
        .setup(|app, api| {
            let handle = api.register_android_plugin(PACKAGE, CLASS)?;
            app.manage(Arc::new(Keystore(handle)));
            Ok(())
        })
        .build()
}

#[derive(Deserialize)]
struct Kept {
    secret: Option<String>,
}

fn said(err: PluginInvokeError) -> String {
    match err {
        PluginInvokeError::InvokeRejected(refusal) => refusal
            .message
            .unwrap_or_else(|| "This device could not keep the vault key.".into()),
        other => other.to_string(),
    }
}

// Each call waits for the plugin's answer. The vault makes them off the
// threads the app runs on, as it does for a keychain that may ask first.
impl KeyCache for Keystore {
    fn available(&self) -> bool {
        true
    }

    fn save(&self, payload: &str) -> Result<(), String> {
        self.0
            .run_mobile_plugin::<()>("save", json!({ "secret": payload }))
            .map_err(said)
    }

    fn load(&self) -> Result<Option<String>, String> {
        self.0
            .run_mobile_plugin::<Kept>("load", json!({}))
            .map(|kept| kept.secret)
            .map_err(said)
    }

    fn clear(&self) -> Result<(), String> {
        self.0
            .run_mobile_plugin::<()>("clear", json!({}))
            .map_err(said)
    }
}
