mod common;

use std::future::Future;
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use soffy_core::vault::VaultStore;
use soffy_core::vault::records::save_host;
use soffy_net::sync::{
    ClientSettings, DriveBackend, GoogleAccount, GoogleAuth, GoogleClient, GoogleEndpoints,
    SyncBackend, SyncService, SyncState,
};
use tempfile::TempDir;
use tokio::task::JoinHandle;
use url::Url;

use common::{
    CLIENT_ID, FakeFile, MemoryTokens, client, fake_google, get, host_input, labels, nowhere,
};

type Tab = Arc<Mutex<Option<JoinHandle<()>>>>;

/// Plays the browser: `visit` gets the sign-in link the app opened, in a tab
/// of its own. Wait for the tab with `closed`.
fn browser<Visit, Visiting>(
    visit: Visit,
) -> (
    impl Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    Tab,
)
where
    Visit: Fn(Url) -> Visiting + Send + Sync + 'static,
    Visiting: Future<Output = ()> + Send + 'static,
{
    let tab = Tab::default();
    let opened = tab.clone();
    let open = move |link: &str| {
        let visiting = visit(Url::parse(link).unwrap());
        *opened.lock().unwrap() = Some(tokio::spawn(visiting));
        Ok(())
    };
    (open, tab)
}

async fn closed(tab: Tab) {
    let visiting = tab.lock().unwrap().take().expect("the browser was opened");
    visiting.await.expect("the browser tab ran into trouble");
}

fn param(url: &Url, name: &str) -> String {
    let found = url.query_pairs().find(|(key, _)| key == name);
    found
        .unwrap_or_else(|| panic!("no {name} in the link"))
        .1
        .into_owned()
}

fn no_browser(_link: &str) -> Result<(), String> {
    Ok(())
}

fn signed_in_auth(endpoints: &GoogleEndpoints) -> (Arc<GoogleAuth>, Arc<MemoryTokens>) {
    let tokens = MemoryTokens::holding("refresh-1");
    let auth =
        GoogleAuth::new(client, tokens.clone(), no_browser).with_endpoints(endpoints.clone());
    (Arc::new(auth), tokens)
}

fn signed_in_drive(endpoints: &GoogleEndpoints) -> DriveBackend {
    DriveBackend::new(signed_in_auth(endpoints).0)
}

fn remote(content: &str, revision: &str) -> Option<soffy_net::sync::RemoteFile> {
    Some(soffy_net::sync::RemoteFile {
        content: content.to_owned(),
        revision: revision.to_owned(),
    })
}

// ── Google sign-in ──────────────────────────────────────────────────────────

#[tokio::test]
async fn only_lets_the_browser_tab_it_opened_finish_or_abort_the_sign_in() {
    let (google, endpoints) = fake_google().await;
    let tokens = MemoryTokens::empty();
    let strangers = Arc::new(Mutex::new(Vec::new()));
    let link = Arc::new(Mutex::new(None));

    let (open, tab) = browser({
        let (strangers, link) = (strangers.clone(), link.clone());
        move |asked: Url| {
            let (strangers, link) = (strangers.clone(), link.clone());
            async move {
                let back = param(&asked, "redirect_uri");
                let state = param(&asked, "state");
                // Another program on this machine finds the port and tries its luck.
                let attempts = [
                    "error=access_denied".to_owned(),
                    "code=someone-elses&state=guessed".to_owned(),
                    format!("state={state}"),
                    String::new(),
                ];
                for query in attempts {
                    let (status, _) = get(&format!("{back}/?{query}")).await;
                    strangers.lock().unwrap().push(status);
                }
                let (_, page) = get(&format!("{back}/?code=the-code&state={state}")).await;
                assert!(page.contains("Soffy is connected"));
                *link.lock().unwrap() = Some(asked);
            }
        }
    });
    let auth = GoogleAuth::new(client, tokens.clone(), open).with_endpoints(endpoints);
    auth.sign_in().await.unwrap();
    closed(tab).await;

    assert_eq!(*strangers.lock().unwrap(), [404, 404, 404, 404]);
    assert_eq!(tokens.value().as_deref(), Some("refresh-1"));
    let asked = link.lock().unwrap().clone().unwrap();
    assert_eq!(
        format!("{}{}", asked.origin().ascii_serialization(), asked.path()),
        "https://accounts.google.com/o/oauth2/v2/auth"
    );
    assert_eq!(
        param(&asked, "scope"),
        "https://www.googleapis.com/auth/drive.appdata"
    );
    assert_eq!(param(&asked, "response_type"), "code");
    assert_eq!(param(&asked, "access_type"), "offline");
    let redirect_uri = param(&asked, "redirect_uri");
    let port = redirect_uri.strip_prefix("http://127.0.0.1:").unwrap();
    assert!(!port.is_empty() && port.chars().all(|c| c.is_ascii_digit()));

    // The code is exchanged with the secret half of what the browser was sent.
    let google = google.lock().unwrap();
    assert_eq!(google.token_requests.len(), 1);
    let exchange = &google.token_requests[0];
    assert_eq!(exchange["code"], "the-code");
    assert_eq!(exchange["client_id"], CLIENT_ID);
    assert_eq!(exchange["redirect_uri"], redirect_uri);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(exchange["code_verifier"].as_bytes()));
    assert_eq!(param(&asked, "code_challenge"), challenge);
    assert_eq!(param(&asked, "code_challenge_method"), "S256");
}

