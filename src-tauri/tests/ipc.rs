//! The contract with the page: every answer is `{ ok, value }` or
//! `{ ok, code, message }`, in the JSON the interface is written against.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use soffy_core::ssh::connect::BoxFuture;
use soffy_core::vault::NoKeyCache;
use soffy_core::{AppError, Result as AppResult};
use soffy_lib::ipc::{GoogleSignIn, Services, Setup};
use soffy_lib::platform::{Outgoing, Pick, Platform};
use soffy_net::sync::{SystemSignIn, TokenStore};

const PASSPHRASE: &str = "correct horse";

/// A system with no window: it notes what it was asked and answers from a script.
#[derive(Default)]
struct Standin {
    events: Mutex<Vec<(&'static str, Value)>>,
    picks: Mutex<Vec<PathBuf>>,
    opened: Mutex<Vec<String>>,
    clipboard: Mutex<String>,
    home: Mutex<Option<PathBuf>>,
    quit: Mutex<bool>,
    /// What the window's own buttons asked for, in order.
    window: Mutex<Vec<&'static str>>,
}

impl Platform for Standin {
    fn send(&self, message: Outgoing) {
        if let Outgoing::Event { channel, payload } = message {
            self.events.lock().unwrap().push((channel, payload));
        }
    }

    fn has_window(&self) -> bool {
        true
    }

    fn pick(&self, _what: Pick) -> BoxFuture<'_, Vec<PathBuf>> {
        let picked = self.picks.lock().unwrap().clone();
        Box::pin(async move { picked })
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        self.opened.lock().unwrap().push(url.to_owned());
        Ok(())
    }

    fn open_path(&self, path: &Path) -> Result<(), String> {
        self.opened.lock().unwrap().push(path.display().to_string());
        Ok(())
    }

    fn clipboard_read(&self) -> Result<String, String> {
        Ok(self.clipboard.lock().unwrap().clone())
    }

    fn clipboard_write(&self, text: &str) -> Result<(), String> {
        *self.clipboard.lock().unwrap() = text.to_owned();
        Ok(())
    }

    fn home_dir(&self) -> Option<PathBuf> {
        self.home.lock().unwrap().clone()
    }

    fn download_dir(&self) -> Option<PathBuf> {
        None
    }

    fn quit_soon(&self) {
        *self.quit.lock().unwrap() = true;
    }

    fn window_minimize(&self) {
        self.window.lock().unwrap().push("minimize");
    }

    fn window_toggle_maximize(&self) {
        self.window.lock().unwrap().push("toggle maximize");
    }

    fn window_close(&self) {
        self.window.lock().unwrap().push("close");
    }
}

struct NoTokens;

impl TokenStore for NoTokens {
    fn load(&self) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn save(&self, _token: &str) -> Result<(), String> {
        Err("no keychain here".into())
    }
    fn clear(&self) -> Result<(), String> {
        Ok(())
    }
}

/// A system that signs in to Google itself, as Android does. No Google is
/// behind this one: its account sheet only ever answers `refusal`.
struct Sheet {
    refusal: AppError,
}

impl SystemSignIn for Sheet {
    fn authorize(&self, _ask: bool) -> BoxFuture<'_, AppResult<String>> {
        Box::pin(async { Err(self.refusal.clone()) })
    }

    fn clear_token<'a>(&'a self, _token: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
}

struct App {
    dir: tempfile::TempDir,
    system: Arc<Standin>,
    services: Arc<Services>,
}

impl App {
    /// On a computer: Google sign-in goes through the browser.
    async fn start() -> Self {
        let google = GoogleSignIn::Browser {
            tokens: Arc::new(NoTokens),
            built_in: None,
        };
        Self::start_in(tempfile::tempdir().unwrap(), google).await
    }

    async fn start_in(dir: tempfile::TempDir, google: GoogleSignIn) -> Self {
        let system = Arc::new(Standin::default());
        let services = Services::start(Setup {
            platform: system.clone(),
            data_dir: dir.path().join("data"),
            version: "1.2.3".into(),
            key_cache: Arc::new(NoKeyCache),
            google,
            // Nothing listens there: the release check finds nothing, quietly.
            releases_api: Some("http://127.0.0.1:9/latest".into()),
        })
        .await;
        Self {
            dir,
            system,
            services,
        }
    }

