//! Sign-in and Drive on a device whose system signs in (a phone), against a
//! stand-in for that system and the stand-in for Google.

mod common;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use soffy_core::vault::VaultStore;
use soffy_core::vault::records::save_host;
use soffy_core::{AppError, Result};
use soffy_net::BoxFuture;
use soffy_net::sync::{
    ClientSettings, GoogleAccount, GoogleAuth, GoogleClientSource, GoogleEndpoints, SyncBackend,
    SyncService, SyncState, SystemAccount, SystemAuth, SystemSignIn,
};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use common::{Google, MemoryTokens, client, fake_google, host_input, labels, nowhere};

const MARKER: &str = "google-signed-in";

/// The phone's own Google sign-in. Like the real one it goes on handing out
/// the token it has until it is told to drop it.
struct Phone {
    google: Google,
    /// The person's consent, as Google has it.
    consent: AtomicBool,
    /// What the system answers instead of a token, while something is wrong.
    trouble: Mutex<Option<AppError>>,
    /// Hands out tokens Google does not accept.
    worthless: AtomicBool,
    cached: Mutex<Option<String>>,
    minted: AtomicUsize,
    asked: Mutex<Vec<bool>>,
    cleared: Mutex<Vec<String>>,
    /// Told, on each request for a token, how many there have been: lets a
    /// test change the world between two of them.
    on_ask: Mutex<Option<OnAsk>>,
}

type OnAsk = Box<dyn FnMut(usize) + Send>;

impl Phone {
    fn new(google: &Google) -> Arc<Self> {
        Arc::new(Self {
            google: google.clone(),
            consent: AtomicBool::new(false),
            trouble: Mutex::new(None),
            worthless: AtomicBool::new(false),
            cached: Mutex::new(None),
            minted: AtomicUsize::new(0),
            asked: Mutex::default(),
            cleared: Mutex::default(),
            on_ask: Mutex::default(),
        })
    }

    /// Every request for a token so far: true where the sheet was shown.
    fn asked(&self) -> Vec<bool> {
        self.asked.lock().unwrap().clone()
    }

    fn cleared(&self) -> Vec<String> {
        self.cleared.lock().unwrap().clone()
    }

    fn token(&self, ask: bool) -> Result<String> {
        let requests = {
            let mut asked = self.asked.lock().unwrap();
            asked.push(ask);
            asked.len()
        };
        if let Some(on_ask) = self.on_ask.lock().unwrap().as_mut() {
            on_ask(requests);
        }
        if let Some(trouble) = self.trouble.lock().unwrap().clone() {
            return Err(trouble);
        }
        if ask {
            self.consent.store(true, Ordering::SeqCst);
        } else if !self.consent.load(Ordering::SeqCst) {
            return Err(AppError::new(
                "SIGNED_OUT",
                "Google access has expired. Sign in again.",
            ));
        }
        let mut cached = self.cached.lock().unwrap();
        if let Some(token) = cached.as_ref() {
            return Ok(token.clone());
        }
        let token = format!("phone-{}", self.minted.fetch_add(1, Ordering::SeqCst) + 1);
        if !self.worthless.load(Ordering::SeqCst) {
            let mut google = self.google.lock().unwrap();
            google.valid_tokens.insert(token.clone());
        }
        *cached = Some(token.clone());
        Ok(token)
    }
}

impl SystemSignIn for Phone {
    fn authorize(&self, ask: bool) -> BoxFuture<'_, Result<String>> {
        Box::pin(async move { self.token(ask) })
    }

    fn clear_token<'a>(&'a self, token: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            self.cleared.lock().unwrap().push(token.to_owned());
            let mut cached = self.cached.lock().unwrap();
            if cached.as_deref() == Some(token) {
                *cached = None;
            }
        })
    }
}

struct Device {
    phone: Arc<Phone>,
    account: Arc<SystemAccount>,
    dir: TempDir,
}

impl Device {
    fn marker(&self) -> std::path::PathBuf {
        self.dir.path().join(MARKER)
    }
}

fn device(google: &Google, endpoints: &GoogleEndpoints) -> Device {
    let dir = tempfile::tempdir().unwrap();
    let phone = Phone::new(google);
    let auth =
        SystemAuth::new(phone.clone(), dir.path().join(MARKER)).with_endpoints(endpoints.clone());
    Device {
        phone,
        account: SystemAccount::new(auth),
        dir,
    }
}