#[tokio::test]
async fn reports_a_sign_in_the_user_declined() {
    let (_google, endpoints) = fake_google().await;
    let tokens = MemoryTokens::empty();
    let (open, tab) = browser(|asked: Url| async move {
        let back = param(&asked, "redirect_uri");
        let state = param(&asked, "state");
        get(&format!("{back}/?error=access_denied&state={state}")).await;
    });
    let auth = GoogleAuth::new(client, tokens.clone(), open).with_endpoints(endpoints);

    let err = auth.sign_in().await.unwrap_err();
    closed(tab).await;
    assert_eq!(err.message, "Google sign-in was declined.");
    assert_eq!(err.code, "SIGN_IN");
    assert_eq!(tokens.value(), None);
}

#[tokio::test]
async fn signing_out_forgets_this_pc_only_and_does_not_cancel_the_sign_in_at_google() {
    let (google, endpoints) = fake_google().await;
    let (auth, tokens) = signed_in_auth(&endpoints);
    auth.access_token().await.unwrap();
    let before = google.lock().unwrap().calls.len();

    auth.sign_out().await.unwrap();
    assert_eq!(tokens.value(), None);
    assert!(!auth.signed_in().await);
    // Nothing was sent to Google: revoking would sign every other PC out too.
    assert_eq!(google.lock().unwrap().calls.len(), before);
    assert_eq!(auth.access_token().await.unwrap_err().code, "SIGNED_OUT");

    // Another device's saved sign-in is as good as before.
    let (other, _) = signed_in_auth(&endpoints);
    assert!(other.access_token().await.unwrap().starts_with("access-"));
}

#[tokio::test]
async fn signs_out_when_google_no_longer_accepts_the_saved_sign_in() {
    let (google, endpoints) = fake_google().await;
    google.lock().unwrap().refresh_tokens.clear(); // access removed in the Google account
    let (auth, tokens) = signed_in_auth(&endpoints);

    let err = auth.access_token().await.unwrap_err();
    assert_eq!(err.code, "SIGNED_OUT");
    assert_eq!(err.message, "Google access has expired. Sign in again.");
    assert_eq!(tokens.value(), None);
}

#[tokio::test]
async fn signing_out_cancels_a_sign_in_that_is_still_waiting() {
    let (_google, endpoints) = fake_google().await;
    let tokens = MemoryTokens::empty();
    let (opened, mut browser_open) = tokio::sync::mpsc::unbounded_channel();
    let open = move |_link: &str| {
        opened.send(()).unwrap();
        Ok(()) // the tab is left alone: nobody ever answers
    };
    let auth = Arc::new(GoogleAuth::new(client, tokens.clone(), open).with_endpoints(endpoints));

    let waiting = tokio::spawn({
        let auth = auth.clone();
        async move { auth.sign_in().await }
    });
    browser_open.recv().await.unwrap();
    auth.sign_out().await.unwrap();

    let err = waiting.await.unwrap().unwrap_err();
    assert_eq!(err.code, "CANCELLED");
    assert_eq!(err.message, "Google sign-in was cancelled.");
    assert_eq!(tokens.value(), None);
}