    /// The value of a call that must succeed.
    async fn ok(&self, channel: &str, args: Value) -> Value {
        let mut answer = self
            .services
            .call(channel, args.as_array().unwrap().clone())
            .await;
        assert_eq!(answer["ok"], true, "{channel}: {answer}");
        answer["value"].take()
    }

    /// The code and message of a call that must fail.
    async fn err(&self, channel: &str, args: Value) -> (String, String) {
        let answer = self
            .services
            .call(channel, args.as_array().unwrap().clone())
            .await;
        assert_eq!(answer["ok"], false, "{channel}: {answer}");
        let text = |field: &str| answer[field].as_str().unwrap().to_owned();
        (text("code"), text("message"))
    }

    async fn event(&self, channel: &str) -> Value {
        for _ in 0..200 {
            let found = {
                let mut events = self.system.events.lock().unwrap();
                let at = events.iter().position(|(name, _)| *name == channel);
                at.map(|at| events.remove(at).1)
            };
            if let Some(payload) = found {
                return payload;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no {channel} event");
    }
}

/// What the host editor sends.
fn host_form() -> Value {
    json!({
        "label": "web",
        "address": "example.test",
        "port": 22,
        "username": "deploy",
        "auth": "password",
        "password": "hunter2!",
        "keyId": null,
        "groupId": null,
        "tags": ["prod"],
        "color": null,
        "jumpHostId": null,
        "startupCommand": "",
        "keepAliveSeconds": 0,
        "connectTimeoutSeconds": 20,
        "agentForwarding": false,
        "env": [],
        "terminalFontSize": null,
        "notes": ""
    })
}

#[tokio::test]
async fn creates_locks_and_unlocks_a_vault() {
    let app = App::start().await;
    assert_eq!(
        app.ok("vault:status", json!([])).await,
        json!({ "exists": false, "unlocked": false, "canRemember": false })
    );
    assert_eq!(app.err("vault:snapshot", json!([])).await.0, "LOCKED");
    assert_eq!(
        app.err("vault:create", json!([])).await,
        ("INVALID".into(), "Passphrase is missing.".into())
    );

    assert_eq!(
        app.ok("vault:create", json!([PASSPHRASE, false])).await,
        Value::Null
    );
    let empty = json!({
        "hosts": [], "groups": [], "keys": [], "forwards": [], "snippets": [], "knownHosts": []
    });
    assert_eq!(app.event("vault:changed").await, empty);
    assert_eq!(app.ok("vault:snapshot", json!([])).await, empty);
    assert!(app.dir.path().join("data/vault.json").exists());

    app.ok("vault:lock", json!([])).await;
    assert_eq!(app.event("vault:changed").await, Value::Null);
    assert_eq!(
        app.err("vault:unlock", json!(["not it", false])).await.0,
        "WRONG_PASSPHRASE"
    );
    app.ok("vault:unlock", json!([PASSPHRASE, false])).await;
    assert_eq!(app.ok("vault:status", json!([])).await["unlocked"], true);

    app.ok(
        "vault:changePassphrase",
        json!([PASSPHRASE, "battery staple"]),
    )
    .await;
    app.ok("vault:lock", json!([])).await;
    app.ok("vault:unlock", json!(["battery staple", false]))
        .await;
}

#[tokio::test]
async fn keeps_records_in_the_shape_the_interface_reads() {
    let app = App::start().await;
    app.ok("vault:create", json!([PASSPHRASE, false])).await;
    app.event("vault:changed").await;

    let host = app.ok("vault:saveHost", json!([host_form()])).await;
    let id = host["id"].as_str().unwrap().to_owned();
    assert_eq!(host["hasPassword"], true);
    assert_eq!(
        host.get("password"),
        None,
        "the password never travels with the host"
    );
    assert_eq!(host["tags"], json!(["prod"]));
    assert_eq!(host["keyId"], Value::Null);
    assert_eq!(
        app.event("vault:changed").await["hosts"][0]["id"],
        id.as_str()
    );
    assert_eq!(
        app.ok("vault:revealPassword", json!([id])).await,
        "hunter2!"
    );

    let group = app.ok("vault:saveGroup", json!([{ "name": "Work" }])).await;
    assert_eq!(group["name"], "Work");

    let key = app
        .ok(
            "vault:generateKey",
            json!([{ "label": "laptop", "algorithm": "ed25519" }]),
        )
        .await;
    assert_eq!(key["keyType"], "ssh-ed25519");
    assert_eq!(key["hasPassphrase"], false);
    assert!(key["fingerprint"].as_str().unwrap().starts_with("SHA256:"));
    assert_eq!(key.get("privateKey"), None);
    let private = app.ok("vault:revealPrivateKey", json!([key["id"]])).await;
    assert!(private.as_str().unwrap().contains("OPENSSH PRIVATE KEY"));
    let renamed = app.ok("vault:renameKey", json!([key["id"], "desk"])).await;
    assert_eq!(renamed["label"], "desk");

    let forward = app
        .ok(
            "vault:saveForward",
            json!([{
                "label": "db", "hostId": id, "kind": "local", "bindAddress": "127.0.0.1",
                "bindPort": 5432, "destAddress": "127.0.0.1", "destPort": 5432, "autoStart": false
            }]),
        )
        .await;
    assert_eq!(forward["kind"], "local");
    assert_eq!(app.ok("forward:statuses", json!([])).await, json!([]));

    let snippet = app
        .ok(
            "vault:saveSnippet",
            json!([{ "label": "up", "command": "uptime" }]),
        )
        .await;
    assert_eq!(snippet["command"], "uptime");

    let view = app.ok("vault:snapshot", json!([])).await;
    for (collection, count) in [
        ("hosts", 1),
        ("groups", 1),
        ("keys", 1),
        ("forwards", 1),
        ("snippets", 1),
    ] {
        assert_eq!(
            view[collection].as_array().unwrap().len(),
            count,
            "{collection}"
        );
    }

    // Removing a host takes its tunnels with it.
    app.ok("vault:deleteHost", json!([id])).await;
    let view = app.ok("vault:snapshot", json!([])).await;
    assert_eq!(view["hosts"], json!([]));
    assert_eq!(view["forwards"], json!([]));
    assert_eq!(
        app.err("vault:revealPassword", json!([id])).await.0,
        "NOT_FOUND"
    );
    assert_eq!(
        app.err("vault:saveHost", json!(["nonsense"])).await.0,
        "INVALID"
    );
}

#[tokio::test]
async fn reads_a_key_file_the_person_picked() {
    let app = App::start().await;
    assert_eq!(app.ok("vault:pickKeyFile", json!([])).await, Value::Null);

    let file = app.dir.path().join("id_test");
    std::fs::write(&file, "-----BEGIN OPENSSH PRIVATE KEY-----\n").unwrap();
    *app.system.picks.lock().unwrap() = vec![file.clone()];
    assert_eq!(
        app.ok("vault:pickKeyFile", json!([])).await,
        json!({ "name": "id_test", "content": "-----BEGIN OPENSSH PRIVATE KEY-----\n" })
    );

    std::fs::write(&file, vec![b'x'; 70_000]).unwrap();
    assert_eq!(
        app.err("vault:pickKeyFile", json!([])).await.1,
        "That file is too large to be a key."
    );
}

#[tokio::test]
async fn uploads_only_files_the_person_handed_over() {
    let app = App::start().await;
    let file = app.dir.path().join("report.txt");
    std::fs::write(&file, "x").unwrap();
    let path = file.to_string_lossy().into_owned();
    let refused = "Choose the files to upload with the Upload button, or drop them on the window.";

    let upload = json!(["no-such-session", [path], "/tmp"]);
    assert_eq!(app.err("sftp:upload", upload.clone()).await.1, refused);

    // Chosen in the dialog: allowed, once. (There is no session, so it stops there.)
    *app.system.picks.lock().unwrap() = vec![file.clone()];
    assert_eq!(
        app.ok("sftp:pickUpload", json!([false])).await,
        json!([path])
    );
    assert_eq!(
        app.err("sftp:upload", upload.clone()).await.0,
        "SFTP_CLOSED"
    );
    assert_eq!(app.err("sftp:upload", upload.clone()).await.1, refused);

    // Dropped on the window: the page hears the paths, and may send them.
    app.services.files_dragged(true);
    assert_eq!(app.event("sftp:drag").await, true);
    app.services.files_dropped(std::slice::from_ref(&file));
    assert_eq!(app.event("sftp:drag").await, false);
    assert_eq!(app.event("sftp:drop").await, json!([path]));
    assert_eq!(app.err("sftp:upload", upload).await.0, "SFTP_CLOSED");

    // Nothing picked: no download.
    *app.system.picks.lock().unwrap() = vec![];
    assert_eq!(
        app.ok("sftp:download", json!(["no-such-session", []]))
            .await,
        false
    );
}

#[tokio::test]
async fn shows_the_folders_of_this_device_to_the_file_manager() {
    let app = App::start().await;
    let home = app.dir.path().join("home");
    std::fs::create_dir_all(home.join("Projects")).unwrap();
    std::fs::write(home.join("notes.txt"), "hello").unwrap();
    std::fs::write(home.join(".profile"), "").unwrap();
    *app.system.home.lock().unwrap() = Some(home.clone());
    let text = |path: &Path| path.to_string_lossy().into_owned();

    // `~` is the home folder; folders come first, then names in order.
    let listing = app.ok("local:list", json!(["~"])).await;
    assert_eq!(listing["path"], text(&home));
    assert_eq!(listing["parent"], text(app.dir.path()));
    let entries = listing["entries"].as_array().unwrap();
    let names: Vec<_> = entries
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Projects", ".profile", "notes.txt"]);
    let notes = &entries[2];
    let mut fields: Vec<_> = notes
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    fields.sort_unstable();
    assert_eq!(fields, ["isDir", "isLink", "mtime", "name", "path", "size"]);
    assert_eq!(notes["path"], text(&home.join("notes.txt")));
    assert_eq!(
        (&notes["isDir"], &notes["isLink"], &notes["size"]),
        (&json!(false), &json!(false), &json!(5))
    );
    assert!(notes["mtime"].as_u64().unwrap() > 0);
    assert_eq!(entries[0]["isDir"], true);
    assert_eq!(
        app.ok("local:list", json!(["~/Projects"])).await["parent"],
        text(&home)
    );

    // What the file manager listed may be uploaded, as often as it is asked.
    // (There is no session, so it stops there.)
    let refused = "Choose the files to upload with the Upload button, or drop them on the window.";
    let upload = json!(["no-such-session", [text(&home.join("notes.txt"))], "/tmp"]);
    assert_eq!(
        app.err("sftp:upload", upload.clone()).await.0,
        "SFTP_CLOSED"
    );
    assert_eq!(app.err("sftp:upload", upload).await.0, "SFTP_CLOSED");
    // A file in a folder it never showed is not.
    let elsewhere = app.dir.path().join("elsewhere.txt");
    std::fs::write(&elsewhere, "x").unwrap();
    let upload = json!(["no-such-session", [text(&elsewhere)], "/tmp"]);
    assert_eq!(app.err("sftp:upload", upload).await.1, refused);

    // Downloads go into a folder it showed, or one listed in it, and nowhere else.
    let into = |folder: &Path| json!(["no-such-session", [], text(folder)]);
    assert_eq!(
        app.err("sftp:downloadTo", into(&home)).await.0,
        "SFTP_CLOSED"
    );
    assert_eq!(
        app.err("sftp:downloadTo", into(&home.join("Projects")))
            .await
            .0,
        "SFTP_CLOSED"
    );
    let (code, message) = app.err("sftp:downloadTo", into(app.dir.path())).await;
    assert_eq!(code, "INVALID");
    assert_eq!(
        message,
        "Open the folder on this device in the file manager before downloading into it."
    );

    // A folder that cannot be listed says why.
    let (code, message) = app
        .err("local:list", json!([text(&home.join("missing"))]))
        .await;
    assert_eq!(code, "LOCAL");
    assert!(message.ends_with("no such folder."), "{message}");
    assert_eq!(
        app.err("local:list", json!(["some/folder"])).await.0,
        "INVALID"
    );
    *app.system.home.lock().unwrap() = None;
    let (code, message) = app.err("local:list", json!(["~"])).await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        ("INVALID", "This device has no home folder to show.")
    );
}

#[tokio::test]
async fn reports_connection_failures_with_their_code() {
    let app = App::start().await;
    app.ok("vault:create", json!([PASSPHRASE, false])).await;
    let mut form = host_form();
    form["address"] = json!("127.0.0.1");
    form["port"] = json!(9); // nothing listens on the discard port
    form["connectTimeoutSeconds"] = json!(5);
    let host = app.ok("vault:saveHost", json!([form])).await;

    let (code, message) = app
        .err("term:open", json!(["t1", host["id"], 80, 24]))
        .await;
    assert_eq!(code, "UNREACHABLE");
    assert_eq!(message, "127.0.0.1:9 refused the connection.");
    assert_eq!(
        app.event("term:phase").await,
        json!({ "sessionId": "t1", "stage": "reaching" })
    );
    assert_eq!(
        app.err("sftp:open", json!(["s1", host["id"]])).await.0,
        "UNREACHABLE"
    );
    assert_eq!(
        app.err("term:open", json!(["t2", "no-such-host", 80, 24]))
            .await
            .0,
        "NOT_FOUND"
    );

    // Nothing to do for a session that is not there; none of it is an error.
    app.ok("term:write", json!(["t1", "ls\r"])).await;
    app.ok("term:resize", json!(["t1", 120, 40])).await;
    app.ok("term:close", json!(["t1"])).await;
    app.ok("prompt:answer", json!(["no-such-question", null]))
        .await;
}

#[tokio::test]
async fn answers_for_the_app_itself() {
    let app = App::start().await;
    let info = app.ok("app:info", json!([])).await;
    assert_eq!(info["version"], "1.2.3");
    assert_eq!(info["newerVersion"], Value::Null);
    let platform = info["platform"].as_str().unwrap();
    assert!(
        ["darwin", "win32", "linux"].contains(&platform),
        "{platform}"
    );

    app.ok("app:clipboardWrite", json!(["alpha\r\nbeta"])).await;
    assert_eq!(
        app.ok("app:clipboardRead", json!([])).await,
        "alpha\r\nbeta"
    );

    app.ok("app:openExternal", json!(["https://example.test/guide"]))
        .await;
    assert_eq!(
        *app.system.opened.lock().unwrap(),
        ["https://example.test/guide"]
    );
    for link in [
        "http://example.test",
        "file:///etc/passwd",
        "javascript:alert(1)",
    ] {
        assert_eq!(
            app.err("app:openExternal", json!([link])).await.1,
            "Only https links can be opened."
        );
    }

    assert_eq!(
        app.err("app:downloadUpdate", json!([])).await.1,
        "This device has no Downloads folder to save the installer in."
    );
    assert!(!*app.system.quit.lock().unwrap());

    assert_eq!(
        app.err("app:quit", json!([])).await,
        ("FORBIDDEN".into(), "Unknown channel.".into())
    );
}

#[tokio::test]
async fn works_the_window_buttons_and_says_when_the_window_fills_the_screen() {
    let app = App::start().await;
    for channel in ["window:minimize", "window:toggleMaximize", "window:close"] {
        assert_eq!(app.ok(channel, json!([])).await, Value::Null);
    }
    assert_eq!(
        *app.system.window.lock().unwrap(),
        ["minimize", "toggle maximize", "close"]
    );

    // A window reports its size at every step of a resize: the page hears
    // only of the change.
    for maximized in [false, true, true, false] {
        app.services.window_maximized(maximized);
    }
    assert_eq!(app.event("window:maximized").await, true);
    assert_eq!(app.event("window:maximized").await, false);
    let events = app.system.events.lock().unwrap();
    assert!(events.iter().all(|(name, _)| *name != "window:maximized"));
}

#[tokio::test]
async fn describes_sync_and_takes_a_google_client() {
    let app = App::start().await;
    assert_eq!(
        app.ok("sync:status", json!([])).await,
        json!({
            "configured": false, "client": "none", "clientId": null, "signedIn": false,
            "account": null, "state": "idle", "lastSyncAt": null, "error": null
        })
    );
    assert_eq!(
        app.err("sync:setClient", json!(["nonsense", "x"])).await.0,
        "INVALID"
    );

    let id = "123456789012-abcdefghijklmnopqrstuvwxyz012345.apps.googleusercontent.com";
    let status = app
        .ok(
            "sync:setClient",
            json!([id, "GOCSPX-stand-in-secret-000000000"]),
        )
        .await;
    assert_eq!(status["configured"], true);
    assert_eq!(status["client"], "custom");
    assert_eq!(status["clientId"], id);
    // The page hears it too: first the sign-out that comes with a new client, then the client.
    assert_eq!(app.event("sync:status").await["configured"], false);
    assert_eq!(app.event("sync:status").await["configured"], true);

    let status = app.ok("sync:clearClient", json!([])).await;
    assert_eq!(status["configured"], false);

    // Not signed in: syncing is a no-op that says so in the status, not an error.
    let status = app.ok("sync:now", json!([])).await;
    assert_eq!(status["signedIn"], false);
}

#[tokio::test]
async fn uses_the_google_client_of_the_build_until_another_is_entered() {
    let id = "123456789012-builtbuiltbuiltbuiltbuiltbuilt00.apps.googleusercontent.com";
    let built_in = soffy_net::sync::check_client(id, "GOCSPX-stand-in-secret-111111111");
    let google = GoogleSignIn::Browser {
        tokens: Arc::new(NoTokens),
        built_in: built_in.ok(),
    };
    let app = App::start_in(tempfile::tempdir().unwrap(), google).await;
    assert_eq!(
        app.ok("sync:status", json!([])).await,
        json!({
            "configured": true, "client": "builtin", "clientId": id, "signedIn": false,
            "account": null, "state": "idle", "lastSyncAt": null, "error": null
        })
    );

    let own = "123456789012-abcdefghijklmnopqrstuvwxyz012345.apps.googleusercontent.com";
    let status = app
        .ok(
            "sync:setClient",
            json!([own, "GOCSPX-stand-in-secret-000000000"]),
        )
        .await;
    assert_eq!(status["client"], "custom");
    assert_eq!(status["clientId"], own);

    // Removing their own gives the build's back, and it was never written down.
    let status = app.ok("sync:clearClient", json!([])).await;
    assert_eq!(status["configured"], true);
    assert_eq!(status["client"], "builtin");
    assert_eq!(status["clientId"], id);
    assert!(!app.dir.path().join("data/google-client.json").exists());
}

#[tokio::test]
async fn signs_in_through_the_system_where_it_has_a_sign_in_of_its_own() {
    let unregistered = "Google does not know this build of Soffy. In Google Cloud, create an \
        OAuth client of type Android with package name app.example and SHA-1 fingerprint \
        00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33.";
    let sheet = || {
        GoogleSignIn::System(Arc::new(Sheet {
            refusal: AppError::new("SIGN_IN", unregistered),
        }))
    };

    // Nothing to set up: there is a way to sign in from the first start.
    let app = App::start_in(tempfile::tempdir().unwrap(), sheet()).await;
    assert_eq!(
        app.ok("sync:status", json!([])).await,
        json!({
            "configured": true, "client": "system", "clientId": null, "signedIn": false,
            "account": null, "state": "idle", "lastSyncAt": null, "error": null
        })
    );
    // What the system answers reaches the page whole: the code and the sentence.
    assert_eq!(
        app.err("sync:signIn", json!([])).await,
        ("SIGN_IN".into(), unregistered.into())
    );
    assert_eq!(app.ok("sync:status", json!([])).await["signedIn"], false);

    // There is no client to enter, so none is taken.
    let id = "123456789012-abcdefghijklmnopqrstuvwxyz012345.apps.googleusercontent.com";
    let none = "This device signs in to Google without a client ID.";
    assert_eq!(
        app.err(
            "sync:setClient",
            json!([id, "GOCSPX-stand-in-secret-000000000"])
        )
        .await,
        ("INVALID".into(), none.into())
    );
    assert_eq!(
        app.err("sync:clearClient", json!([])).await,
        ("INVALID".into(), none.into())
    );
    assert!(!app.dir.path().join("data/google-client.json").exists());

    // A device that signed in earlier knows so from its own note: nobody is
    // asked, nothing is shown. Signing out takes the note away.
    let dir = tempfile::tempdir().unwrap();
    let note = dir.path().join("data/google-signed-in");
    std::fs::create_dir_all(note.parent().unwrap()).unwrap();
    std::fs::write(&note, "").unwrap();
    let app = App::start_in(dir, sheet()).await;
    assert_eq!(app.ok("sync:status", json!([])).await["signedIn"], true);
    let status = app.ok("sync:signOut", json!([])).await;
    assert_eq!(status["signedIn"], false);
    assert_eq!(status["client"], "system");
    assert!(!note.exists());
}

#[tokio::test]
async fn imports_the_hosts_of_an_ssh_config() {
    let app = App::start().await;
    app.ok("vault:create", json!([PASSPHRASE, false])).await;
    assert_eq!(
        app.err("vault:importSshConfig", json!([])).await.1,
        "This device has no home folder to read from."
    );

    let home = app.dir.path().join("home");
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    std::fs::write(
        home.join(".ssh/config"),
        "Host web\n  HostName example.test\n  User deploy\n  Port 2200\n",
    )
    .unwrap();
    *app.system.home.lock().unwrap() = Some(home);
    assert_eq!(
        app.ok("vault:importSshConfig", json!([])).await,
        json!({ "hosts": 1, "keys": 0 })
    );
    let view = app.ok("vault:snapshot", json!([])).await;
    assert_eq!(view["hosts"][0]["address"], "example.test");
    assert_eq!(view["hosts"][0]["port"], 2200);
}
