//! Google sign-in on Android: the account sheet of Google Play services,
//! reached through a plugin of the app's own (`GoogleSignInPlugin.kt` in the
//! Android project). The plugin decides what a failure is called and how it
//! reads, since it is the one that knows; this side carries the question over
//! and the answer back.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::json;
use soffy_core::{AppError, Result};
use soffy_net::BoxFuture;
use soffy_net::sync::SystemSignIn;
use tauri::plugin::mobile::PluginInvokeError;
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use tauri::{Manager, Wry};

/// The package the plugin's class lives in, and its name there.
const PACKAGE: &str = "app.soffy";
const CLASS: &str = "GoogleSignInPlugin";

pub struct PlayServices(PluginHandle<Wry>);

/// Loads the Kotlin half and keeps the way to it as app state, for `setup`
/// to hand to the services.
pub fn plugin() -> TauriPlugin<Wry> {
    Builder::new("google-sign-in")
        .setup(|app, api| {
            let handle = api.register_android_plugin(PACKAGE, CLASS)?;
            app.manage(Arc::new(PlayServices(handle)));
            Ok(())
        })
        .build()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Authorized {
    access_token: String,
}

fn failure(err: PluginInvokeError) -> AppError {
    match err {
        PluginInvokeError::InvokeRejected(refusal) => {
            // The codes the page and the sync service act on. Anything else
            // is a sign-in that did not work.
            let code = match refusal.code.as_deref() {
                Some("CANCELLED") => "CANCELLED",
                Some("SIGNED_OUT") => "SIGNED_OUT",
                Some("OFFLINE") => "OFFLINE",
                _ => "SIGN_IN",
            };
            let message = refusal.message;
            AppError::new(
                code,
                message.unwrap_or_else(|| "Google sign-in failed. Try again.".into()),
            )
        }
        other => AppError::new("SIGN_IN", format!("Google sign-in failed: {other}")),
    }
}

impl SystemSignIn for PlayServices {
    fn authorize(&self, ask: bool) -> BoxFuture<'_, Result<String>> {
        Box::pin(async move {
            self.0
                .run_mobile_plugin_async::<Authorized>("authorize", json!({ "ask": ask }))
                .await
                .map(|authorized| authorized.access_token)
                .map_err(failure)
        })
    }

    fn clear_token<'a>(&'a self, token: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            // Nothing hangs on the answer: the token runs out within the hour.
            let _ = self
                .0
                .run_mobile_plugin_async::<()>("clearToken", json!({ "token": token }))
                .await;
        })
    }
}