#[tokio::test]
async fn says_which_half_is_wrong_when_google_turns_the_client_down() {
    let (_google, endpoints) = fake_google().await;
    let tokens = MemoryTokens::holding("refresh-1");
    let mistyped = || {
        Some(GoogleClient {
            client_id: CLIENT_ID.into(),
            client_secret: "not-the-secret".into(),
        })
    };
    let auth = GoogleAuth::new(mistyped, tokens.clone(), no_browser).with_endpoints(endpoints);

    let err = auth.access_token().await.unwrap_err();
    assert_eq!(err.code, "SIGN_IN");
    assert_eq!(
        err.message,
        "Google does not accept this client ID and secret. Check both in Settings."
    );
    // The sign-in itself may still be good once the client is put right.
    assert_eq!(tokens.value().as_deref(), Some("refresh-1"));
}

#[tokio::test]
async fn needs_a_google_client_before_it_talks_to_google() {
    let (google, endpoints) = fake_google().await;
    let tokens = MemoryTokens::holding("refresh-1");
    let auth = GoogleAuth::new(|| None, tokens, no_browser).with_endpoints(endpoints);

    assert_eq!(auth.sign_in().await.unwrap_err().code, "SYNC_OFF");
    let err = auth.access_token().await.unwrap_err();
    assert_eq!(err.code, "SYNC_OFF");
    assert_eq!(err.message, "Add a Google client ID in Settings first.");
    assert!(google.lock().unwrap().calls.is_empty());
}

#[tokio::test]
async fn says_so_when_google_cannot_be_reached() {
    let address = nowhere().await;
    let endpoints = GoogleEndpoints {
        token_url: format!("{address}/token"),
        api: format!("{address}/drive/v3"),
        upload_api: format!("{address}/upload/drive/v3"),
        ..GoogleEndpoints::default()
    };
    let (auth, tokens) = signed_in_auth(&endpoints);

    let err = auth.access_token().await.unwrap_err();
    assert_eq!(err.code, "OFFLINE");
    // The sentence, then the reason in a few words.
    assert!(
        err.message
            .starts_with("Cannot reach Google. Check the internet connection ("),
        "{}",
        err.message
    );
    assert!(!err.message.contains("http"), "{}", err.message);
    // Being offline is no reason to forget the sign-in.
    assert_eq!(tokens.value().as_deref(), Some("refresh-1"));
}

#[test]
fn talks_to_google_itself_unless_told_otherwise() {
    let endpoints = GoogleEndpoints::default();
    assert_eq!(
        endpoints.auth_url,
        "https://accounts.google.com/o/oauth2/v2/auth"
    );
    assert_eq!(endpoints.token_url, "https://oauth2.googleapis.com/token");
    assert_eq!(endpoints.api, "https://www.googleapis.com/drive/v3");
    assert_eq!(
        endpoints.upload_api,
        "https://www.googleapis.com/upload/drive/v3"
    );
}

// ── The vault file in Google Drive ──────────────────────────────────────────

#[tokio::test]
async fn creates_reads_and_updates_the_file_and_refuses_a_stale_update() {
    let (google, endpoints) = fake_google().await;
    let drive = signed_in_drive(&endpoints);
    assert_eq!(drive.read().await.unwrap(), None);

    let first = drive.write("one", None, false).await.unwrap();
    assert_eq!(drive.read().await.unwrap(), remote("one", &first));
    let again = drive.write("again", None, false).await.unwrap_err();
    assert_eq!(again.code, "CONFLICT");

    let second = drive.write("two", Some(&first), false).await.unwrap();
    assert_ne!(second, first);
    assert_eq!(drive.read().await.unwrap(), remote("two", &second));
    let late = drive.write("late", Some(&first), false).await.unwrap_err();
    assert_eq!(late.code, "CONFLICT");
    assert_eq!(google.lock().unwrap().files.len(), 1);
    assert_eq!(
        drive.account().await.as_deref(),
        Some("someone@example.com")
    );
}

