mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use soffy_core::types::{HostInput, SnippetInput};
use soffy_core::vault::VaultStore;
use soffy_core::vault::merge::canonical;
use soffy_core::vault::records::{delete_host, save_host, save_snippet};
use soffy_core::{AppError, Result};
use soffy_net::BoxFuture;
use soffy_net::sync::backend::conflict;
use soffy_net::sync::{
    FolderBackend, RemoteFile, SyncBackend, SyncOptions, SyncOutcome, SyncService, SyncState,
    sync_once,
};
use tempfile::TempDir;
use tokio::sync::Semaphore;

use common::{CLIENT_ID, FakeAccount, eventually, host_input, labels};

// The merge rules themselves are tested next to the vault, in soffy-core.

struct TwoPcs {
    a: Arc<VaultStore>,
    b: Arc<VaultStore>,
    drive: Arc<FolderBackend>,
    drive_dir: TempDir,
    _dirs: [TempDir; 2],
}

async fn sync(store: &VaultStore, backend: &dyn SyncBackend) -> SyncOutcome {
    sync_once(store, backend, &SyncOptions::default())
        .await
        .unwrap()
}

fn with_passphrase(passphrase: &str) -> SyncOptions {
    SyncOptions {
        remote_passphrase: Some(passphrase.into()),
        ..SyncOptions::default()
    }
}

async fn uploaded(drive: &FolderBackend) -> RemoteFile {
    drive.read().await.unwrap().expect("a copy in the drive")
}

async fn two_pcs() -> TwoPcs {
    let drive_dir = tempfile::tempdir().unwrap();
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let drive = Arc::new(FolderBackend::new(drive_dir.path()));

    let a = Arc::new(VaultStore::new(dirs[0].path()));
    a.create("correct horse", false).await.unwrap();
    let first = HostInput {
        password: Some(Some("pw-a".into())),
        ..host_input("from-a")
    };
    save_host(&a, first).await.unwrap();
    sync(&a, drive.as_ref()).await;

    // Second PC starts from the uploaded copy, like "restore from Google Drive".
    let b = Arc::new(VaultStore::new(dirs[1].path()));
    b.adopt(&uploaded(&drive).await.content, "correct horse", false)
        .await
        .unwrap();
    TwoPcs {
        a,
        b,
        drive,
        drive_dir,
        _dirs: dirs,
    }
}

// ── Sync between two PCs ────────────────────────────────────────────────────

#[tokio::test]
async fn uploads_only_ciphertext() {
    let pcs = two_pcs().await;
    let uploaded = std::fs::read_to_string(pcs.drive_dir.path().join("vault.json")).unwrap();
    assert!(!uploaded.contains("from-a"));
    assert!(!uploaded.contains("pw-a"));
}

#[tokio::test]
async fn carries_hosts_and_their_secrets_to_the_other_pc() {
    let pcs = two_pcs().await;
    let host = pcs.b.data().unwrap().hosts.remove(0);
    assert_eq!(host.label, "from-a");
    assert_eq!(host.password.as_deref(), Some("pw-a"));
}

#[tokio::test]
async fn merges_edits_made_on_both_pcs_while_apart() {
    let TwoPcs { a, b, drive, .. } = &two_pcs().await;
    save_host(a, host_input("added-on-a")).await.unwrap();
    let uptime = SnippetInput {
        label: "uptime".into(),
        command: "uptime".into(),
        ..SnippetInput::default()
    };
    save_snippet(b, uptime).await.unwrap();
    let first = b.data().unwrap().hosts[0].id.clone();
    delete_host(b, &first).await.unwrap();

    sync(a, drive.as_ref()).await;
    sync(b, drive.as_ref()).await;
    sync(a, drive.as_ref()).await;

    assert_eq!(labels(a), ["added-on-a"]);
    assert_eq!(a.data().unwrap().snippets.len(), 1);
    assert_eq!(canonical(&a.data().unwrap()), canonical(&b.data().unwrap()));
}

#[tokio::test]
async fn does_not_upload_again_when_nothing_changed() {
    let TwoPcs { a, drive, .. } = &two_pcs().await;
    let before = uploaded(drive).await.revision;
    sync(a, drive.as_ref()).await;
    assert_eq!(uploaded(drive).await.revision, before);
}

