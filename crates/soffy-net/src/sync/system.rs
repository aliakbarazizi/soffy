//! Google sign-in done by the system the app runs on, instead of in a
//! browser. Android shows its own account sheet, names the app to Google by
//! its package and the certificate it was signed with, and hands out
//! short-lived access tokens itself: there is no client ID to enter and no
//! token of ours to keep.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use soffy_core::{AppError, Result};

use super::client::{GoogleClientSource, write_private};
use super::google::{AccessTokens, DriveBackend, GoogleEndpoints};
use super::service::SyncAccount;
use crate::BoxFuture;

/// What the system offers. The Android shell implements it.
pub trait SystemSignIn: Send + Sync {
    /// An access token for the app's Drive folder. With `ask` the system
    /// shows its account sheet; without, it fails with `SIGNED_OUT` where it
    /// would have to show one.
    fn authorize(&self, ask: bool) -> BoxFuture<'_, Result<String>>;

    /// Has the system drop a token it handed out and still remembers.
    fn clear_token<'a>(&'a self, token: &'a str) -> BoxFuture<'a, ()>;
}

pub struct SystemAuth {
    system: Arc<dyn SystemSignIn>,
    /// There while this device is signed in, and empty. The system cannot be
    /// asked instead: consent stays with the Google account when this device
    /// signs out, so it would go on handing out tokens.
    marker: PathBuf,
    endpoints: GoogleEndpoints,
    /// The token handed out last, for the system to drop at sign-out.
    last: Mutex<Option<String>>,
}

impl SystemAuth {
    pub fn new(system: Arc<dyn SystemSignIn>, marker: impl Into<PathBuf>) -> Self {
        Self {
            system,
            marker: marker.into(),
            endpoints: GoogleEndpoints::default(),
            last: Mutex::new(None),
        }
    }

    pub fn with_endpoints(mut self, endpoints: GoogleEndpoints) -> Self {
        self.endpoints = endpoints;
        self
    }

    fn last(&self) -> MutexGuard<'_, Option<String>> {
        self.last
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Answered from this device alone: nothing is shown, nobody is asked.
    pub async fn signed_in(&self) -> bool {
        tokio::fs::try_exists(&self.marker).await.unwrap_or(false)
    }

    pub async fn sign_in(&self) -> Result<()> {
        let token = self.system.authorize(true).await?;
        write_private(&self.marker, String::new())
            .await
            .map_err(|err| {
                AppError::new("IO", format!("Could not save the Google sign-in: {err}"))
            })?;
        *self.last() = Some(token);
        Ok(())
    }

    async fn forget(&self) -> std::io::Result<()> {
        match tokio::fs::remove_file(&self.marker).await {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        }
    }

    /// Forgets the sign-in on this device. Consent is not withdrawn at
    /// Google, as on a computer: that would sign every other device out too.
    pub async fn sign_out(&self) -> Result<()> {
        self.forget()
            .await
            .map_err(|err| AppError::new("IO", format!("Could not sign out: {err}")))?;
        let last = self.last().take();
        if let Some(token) = last {
            self.system.clear_token(&token).await;
        }
        Ok(())
    }

    pub async fn access_token(&self) -> Result<String> {
        if !self.signed_in().await {
            return Err(AppError::new("SIGNED_OUT", "Not signed in to Google."));
        }
        match self.system.authorize(false).await {
            Ok(token) => {
                *self.last() = Some(token.clone());
                Ok(token)
            }
            Err(err) => {
                // Access was removed in the Google account, or it ran out.
                if err.code == "SIGNED_OUT" {
                    let _ = self.forget().await;
                    *self.last() = None;
                }
                Err(err)
            }
        }
    }
}

impl AccessTokens for SystemAuth {
    fn access_token(&self) -> BoxFuture<'_, Result<String>> {
        Box::pin(SystemAuth::access_token(self))
    }

    fn discard<'a>(&'a self, token: &'a str) -> BoxFuture<'a, ()> {
        // The system keeps what it handed out: it has to let go of this one
        // before it fetches another.
        self.system.clear_token(token)
    }
}

/// The Google side as the sync service sees it, on a device whose system
/// signs in: the sign-in, and the Drive folder reached through it.
pub struct SystemAccount {
    pub auth: Arc<SystemAuth>,
    pub drive: Arc<DriveBackend>,
}

impl SystemAccount {
    pub fn new(auth: SystemAuth) -> Arc<Self> {
        let auth = Arc::new(auth);
        let drive = Arc::new(DriveBackend::with_tokens(auth.clone(), &auth.endpoints));
        Arc::new(Self { auth, drive })
    }
}

impl SyncAccount for SystemAccount {
    fn client(&self) -> (GoogleClientSource, Option<String>) {
        (GoogleClientSource::System, None)
    }

    fn signed_in(&self) -> BoxFuture<'_, bool> {
        Box::pin(self.auth.signed_in())
    }

    fn sign_in(&self) -> BoxFuture<'_, Result<()>> {
        Box::pin(self.auth.sign_in())
    }

    fn sign_out(&self) -> BoxFuture<'_, Result<()>> {
        Box::pin(self.auth.sign_out())
    }

    fn account(&self) -> BoxFuture<'_, Option<String>> {
        Box::pin(self.drive.account())
    }
}
