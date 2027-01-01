//! "Download & install" on Android: the APK that was downloaded goes to the
//! system's installer, through a plugin of the app's own
//! (`InstallerPlugin.kt` in the Android project). Android asks the person
//! before it installs anything.

use std::path::Path;
use std::sync::Arc;

use serde_json::json;
use tauri::plugin::mobile::PluginInvokeError;
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use tauri::{Manager, Wry};

/// The package the plugin's class lives in, and its name there.
const PACKAGE: &str = "app.soffy";
const CLASS: &str = "InstallerPlugin";

pub struct Installer(PluginHandle<Wry>);

/// Loads the Kotlin half and keeps the way to it as app state, for the shell
/// to open an installer with.
pub fn plugin() -> TauriPlugin<Wry> {
    Builder::new("installer")
        .setup(|app, api| {
            let handle = api.register_android_plugin(PACKAGE, CLASS)?;
            app.manage(Arc::new(Installer(handle)));
            Ok(())
        })
        .build()
}

impl Installer {
    pub fn open(&self, apk: &Path) -> Result<(), String> {
        self.0
            .run_mobile_plugin::<()>("open", json!({ "path": apk.to_string_lossy() }))
            .map_err(|err| match err {
                PluginInvokeError::InvokeRejected(refusal) => refusal
                    .message
                    .unwrap_or_else(|| "Android could not open the installer.".into()),
                other => other.to_string(),
            })
    }
}
