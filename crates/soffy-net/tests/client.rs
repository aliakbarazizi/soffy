mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use soffy_core::vault::VaultStore;
use soffy_net::sync::{
    ClientSettings, FolderBackend, GoogleClient, GoogleClientSource, SyncBackend, SyncService,
    SyncState, check_client, clear_client, set_client,
};

use common::FakeAccount;

// Made up: no such clients exist at Google.
fn own() -> GoogleClient {
    GoogleClient {
        client_id: "222222222222-mine0mine0mine0.apps.googleusercontent.com".into(),
        client_secret: "GOCSPX-mine".into(),
    }
}

fn other() -> GoogleClient {
    GoogleClient {
        client_id: "333333333333-other0other0o.apps.googleusercontent.com".into(),
        client_secret: "GOCSPX-other".into(),
    }
}

// What a build would carry.
fn shipped() -> GoogleClient {
    GoogleClient {
        client_id: "444444444444-shipped0shipped.apps.googleusercontent.com".into(),
        client_secret: "GOCSPX-shipped".into(),
    }
}

async fn unlocked_store(dir: &std::path::Path) -> Arc<VaultStore> {
    let store = VaultStore::new(dir);
    store
        .create("correct horse battery staple", false)
        .await
        .unwrap();
    Arc::new(store)
}

/// An account whose client is whatever is in `settings` right now.
fn account_using(settings: &Arc<ClientSettings>) -> Arc<FakeAccount> {
    let settings = settings.clone();
    FakeAccount::new(move || {
        let entered = settings.current().map(|client| client.client_id);
        (settings.source(), entered)
    })
}

// ── Checking a Google client that was typed in ──────────────────────────────

#[test]
fn accepts_a_client_id_and_secret_ignoring_spaces_around_a_paste() {
    let own = own();
    let typed = check_client(
        &format!("  {}\n", own.client_id),
        &format!(" {} ", own.client_secret),
    );
    assert_eq!(typed.unwrap(), own);
}

#[test]
fn refuses_what_cannot_be_a_client() {
    let refusal = |id: &str, secret: &str| {
        let err = check_client(id, secret).unwrap_err();
        assert_eq!(err.code, "INVALID");
        err.message
    };
    let own = own();
    assert!(refusal("", "secret").contains("client ID"));
    assert!(refusal("someone@gmail.com", "secret").contains("googleusercontent"));
    refusal("https://evil.example/?x=.apps.googleusercontent.com", "s");
    assert!(refusal(&own.client_id, "").contains("secret"));
    assert!(refusal(&own.client_id, "two words").contains("secret"));
    assert!(refusal(&own.client_id, &"x".repeat(201)).contains("secret"));
}

#[test]
fn never_shows_the_secret_when_printed_for_debugging() {
    let printed = format!("{:?}", own());
    assert!(printed.contains("222222222222-mine0mine0mine0"));
    assert!(!printed.contains("GOCSPX"));
}

// ── Which Google client is used ─────────────────────────────────────────────

#[tokio::test]
async fn has_none_until_one_is_entered() {
    let dir = tempfile::tempdir().unwrap();
    let settings = ClientSettings::new(dir.path().join("google-client.json"));
    settings.load().await;
    assert_eq!(settings.source(), GoogleClientSource::None);
    assert_eq!(settings.current(), None);
}

#[tokio::test]
async fn uses_an_entered_client_and_has_none_again_after_it_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("google-client.json");
    let settings = ClientSettings::new(&file);
    settings.load().await;
    assert_eq!(settings.source(), GoogleClientSource::None);

    settings.set(own()).await.unwrap();
    assert_eq!(settings.source(), GoogleClientSource::Custom);
    assert_eq!(settings.current(), Some(own()));
    assert!(settings.is_current(&own()));
    assert!(!settings.is_current(&other()));

    settings.clear().await.unwrap();
    assert_eq!(settings.source(), GoogleClientSource::None);
    assert_eq!(settings.current(), None);
    assert!(!file.exists());
    settings.clear().await.unwrap(); // nothing there: not an error
}

#[tokio::test]
async fn remembers_an_entered_client_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("google-client.json");
    let first = ClientSettings::new(&file);
    first.load().await;
    first.set(own()).await.unwrap();

    // Every copy of the app reads this file: its shape is part of the contract.
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(
        saved,
        serde_json::json!({ "clientId": own().client_id, "clientSecret": own().client_secret })
    );

    let second = ClientSettings::new(&file);
    second.load().await;
    assert_eq!(second.source(), GoogleClientSource::Custom);
    assert_eq!(second.current(), Some(own()));
}