#[tokio::test]
async fn asks_for_the_other_passphrase_instead_of_guessing() {
    let TwoPcs { a, drive, .. } = &two_pcs().await;
    let dir = tempfile::tempdir().unwrap();
    let c = VaultStore::new(dir.path());
    c.create("a different one", false).await.unwrap();
    save_host(&c, host_input("from-c")).await.unwrap();

    assert_eq!(sync(&c, drive.as_ref()).await, SyncOutcome::NeedsPassphrase);
    let guess = sync_once(&c, drive.as_ref(), &with_passphrase("bad guess!")).await;
    assert_eq!(guess.unwrap_err().code, "WRONG_PASSPHRASE");
    let right = sync_once(&c, drive.as_ref(), &with_passphrase("correct horse")).await;
    assert_eq!(right.unwrap(), SyncOutcome::Ok);

    // Both vaults were combined and C now uses the shared passphrase.
    assert_eq!(labels(&c), ["from-a", "from-c"]);
    c.verify_passphrase("correct horse").await.unwrap();
    sync(a, drive.as_ref()).await;
    assert_eq!(a.data().unwrap().hosts.len(), 2);
}

#[tokio::test]
async fn pushes_a_passphrase_change_and_the_other_pc_follows_with_the_new_one() {
    let TwoPcs { a, b, drive, .. } = &two_pcs().await;
    a.change_passphrase("correct horse", "battery staple")
        .await
        .unwrap();
    let overwrite = SyncOptions {
        overwrite_unreadable: true,
        ..SyncOptions::default()
    };
    let pushed = sync_once(a, drive.as_ref(), &overwrite).await;
    assert_eq!(pushed.unwrap(), SyncOutcome::Ok);

    assert_eq!(sync(b, drive.as_ref()).await, SyncOutcome::NeedsPassphrase);
    let followed = sync_once(b, drive.as_ref(), &with_passphrase("battery staple")).await;
    assert_eq!(followed.unwrap(), SyncOutcome::Ok);
    b.verify_passphrase("battery staple").await.unwrap();
}

/// A drive where PC B slips in just before the first upload.
struct Racy {
    drive: Arc<FolderBackend>,
    b: Arc<VaultStore>,
    interfered: AtomicBool,
}

impl SyncBackend for Racy {
    fn read(&self) -> BoxFuture<'_, Result<Option<RemoteFile>>> {
        self.drive.read()
    }
    fn write<'a>(
        &'a self,
        content: &'a str,
        expected: Option<&'a str>,
        fresh: bool,
    ) -> BoxFuture<'a, Result<String>> {
        Box::pin(async move {
            if !self.interfered.swap(true, Ordering::SeqCst) {
                sync(&self.b, self.drive.as_ref()).await;
            }
            self.drive.write(content, expected, fresh).await
        })
    }
    fn remove(&self) -> BoxFuture<'_, Result<()>> {
        self.drive.remove()
    }
}

#[tokio::test]
async fn retries_when_another_pc_uploads_in_the_middle() {
    let TwoPcs { a, b, drive, .. } = &two_pcs().await;
    save_host(a, host_input("a-edit")).await.unwrap();
    save_host(b, host_input("b-edit")).await.unwrap();

    let racy = Racy {
        drive: drive.clone(),
        b: b.clone(),
        interfered: AtomicBool::new(false),
    };
    assert_eq!(sync(a, &racy).await, SyncOutcome::Ok);
    sync(b, drive.as_ref()).await;
    assert_eq!(labels(a), ["a-edit", "b-edit", "from-a"]);
    assert_eq!(canonical(&a.data().unwrap()), canonical(&b.data().unwrap()));
}

/// A drive that can be made slow, broken, or forever one step ahead, and
/// counts how often it is read.
struct Fickle {
    drive: Arc<FolderBackend>,
    reads: AtomicUsize,
    /// Every upload finds that somebody else got there first.
    always_ahead: AtomicBool,
    /// What reading fails with, if anything.
    broken: std::sync::Mutex<Option<AppError>>,
    /// When set, each read waits for a permit.
    gate: Option<Semaphore>,
}