#[tokio::test]
async fn a_fresh_write_leaves_no_earlier_version_in_drive() {
    let (google, endpoints) = fake_google().await;
    let drive = signed_in_drive(&endpoints);
    let first = drive
        .write("under the old passphrase", None, false)
        .await
        .unwrap();
    let second = drive
        .write("still the old passphrase", Some(&first), false)
        .await
        .unwrap();
    assert_eq!(google.lock().unwrap().kept_contents().len(), 2);

    let third = drive
        .write("under the new passphrase", Some(&second), true)
        .await
        .unwrap();
    assert_eq!(
        google.lock().unwrap().kept_contents(),
        ["under the new passphrase"]
    );
    assert_eq!(
        drive.read().await.unwrap(),
        remote("under the new passphrase", &third)
    );
    let stale = drive.write("x", Some(&second), true).await.unwrap_err();
    assert_eq!(stale.code, "CONFLICT");
}

#[tokio::test]
async fn settles_on_the_newest_file_when_two_pcs_each_made_one_and_removes_them_all() {
    let (google, endpoints) = fake_google().await;
    let drive = signed_in_drive(&endpoints);
    drive.write("from PC A", None, false).await.unwrap();
    {
        let mut google = google.lock().unwrap();
        google.files.insert(
            "file-x".into(),
            FakeFile {
                id: "file-x".into(),
                version: 1,
                content: "from PC B".into(),
                modified: 99,
            },
        );
        google
            .kept
            .insert("file-x".into(), vec!["from PC B".into()]);
    }

    assert_eq!(drive.read().await.unwrap().unwrap().content, "from PC B");
    drive.remove().await.unwrap();
    assert!(google.lock().unwrap().files.is_empty());
    assert_eq!(drive.read().await.unwrap(), None);
    drive.remove().await.unwrap(); // nothing there: not an error
}

#[tokio::test]
async fn refuses_a_file_far_too_large_to_be_a_vault() {
    let (google, endpoints) = fake_google().await;
    let drive = signed_in_drive(&endpoints);
    drive.write("x", None, false).await.unwrap();
    let huge = "x".repeat(33 * 1024 * 1024);
    google
        .lock()
        .unwrap()
        .files
        .get_mut("file-1")
        .unwrap()
        .content = huge;

    assert_eq!(drive.read().await.unwrap_err().code, "BAD_VAULT");
    // Its size was enough: it was never fetched.
    let fetches = |google: &common::Google| {
        google
            .lock()
            .unwrap()
            .count_calls("GET /drive/v3/files/file-1")
    };
    assert_eq!(fetches(&google), 0);

    // A size that is a lie does not get it in either.
    google.lock().unwrap().understates_sizes = true;
    assert_eq!(drive.read().await.unwrap_err().code, "BAD_VAULT");
    assert_eq!(fetches(&google), 1);
}

#[tokio::test]
async fn gets_a_new_access_token_once_when_the_old_one_stops_working() {
    let (google, endpoints) = fake_google().await;
    let drive = signed_in_drive(&endpoints);
    drive.write("one", None, false).await.unwrap();
    google.lock().unwrap().valid_tokens.clear(); // expired on Google's side
    assert_eq!(drive.read().await.unwrap().unwrap().content, "one");
    assert_eq!(google.lock().unwrap().token_requests.len(), 2);
}

#[tokio::test]
async fn passes_on_what_drive_says_when_it_refuses() {
    let (google, endpoints) = fake_google().await;
    let drive = signed_in_drive(&endpoints);
    let first = drive.write("one", None, false).await.unwrap();
    // Drive lists the file, then has none by that name to update.
    {
        let mut google = google.lock().unwrap();
        let file = google.files.remove("file-1").unwrap();
        google.files.insert("listed-but-gone".into(), file);
    }

    let err = drive.write("two", Some(&first), false).await.unwrap_err();
    assert_eq!(err.code, "DRIVE");
    assert_eq!(
        err.message,
        r#"Google Drive answered 404. {"error":"notFound"}"#
    );
}

// ── Two PCs syncing through Google Drive ────────────────────────────────────