async fn signed_in_device(google: &Google, endpoints: &GoogleEndpoints) -> Device {
    let device = device(google, endpoints);
    device.account.auth.sign_in().await.unwrap();
    device
}

// ── Signing in through the system ───────────────────────────────────────────

#[tokio::test]
async fn signs_in_on_the_systems_sheet_and_keeps_no_token() {
    let (google, endpoints) = fake_google().await;
    let device = device(&google, &endpoints);
    let auth = &device.account.auth;

    // Not signed in: the system is not even asked, so it shows nothing.
    assert!(!auth.signed_in().await);
    let err = auth.access_token().await.unwrap_err();
    assert_eq!(err.code, "SIGNED_OUT");
    assert_eq!(err.message, "Not signed in to Google.");
    assert!(device.phone.asked().is_empty());

    auth.sign_in().await.unwrap();
    assert_eq!(device.phone.asked(), [true]);
    assert!(auth.signed_in().await);
    // From here on nothing is shown.
    assert_eq!(auth.access_token().await.unwrap(), "phone-1");
    assert_eq!(device.phone.asked(), [true, false]);

    // What stays on the device says that it is signed in, and nothing else.
    let kept: Vec<_> = std::fs::read_dir(device.dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(kept, [device.marker()]);
    assert_eq!(std::fs::read(device.marker()).unwrap(), b"");

    // The app starts again: still signed in, and nobody was asked to find out.
    let again = SystemAuth::new(device.phone.clone(), device.marker());
    assert!(again.signed_in().await);
    assert_eq!(device.phone.asked(), [true, false]);
}

#[tokio::test]
async fn a_sheet_the_person_closed_signs_nobody_in() {
    let (google, endpoints) = fake_google().await;
    let device = device(&google, &endpoints);
    let auth = &device.account.auth;
    let closed = AppError::new("CANCELLED", "Google sign-in was cancelled.");
    *device.phone.trouble.lock().unwrap() = Some(closed.clone());

    assert_eq!(auth.sign_in().await.unwrap_err(), closed);
    assert!(!auth.signed_in().await);
    assert!(!device.marker().exists());
}

#[tokio::test]
async fn signing_out_forgets_this_device_and_withdraws_nothing_at_google() {
    let (google, endpoints) = fake_google().await;
    let device = signed_in_device(&google, &endpoints).await;
    let auth = &device.account.auth;
    assert_eq!(auth.access_token().await.unwrap(), "phone-1");

    auth.sign_out().await.unwrap();
    assert!(!auth.signed_in().await);
    assert!(!device.marker().exists());
    // The system lets go of the token it still had.
    assert_eq!(device.phone.cleared(), ["phone-1"]);
    // Consent stays: withdrawing it would sign every other device out too.
    assert!(device.phone.consent.load(Ordering::SeqCst));
    assert!(
        google.lock().unwrap().calls.is_empty(),
        "nothing goes to Google"
    );
    // Signed out all the same: consent alone does not hand out tokens.
    let asked = device.phone.asked().len();
    assert_eq!(auth.access_token().await.unwrap_err().code, "SIGNED_OUT");
    assert_eq!(device.phone.asked().len(), asked);

    // Signing in again goes through the sheet, where another account can be chosen.
    auth.sign_in().await.unwrap();
    assert_eq!(device.phone.asked()[asked..], [true]);
    auth.sign_out().await.unwrap(); // twice in a row is not an error
    auth.sign_out().await.unwrap();
}

#[tokio::test]
async fn signs_out_when_the_system_would_have_to_ask_again() {
    let (google, endpoints) = fake_google().await;
    let device = signed_in_device(&google, &endpoints).await;
    let auth = &device.account.auth;

    // The system is in trouble for a moment: no reason to forget the sign-in.
    let offline = AppError::new(
        "OFFLINE",
        "Cannot reach Google. Check the internet connection.",
    );
    *device.phone.trouble.lock().unwrap() = Some(offline.clone());
    assert_eq!(auth.access_token().await.unwrap_err(), offline);
    assert!(auth.signed_in().await);
    *device.phone.trouble.lock().unwrap() = None;

    // Access was removed in the Google account.
    device.phone.consent.store(false, Ordering::SeqCst);
    let err = auth.access_token().await.unwrap_err();
    assert_eq!(err.code, "SIGNED_OUT");
    assert_eq!(err.message, "Google access has expired. Sign in again.");
    assert!(!auth.signed_in().await);
    assert!(!device.marker().exists());
}

// ── Drive with the system's tokens ──────────────────────────────────────────

#[tokio::test]
async fn has_the_system_drop_a_token_that_stopped_working_and_tries_once_more() {
    let (google, endpoints) = fake_google().await;
    let device = signed_in_device(&google, &endpoints).await;
    let drive = &device.account.drive;
    drive.write("one", None, false).await.unwrap();
    assert!(device.phone.cleared().is_empty());

    google.lock().unwrap().valid_tokens.clear(); // expired on Google's side
    assert_eq!(drive.read().await.unwrap().unwrap().content, "one");
    // Without this the system would hand the same one out again.
    assert_eq!(device.phone.cleared(), ["phone-1"]);

    // A second token that fails is the end of it: Drive's answer is passed on.
    device.phone.worthless.store(true, Ordering::SeqCst);
    google.lock().unwrap().valid_tokens.clear();
    let asked = device.phone.asked().len();
    let err = drive.read().await.unwrap_err();
    assert_eq!(err.code, "DRIVE");
    assert!(
        err.message.starts_with("Google Drive answered 401."),
        "{}",
        err.message
    );
    assert_eq!(device.phone.asked().len(), asked + 2);
    assert_eq!(device.phone.cleared(), ["phone-1", "phone-2"]);
    // Drive refusing a token is not the person signing out.
    assert!(device.account.auth.signed_in().await);
}

#[tokio::test]
async fn sends_a_request_once_more_when_the_network_was_not_back_yet() {
    let (google, _) = fake_google().await;
    // Nothing listens there yet: the phone has just come back to the app.
    let port = {
        let free = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        free.local_addr().unwrap().port()
    };
    let endpoints = GoogleEndpoints {
        api: format!("http://127.0.0.1:{port}/drive/v3"),
        upload_api: format!("http://127.0.0.1:{port}/upload/drive/v3"),
        ..GoogleEndpoints::default()
    };
    let device = signed_in_device(&google, &endpoints).await;

    // Drive is back when the request is sent again: it starts to listen as
    // the token for the second try is asked for. Not after a set time, since
    // a refused connection is told at once on one system and only after
    // seconds on another.
    let (back, listening) = tokio::sync::oneshot::channel();
    let mut back = Some(back);
    *device.phone.on_ask.lock().unwrap() = Some(Box::new(move |requests| {
        // The sign-in, the first try, and now the second.
        if requests == 3 {
            let listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
            listener.set_nonblocking(true).unwrap();
            let _ = back.take().unwrap().send(listener);
        }
    }));

    let drive = tokio::spawn(async move {
        let listener = TcpListener::from_std(listening.await.unwrap()).unwrap();
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut asked = Vec::new();
        let mut buffer = [0u8; 4096];
        while !asked.windows(4).any(|window| window == b"\r\n\r\n") {
            let read = socket.read(&mut buffer).await.unwrap();
            asked.extend_from_slice(&buffer[..read]);
        }
        let body = r#"{"user":{"emailAddress":"someone@example.com"}}"#;
        let answer = format!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(answer.as_bytes()).await.unwrap();
        socket.shutdown().await.unwrap();
    });

    assert_eq!(
        device.account.drive.account().await.as_deref(),
        Some("someone@example.com")
    );
    drive.await.unwrap();
    // One token per try.
    assert_eq!(device.phone.asked(), [true, false, false]);
}

#[tokio::test]
async fn says_so_when_the_network_stays_away() {
    let (google, _) = fake_google().await;
    let address = nowhere().await;
    let endpoints = GoogleEndpoints {
        api: format!("{address}/drive/v3"),
        upload_api: format!("{address}/upload/drive/v3"),
        ..GoogleEndpoints::default()
    };
    let device = signed_in_device(&google, &endpoints).await;

    let err = device.account.drive.read().await.unwrap_err();
    assert_eq!(err.code, "OFFLINE");
    assert!(
        err.message
            .starts_with("Cannot reach Google Drive. Check the internet connection ("),
        "{}",
        err.message
    );
    // Twice, and no more.
    assert_eq!(device.phone.asked(), [true, false, false]);
    // Being offline is no reason to forget the sign-in.
    assert!(device.account.auth.signed_in().await);
}

// ── A phone and a computer syncing through Google Drive ─────────────────────

struct Synced {
    store: Arc<VaultStore>,
    service: Arc<SyncService>,
    _dirs: [TempDir; 2],
}

/// A computer: signed in through the browser, with a client of its own.
async fn computer(endpoints: &GoogleEndpoints) -> Synced {
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let store = Arc::new(VaultStore::new(dirs[0].path()));
    let clients = Arc::new(ClientSettings::new(
        dirs[1].path().join("google-client.json"),
    ));
    clients.set(client().unwrap()).await.unwrap();
    let entered = clients.clone();
    let auth = GoogleAuth::new(
        move || entered.current(),
        MemoryTokens::holding("refresh-1"),
        |_link: &str| Ok(()),
    )
    .with_endpoints(endpoints.clone());
    let account = GoogleAccount::new(clients, auth);
    let service = SyncService::new(
        store.clone(),
        account.drive.clone(),
        account,
        dirs[1].path().join("sync.json"),
    );
    Synced {
        store,
        service,
        _dirs: dirs,
    }
}

#[tokio::test]
async fn a_phone_restores_and_syncs_the_vault_a_computer_uploaded() {
    let (google, endpoints) = fake_google().await;
    let desk = computer(&endpoints).await;
    desk.store
        .create("first passphrase here", false)
        .await
        .unwrap();
    save_host(&desk.store, host_input("from-the-computer"))
        .await
        .unwrap();
    desk.service.init().await;
    assert_eq!(desk.service.sync_now(None).await.state, SyncState::Idle);

    let device = device(&google, &endpoints);
    let vault_dir = tempfile::tempdir().unwrap();
    let store = Arc::new(VaultStore::new(vault_dir.path()));
    let service = SyncService::new(
        store.clone(),
        device.account.drive.clone(),
        device.account.clone(),
        device.dir.path().join("sync.json"),
    );
    service.init().await;

    // Nothing to set up first: there is a way to sign in from the start.
    let before = service.status();
    assert!(before.configured);
    assert_eq!(before.client, GoogleClientSource::System);
    assert_eq!(before.client_id, None);
    assert!(!before.signed_in);

    let status = service.sign_in().await.unwrap();
    assert!(status.signed_in);
    assert_eq!(status.account.as_deref(), Some("someone@example.com"));
    service
        .restore("first passphrase here", false)
        .await
        .unwrap();
    assert_eq!(labels(&store), ["from-the-computer"]);

    save_host(&store, host_input("from-the-phone"))
        .await
        .unwrap();
    let synced = service.sync_now(None).await;
    assert_eq!(synced.state, SyncState::Idle, "{:?}", synced.error);
    desk.service.sync_now(None).await;
    assert_eq!(labels(&desk.store), ["from-the-computer", "from-the-phone"]);

    // Started again, the phone is still signed in.
    service.dispose();
    let service = SyncService::new(
        store.clone(),
        device.account.drive.clone(),
        device.account.clone(),
        device.dir.path().join("sync.json"),
    );
    service.init().await;
    assert!(service.status().signed_in);

    // Access removed in the Google account: the next round says so and the
    // phone is signed out. The computer's own sign-in is another matter.
    device.phone.consent.store(false, Ordering::SeqCst);
    let after = service.sync_now(None).await;
    assert!(!after.signed_in);
    assert_eq!(after.state, SyncState::Error);
    assert_eq!(
        after.error.as_deref(),
        Some("Google access has expired. Sign in again.")
    );
    assert!(!device.marker().exists());
    assert_eq!(desk.service.sync_now(None).await.state, SyncState::Idle);

    // Signing in again and deleting the copy signs the phone out and keeps its vault.
    assert!(service.sign_in().await.unwrap().signed_in);
    let gone = service.delete_remote().await.unwrap();
    assert!(!gone.signed_in);
    assert!(google.lock().unwrap().files.is_empty());
    assert!(!device.marker().exists());
    assert_eq!(labels(&store).len(), 2);

    service.dispose();
    desk.service.dispose();
}