impl Fickle {
    fn over(drive: &Arc<FolderBackend>, gate: Option<Semaphore>) -> Arc<Self> {
        Arc::new(Self {
            drive: drive.clone(),
            reads: AtomicUsize::new(0),
            always_ahead: AtomicBool::new(false),
            broken: std::sync::Mutex::new(None),
            gate,
        })
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }

    fn break_with(&self, err: Option<AppError>) {
        *self.broken.lock().unwrap() = err;
    }
}

impl SyncBackend for Fickle {
    fn read(&self) -> BoxFuture<'_, Result<Option<RemoteFile>>> {
        Box::pin(async move {
            self.reads.fetch_add(1, Ordering::SeqCst);
            if let Some(gate) = &self.gate {
                gate.acquire().await.unwrap().forget();
            }
            if let Some(err) = self.broken.lock().unwrap().clone() {
                return Err(err);
            }
            self.drive.read().await
        })
    }
    fn write<'a>(
        &'a self,
        content: &'a str,
        expected: Option<&'a str>,
        fresh: bool,
    ) -> BoxFuture<'a, Result<String>> {
        Box::pin(async move {
            if self.always_ahead.load(Ordering::SeqCst) {
                return Err(conflict());
            }
            self.drive.write(content, expected, fresh).await
        })
    }
    fn remove(&self) -> BoxFuture<'_, Result<()>> {
        self.drive.remove()
    }
}

#[tokio::test]
async fn gives_up_when_another_pc_keeps_getting_in_first() {
    let TwoPcs { a, drive, .. } = &two_pcs().await;
    save_host(a, host_input("a-edit")).await.unwrap();
    let fickle = Fickle::over(drive, None);
    fickle.always_ahead.store(true, Ordering::SeqCst);

    let err = sync_once(a, fickle.as_ref(), &SyncOptions::default())
        .await
        .unwrap_err();
    assert_eq!(err.code, "SYNC_BUSY");
    assert_eq!(
        err.message,
        "Another device keeps changing the vault. Try again in a moment."
    );
    assert_eq!(fickle.reads(), 4);
}

// ── The service that decides when to sync ───────────────────────────────────

struct Pc {
    store: Arc<VaultStore>,
    service: Arc<SyncService>,
    state_file: std::path::PathBuf,
    _dirs: [TempDir; 2],
}

/// A signed-in PC with an unlocked vault of its own, syncing through `backend`.
async fn pc(backend: Arc<dyn SyncBackend>) -> Pc {
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let store = Arc::new(VaultStore::new(dirs[0].path()));
    store.create("correct horse", false).await.unwrap();
    let state_file = dirs[1].path().join("sync.json");
    let service = SyncService::new(
        store.clone(),
        backend,
        FakeAccount::signed_in(),
        &state_file,
    );
    service.init().await;
    Pc {
        store,
        service,
        state_file,
        _dirs: dirs,
    }
}

#[tokio::test]
async fn tells_the_ui_in_the_words_it_already_knows() {
    let drive_dir = tempfile::tempdir().unwrap();
    let pc = pc(Arc::new(FolderBackend::new(drive_dir.path()))).await;

    let mut statuses = pc.service.subscribe();
    let status = pc.service.sync_now(None).await;
    let synced_at = status.last_sync_at.expect("a sync that worked");
    assert_eq!(
        serde_json::to_value(&status).unwrap(),
        serde_json::json!({
            "configured": true,
            "client": "custom",
            "clientId": CLIENT_ID,
            "signedIn": true,
            "account": null,
            "state": "idle",
            "lastSyncAt": synced_at,
            "error": null
        })
    );
    assert_eq!(
        serde_json::to_value(SyncState::NeedsPassphrase).unwrap(),
        "needs-passphrase"
    );

    // Whoever listens hears the round start and end.
    assert_eq!(statuses.recv().await.unwrap().state, SyncState::Syncing);
    assert_eq!(statuses.recv().await.unwrap(), status);
    pc.service.dispose();
}

