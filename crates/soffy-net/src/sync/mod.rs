//! Sync of the encrypted vault file through the person's own Google Drive.

pub mod backend;
pub mod client;
pub mod google;
pub mod service;
pub mod system;

use soffy_core::Result;

pub use backend::{FolderBackend, RemoteFile, SyncBackend};
pub use client::{ClientSettings, GoogleClient, GoogleClientSource, check_client};
pub use google::{
    AccessTokens, DriveBackend, GoogleAccount, GoogleAuth, GoogleEndpoints, TokenStore,
};
pub use service::{
    SyncAccount, SyncOptions, SyncOutcome, SyncService, SyncState, SyncStatus, sync_once,
};
pub use system::{SystemAccount, SystemAuth, SystemSignIn};

/// Settings: use this Google client from now on. Saving the same values again
/// must not sign anyone out.
pub async fn set_client(
    service: &SyncService,
    settings: &ClientSettings,
    client_id: &str,
    client_secret: &str,
) -> Result<SyncStatus> {
    let client = check_client(client_id, client_secret)?;
    if settings.is_current(&client) {
        return Ok(service.status());
    }
    service.change_client(|| settings.set(client)).await
}

/// Settings: forget the entered Google client. The one the build carries is
/// used again; without one, sync is off until a new one is entered.
pub async fn clear_client(service: &SyncService, settings: &ClientSettings) -> Result<SyncStatus> {
    if settings.source() != GoogleClientSource::Custom {
        return Ok(service.status());
    }
    service.change_client(|| settings.clear()).await
}