#[tokio::test]
async fn uses_the_client_of_the_build_until_the_person_enters_their_own() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("google-client.json");
    let settings = ClientSettings::new(&file).with_built_in(Some(shipped()));
    settings.load().await;
    assert_eq!(settings.source(), GoogleClientSource::Builtin);
    assert_eq!(settings.current(), Some(shipped()));
    assert!(!file.exists()); // what the build carries is never written down

    settings.set(own()).await.unwrap();
    assert_eq!(settings.source(), GoogleClientSource::Custom);
    assert_eq!(settings.current(), Some(own()));

    settings.clear().await.unwrap();
    assert_eq!(settings.source(), GoogleClientSource::Builtin);
    assert_eq!(settings.current(), Some(shipped()));
    assert!(!file.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn keeps_the_client_file_private_to_the_account() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("google-client.json");
    ClientSettings::new(&file).set(own()).await.unwrap();
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[tokio::test]
async fn ignores_a_damaged_settings_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("google-client.json");
    std::fs::write(&file, r#"{"clientId": "not a client""#).unwrap();
    let settings = ClientSettings::new(&file);
    settings.load().await;
    assert_eq!(settings.source(), GoogleClientSource::None);

    // Whole, but not a client either.
    std::fs::write(
        &file,
        r#"{"clientId": "not a client", "clientSecret": "s"}"#,
    )
    .unwrap();
    settings.load().await;
    assert_eq!(settings.source(), GoogleClientSource::None);
}

// ── Changing the Google client while signed in ──────────────────────────────

#[tokio::test]
async fn signs_this_pc_out_keeps_the_vault_and_reports_the_new_client() {
    let dirs = [
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    ];
    let store = unlocked_store(dirs[0].path()).await;
    let settings = Arc::new(ClientSettings::new(
        dirs[1].path().join("google-client.json"),
    ));
    settings.load().await;
    settings.set(own()).await.unwrap();

    let account = account_using(&settings);
    let service = SyncService::new(
        store.clone(),
        Arc::new(FolderBackend::new(dirs[2].path())),
        account.clone(),
        dirs[1].path().join("sync.json"),
    );
    service.init().await;

    let before = service.sign_in().await.unwrap();
    assert!(before.signed_in);
    assert_eq!(before.account.as_deref(), Some("someone@example.com"));
    assert_eq!(before.client, GoogleClientSource::Custom);
    assert_eq!(before.client_id, Some(own().client_id));
    assert_eq!(before.state, SyncState::Idle);
    assert!(before.last_sync_at.is_some());

    let after = service
        .change_client(|| settings.set(other()))
        .await
        .unwrap();
    assert!(after.configured);
    assert!(!after.signed_in);
    assert_eq!(after.account, None);
    assert_eq!(after.last_sync_at, None);
    assert_eq!(after.client, GoogleClientSource::Custom);
    assert_eq!(after.client_id, Some(other().client_id));
    assert_eq!(account.sign_outs.load(Ordering::SeqCst), 1);
    assert!(store.unlocked());

    // Not signed in any more: nothing is uploaded through the new client by accident.
    assert_eq!(service.sync_now(None).await.last_sync_at, None);

    let removed = service.change_client(|| settings.clear()).await.unwrap();
    assert!(!removed.configured);
    assert_eq!(removed.client, GoogleClientSource::None);
    assert_eq!(removed.client_id, None);

    service.dispose();
}

#[tokio::test]
async fn saving_the_same_client_again_signs_nobody_out() {
    let dirs = [
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    ];
    let store = unlocked_store(dirs[0].path()).await;
    let settings = Arc::new(ClientSettings::new(
        dirs[1].path().join("google-client.json"),
    ));
    let account = account_using(&settings);
    let service = SyncService::new(
        store,
        Arc::new(FolderBackend::new(dirs[2].path())),
        account.clone(),
        dirs[1].path().join("sync.json"),
    );
    service.init().await;
    let (id, secret) = (own().client_id, own().client_secret);

    // Nothing to forget yet.
    let nothing = clear_client(&service, &settings).await.unwrap();
    assert!(!nothing.configured);
    assert_eq!(account.sign_outs.load(Ordering::SeqCst), 0);

    // What was typed is checked before anything changes.
    let typo = set_client(&service, &settings, "someone@gmail.com", &secret).await;
    assert_eq!(typo.unwrap_err().code, "INVALID");
    assert_eq!(settings.source(), GoogleClientSource::None);

    let entered = set_client(&service, &settings, &id, &secret).await.unwrap();
    assert_eq!(entered.client_id.as_deref(), Some(id.as_str()));
    assert!(service.sign_in().await.unwrap().signed_in);
    let sign_outs = account.sign_outs.load(Ordering::SeqCst);

    let same = set_client(&service, &settings, &format!(" {id} "), &secret).await;
    assert!(same.unwrap().signed_in);
    assert_eq!(account.sign_outs.load(Ordering::SeqCst), sign_outs);

    let changed = set_client(&service, &settings, &other().client_id, "GOCSPX-other").await;
    let changed = changed.unwrap();
    assert!(!changed.signed_in);
    assert_eq!(changed.client_id, Some(other().client_id));

    let cleared = clear_client(&service, &settings).await.unwrap();
    assert!(!cleared.configured);
    assert_eq!(settings.current(), None);

    service.dispose();
}

#[tokio::test]
async fn going_back_to_the_client_of_the_build_signs_out_and_keeping_it_does_not() {
    let dirs = [
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    ];
    let store = unlocked_store(dirs[0].path()).await;
    let settings = Arc::new(
        ClientSettings::new(dirs[1].path().join("google-client.json"))
            .with_built_in(Some(shipped())),
    );
    settings.load().await;
    let account = account_using(&settings);
    let service = SyncService::new(
        store,
        Arc::new(FolderBackend::new(dirs[2].path())),
        account.clone(),
        dirs[1].path().join("sync.json"),
    );
    service.init().await;

    // Nothing to enter first: the build's client is there.
    let before = service.sign_in().await.unwrap();
    assert!(before.configured && before.signed_in);
    assert_eq!(before.client, GoogleClientSource::Builtin);
    assert_eq!(before.client_id, Some(shipped().client_id));
    let sign_outs = account.sign_outs.load(Ordering::SeqCst);

    // Nothing of the person's to forget, and the build's client typed in is
    // the one already in use.
    assert!(clear_client(&service, &settings).await.unwrap().signed_in);
    let (id, secret) = (shipped().client_id, shipped().client_secret);
    let same = set_client(&service, &settings, &id, &secret).await.unwrap();
    assert!(same.signed_in);
    assert_eq!(same.client, GoogleClientSource::Builtin);
    assert_eq!(account.sign_outs.load(Ordering::SeqCst), sign_outs);

    let (id, secret) = (own().client_id, own().client_secret);
    let own_client = set_client(&service, &settings, &id, &secret).await.unwrap();
    assert!(!own_client.signed_in);
    assert_eq!(own_client.client, GoogleClientSource::Custom);
    assert!(service.sign_in().await.unwrap().signed_in);

    // A sign-in made with their client is of no use to the build's.
    let back = clear_client(&service, &settings).await.unwrap();
    assert!(back.configured);
    assert!(!back.signed_in);
    assert_eq!(back.client, GoogleClientSource::Builtin);
    assert_eq!(back.client_id, Some(shipped().client_id));

    service.dispose();
}

// ── Deleting the copy in Google Drive ───────────────────────────────────────

#[tokio::test]
async fn removes_the_remote_copy_signs_out_and_leaves_the_vault_on_this_pc() {
    let dirs = [
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    ];
    let store = unlocked_store(dirs[0].path()).await;
    let drive = Arc::new(FolderBackend::new(dirs[2].path()));
    let account = FakeAccount::new(|| (GoogleClientSource::Custom, Some(own().client_id)));
    let service = SyncService::new(
        store.clone(),
        drive.clone(),
        account.clone(),
        dirs[1].path().join("sync.json"),
    );
    service.init().await;

    let early = service.delete_remote().await.unwrap_err();
    assert_eq!(early.code, "SIGNED_OUT");
    assert!(early.message.contains("Sign in"));

    service.sign_in().await.unwrap();
    assert!(drive.read().await.unwrap().is_some());

    let after = service.delete_remote().await.unwrap();
    assert_eq!(drive.read().await.unwrap(), None);
    assert!(!after.signed_in);
    assert_eq!(after.account, None);
    assert_eq!(after.last_sync_at, None);
    assert!(!account.signed_in.load(Ordering::SeqCst));
    assert!(store.unlocked());

    // Signed out: the copy is not put back behind the user's back.
    service.sync_now(None).await;
    assert_eq!(drive.read().await.unwrap(), None);

    service.dispose();
}