struct Pc {
    store: Arc<VaultStore>,
    service: Arc<SyncService>,
    tokens: Arc<MemoryTokens>,
    _dirs: [TempDir; 2],
}

async fn pc(endpoints: &GoogleEndpoints) -> Pc {
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let store = Arc::new(VaultStore::new(dirs[0].path()));
    let tokens = MemoryTokens::holding("refresh-1");
    let clients = Arc::new(ClientSettings::new(
        dirs[1].path().join("google-client.json"),
    ));
    clients.set(client().unwrap()).await.unwrap();

    let entered = clients.clone();
    let auth = GoogleAuth::new(move || entered.current(), tokens.clone(), no_browser)
        .with_endpoints(endpoints.clone());
    let account = GoogleAccount::new(clients, auth);
    let service = SyncService::new(
        store.clone(),
        account.drive.clone(),
        account,
        dirs[1].path().join("sync.json"),
    );
    Pc {
        store,
        service,
        tokens,
        _dirs: dirs,
    }
}

#[tokio::test]
async fn restores_merges_follows_a_passphrase_change_and_leaves_no_old_copy_behind() {
    let (google, endpoints) = fake_google().await;
    let a = pc(&endpoints).await;
    let b = pc(&endpoints).await;

    a.store
        .create("first passphrase here", false)
        .await
        .unwrap();
    save_host(&a.store, host_input("from-a")).await.unwrap();
    a.service.init().await;
    let first = a.service.sync_now(None).await;
    assert_eq!(first.state, SyncState::Idle, "{:?}", first.error);
    assert_eq!(first.client_id.as_deref(), Some(CLIENT_ID));

    b.service.init().await;
    let wrong = b.service.restore("not the passphrase", false).await;
    assert_eq!(wrong.unwrap_err().code, "WRONG_PASSPHRASE");
    assert!(!b.store.exists());
    b.service
        .restore("first passphrase here", false)
        .await
        .unwrap();
    assert_eq!(labels(&b.store), ["from-a"]);

    save_host(&b.store, host_input("from-b")).await.unwrap();
    b.service.sync_now(None).await;
    a.service.sync_now(None).await;
    assert_eq!(labels(&a.store), ["from-a", "from-b"]);

    let old_copies = google.lock().unwrap().kept_contents();
    assert!(old_copies.len() > 1);

    a.service
        .change_passphrase("first passphrase here", "second passphrase here")
        .await
        .unwrap();
    assert_eq!(a.service.sync_now(None).await.state, SyncState::Idle);
    // Nothing Drive still holds was encrypted under the old passphrase.
    let now = google.lock().unwrap().kept_contents();
    assert_eq!(now.len(), 1);
    assert!(!old_copies.contains(&now[0]));

    save_host(&b.store, host_input("made-before-b-knew"))
        .await
        .unwrap();
    let asked = b.service.sync_now(None).await;
    assert_eq!(asked.state, SyncState::NeedsPassphrase);
    let guess = b.service.sync_now(Some("wrong again".into())).await;
    assert_eq!(guess.state, SyncState::NeedsPassphrase);
    assert_eq!(
        guess.error.as_deref(),
        Some("That passphrase does not open the copy in Google Drive.")
    );
    let right = b
        .service
        .sync_now(Some("second passphrase here".into()))
        .await;
    assert_eq!(right.state, SyncState::Idle, "{:?}", right.error);
    a.service.sync_now(None).await;
    assert_eq!(labels(&a.store), ["from-a", "from-b", "made-before-b-knew"]);
    assert_eq!(labels(&b.store), labels(&a.store));
    b.store
        .verify_passphrase("second passphrase here")
        .await
        .unwrap();

    // B is switched off first: a PC that is still signed in puts its own copy
    // back the next time it syncs.
    b.service.dispose();
    b.service.sync_now(None).await;

    // Deleting the copy in Drive signs this PC out and keeps its vault.
    let after = a.service.delete_remote().await.unwrap();
    assert!(!after.signed_in);
    assert!(google.lock().unwrap().files.is_empty());
    assert_eq!(a.tokens.value(), None);
    assert_eq!(labels(&a.store).len(), 3);

    a.service.dispose();
}