#[tokio::test]
async fn keeps_what_it_knew_across_a_restart() {
    let drive_dir = tempfile::tempdir().unwrap();
    let drive = Arc::new(FolderBackend::new(drive_dir.path()));
    let pc = pc(drive.clone()).await;
    let before = pc.service.sign_in().await.unwrap();
    assert_eq!(before.account.as_deref(), Some("someone@example.com"));
    assert!(before.last_sync_at.is_some());
    pc.service.dispose();

    // The state file keeps this shape from one version to the next.
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&pc.state_file).unwrap()).unwrap();
    assert_eq!(
        saved,
        serde_json::json!({
            "lastSyncAt": before.last_sync_at,
            "account": "someone@example.com",
            "overwriteUnreadable": false
        })
    );

    let again = SyncService::new(
        pc.store.clone(),
        drive,
        FakeAccount::signed_in(),
        &pc.state_file,
    );
    again.init().await;
    assert_eq!(again.status(), before);
    again.dispose();
}

#[tokio::test]
async fn syncs_by_itself_after_an_edit_and_after_an_unlock() {
    let TwoPcs { a, drive, .. } = &two_pcs().await;
    let dir = tempfile::tempdir().unwrap();
    let service = SyncService::new(
        a.clone(),
        drive.clone(),
        FakeAccount::signed_in(),
        dir.path().join("sync.json"),
    );
    service.init().await;

    // An edit goes up once things have been quiet for a moment.
    let before = uploaded(drive).await.revision;
    save_host(a, host_input("edited-on-a")).await.unwrap();
    eventually("the edit is uploaded", || {
        service.status().last_sync_at.is_some()
    })
    .await;
    assert_ne!(uploaded(drive).await.revision, before);

    // Unlocking pulls in what another PC did meanwhile.
    a.lock(false).await;
    let other = tempfile::tempdir().unwrap();
    let b = VaultStore::new(other.path());
    b.adopt(&uploaded(drive).await.content, "correct horse", false)
        .await
        .unwrap();
    save_host(&b, host_input("made-on-b")).await.unwrap();
    sync(&b, drive.as_ref()).await;

    a.unlock("correct horse", false).await.unwrap();
    eventually("the other PC's host arrives", || {
        labels(a).contains(&"made-on-b".to_owned())
    })
    .await;
    service.dispose();
}

#[tokio::test]
async fn runs_one_round_at_a_time_and_one_more_for_whoever_asked_meanwhile() {
    let drive_dir = tempfile::tempdir().unwrap();
    let drive = Arc::new(FolderBackend::new(drive_dir.path()));
    let fickle = Fickle::over(&drive, Some(Semaphore::new(0)));
    let gate = fickle.gate.as_ref().unwrap();
    let pc = pc(fickle.clone()).await;

    let first = pc.service.sync_now(None);
    eventually("the first round is under way", || fickle.reads() == 1).await;
    assert_eq!(pc.service.status().state, SyncState::Syncing);
    // Three more requests while it runs come to one more round, not three.
    let others = [
        pc.service.sync_now(None),
        pc.service.sync_now(None),
        pc.service.sync_now(None),
    ];
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(fickle.reads(), 1);

    gate.add_permits(100);
    assert_eq!(first.await.state, SyncState::Idle);
    for other in others {
        assert_eq!(other.await.state, SyncState::Idle);
    }
    eventually("the follow-up round ran", || fickle.reads() == 2).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(fickle.reads(), 2);
    assert_eq!(pc.service.status().state, SyncState::Idle);
    pc.service.dispose();
}

#[tokio::test]
async fn shows_what_went_wrong_and_recovers_on_the_next_round() {
    let drive_dir = tempfile::tempdir().unwrap();
    let drive = Arc::new(FolderBackend::new(drive_dir.path()));
    let fickle = Fickle::over(&drive, None);
    let pc = pc(fickle.clone()).await;

    let offline = AppError::new(
        "OFFLINE",
        "Cannot reach Google Drive. Check the internet connection.",
    );
    fickle.break_with(Some(offline.clone()));
    let failed = pc.service.sync_now(None).await;
    assert_eq!(failed.state, SyncState::Error);
    assert_eq!(failed.error, Some(offline.message));
    assert_eq!(failed.last_sync_at, None);
    assert!(failed.signed_in);

    // The passphrase stays as it is while the other PCs cannot be heard.
    let refused = pc
        .service
        .change_passphrase("correct horse", "battery staple")
        .await
        .unwrap_err();
    assert_eq!(refused.code, "SYNC_FIRST");
    assert_eq!(
        refused.message,
        "Sync has to succeed before the passphrase can change \
         (Cannot reach Google Drive. Check the internet connection.)."
    );
    pc.store.verify_passphrase("correct horse").await.unwrap();
    let wrong = pc
        .service
        .change_passphrase("not the passphrase", "battery staple")
        .await;
    assert_eq!(wrong.unwrap_err().code, "WRONG_PASSPHRASE");

    fickle.break_with(None);
    let recovered = pc.service.sync_now(None).await;
    assert_eq!(recovered.state, SyncState::Idle);
    assert_eq!(recovered.error, None);
    assert!(recovered.last_sync_at.is_some());

    // Now it goes through, and the copy in the drive follows.
    pc.service
        .change_passphrase("correct horse", "battery staple")
        .await
        .unwrap();
    assert_eq!(pc.service.sync_now(None).await.state, SyncState::Idle);
    let other = tempfile::tempdir().unwrap();
    let restored = VaultStore::new(other.path());
    let copy = uploaded(&drive).await.content;
    let old = restored.adopt(&copy, "correct horse", false).await;
    assert_eq!(old.unwrap_err().code, "WRONG_PASSPHRASE");
    restored
        .adopt(&copy, "battery staple", false)
        .await
        .unwrap();
    pc.service.dispose();
}

#[tokio::test]
async fn notices_when_the_sign_in_is_gone() {
    let drive_dir = tempfile::tempdir().unwrap();
    let drive = Arc::new(FolderBackend::new(drive_dir.path()));
    let fickle = Fickle::over(&drive, None);
    let pc = pc(fickle.clone()).await;
    pc.service.sign_in().await.unwrap();

    fickle.break_with(Some(AppError::new(
        "SIGNED_OUT",
        "Google access has expired. Sign in again.",
    )));
    let status = pc.service.sync_now(None).await;
    assert!(!status.signed_in);
    assert_eq!(status.account, None);
    assert_eq!(status.state, SyncState::Error);
    assert_eq!(
        status.error.as_deref(),
        Some("Google access has expired. Sign in again.")
    );

    // Signed out: it stops trying until someone signs in again.
    let reads = fickle.reads();
    pc.service.sync_now(None).await;
    assert_eq!(fickle.reads(), reads);
    let restore = pc.service.restore("correct horse", false).await;
    assert_eq!(restore.unwrap_err().code, "SIGNED_OUT");
    pc.service.dispose();
}

#[tokio::test]
async fn restoring_needs_a_copy_to_restore() {
    let drive_dir = tempfile::tempdir().unwrap();
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let store = Arc::new(VaultStore::new(dirs[0].path()));
    let service = SyncService::new(
        store.clone(),
        Arc::new(FolderBackend::new(drive_dir.path())),
        FakeAccount::signed_in(),
        dirs[1].path().join("sync.json"),
    );
    service.init().await;

    let err = service.restore("correct horse", false).await.unwrap_err();
    assert_eq!(err.code, "NO_REMOTE");
    assert_eq!(
        err.message,
        "There is no Soffy vault in this Google account yet."
    );
    assert!(!store.exists());
    service.dispose();
}

#[tokio::test]
async fn syncs_when_the_window_comes_back_whichever_thread_says_so() {
    let drive_dir = tempfile::tempdir().unwrap();
    let drive = Arc::new(FolderBackend::new(drive_dir.path()));
    let fickle = Fickle::over(&drive, None);
    let pc = pc(fickle.clone()).await;
    let synced = || pc.service.status().last_sync_at;

    // Window events come from the UI thread, which tokio knows nothing about.
    let service = pc.service.clone();
    std::thread::spawn(move || service.on_focus())
        .join()
        .unwrap();
    eventually("a sync on focus", || synced().is_some()).await;
    assert_eq!(fickle.reads(), 1);

    let service = pc.service.clone();
    let minimize_and_restore = move || {
        service.set_minimized(true);
        service.set_minimized(false);
    };
    std::thread::spawn(minimize_and_restore).join().unwrap();
    eventually("a sync on restore", || fickle.reads() == 2).await;

    // Showing a window that was never minimized is no reason for another.
    pc.service.set_minimized(false);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(fickle.reads(), 2);
    pc.service.dispose();
}
