//! Everything the page can ask for. The page names a channel and passes its
//! arguments; which channels exist and what they do is decided here. Errors
//! go back as data, so their codes survive the trip.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use soffy_core::error::invalid;
use soffy_core::events::{Emit, Event};
use soffy_core::local;
use soffy_core::ssh::deploy::deploy_key;
use soffy_core::ssh::{ForwardManager, Prompter, SftpManager, TerminalManager};
use soffy_core::types::RemoteRef;
use soffy_core::vault::records;
use soffy_core::vault::sshconfig::import_ssh_config;
use soffy_core::vault::{KeyCache, VaultEvent, VaultStore};
use soffy_core::{AppError, Result};
use soffy_net::sync::{
    self, ClientSettings, GoogleAccount, GoogleAuth, GoogleClient, SyncService, SystemAccount,
    SystemAuth, SystemSignIn, TokenStore,
};
use soffy_net::update::UpdateChecker;
use tokio::sync::broadcast::error::RecvError;
use tokio::task::JoinHandle;

use crate::platform::{Outgoing, Pick, Platform, platform_name};
use crate::prompts::PromptBroker;

const MAX_KEY_FILE_BYTES: u64 = 64 * 1024;
const MAX_UPLOAD_GRANTS: usize = 20_000;
const MAX_SHOWN_FOLDERS: usize = 2_000;

/// What the shell hands over at startup.
pub struct Setup {
    pub platform: Arc<dyn Platform>,
    pub data_dir: PathBuf,
    pub version: String,
    /// The OS keychain, for "stay unlocked on this device".
    pub key_cache: Arc<dyn KeyCache>,
    pub google: GoogleSignIn,
    /// Ask somewhere other than GitHub for the latest release.
    pub releases_api: Option<String>,
}

/// How this device signs in to Google.
pub enum GoogleSignIn {
    /// In the browser, with the client this build carries or the one the
    /// person entered.
    Browser {
        /// Where the sign-in leaves what it needs next time: the OS keychain.
        tokens: Arc<dyn TokenStore>,
        /// The client this build was given when it was made, if any.
        built_in: Option<GoogleClient>,
    },
    /// On the system's own account sheet, as Android has one: no client to
    /// enter, and nothing of Google's to keep.
    System(Arc<dyn SystemSignIn>),
}

pub struct Services {
    platform: Arc<dyn Platform>,
    version: String,
    store: Arc<VaultStore>,
    prompts: Arc<PromptBroker>,
    terminals: TerminalManager,
    sftp: SftpManager,
    forwards: ForwardManager,
    sync: Arc<SyncService>,
    /// The Google client of the build and the one the person entered. None
    /// where the system signs in.
    clients: Option<Arc<ClientSettings>>,
    updates: Arc<UpdateChecker>,
    /// Local paths that may be uploaded: the ones the person chose in the file
    /// dialog or dropped on the window. The page names the files to send, but
    /// it cannot name a file the person did not hand over. Each grant is used
    /// once.
    uploadable: Mutex<HashSet<String>>,
    /// Folders of this device that the file manager has listed. What is in
    /// them may be uploaded, and downloads may be written into them: a file
    /// manager cannot work without the page naming local files, and the page
    /// is only the app's own interface. A path it never showed is still
    /// refused.
    shown: Mutex<Shown>,
    /// Whether the window fills the screen, as the page was last told.
    maximized: AtomicBool,
    relay: Mutex<Option<JoinHandle<()>>>,
}

/// Folders the file manager has listed, the one listed longest ago first.
#[derive(Default)]
struct Shown {
    order: VecDeque<String>,
    known: HashSet<String>,
}

impl Shown {
    fn add(&mut self, dir: &str) {
        // Listed again: it is the newest, so the folder on screen is never the one dropped.
        if !self.known.insert(dir.to_owned()) {
            self.order.retain(|known| known != dir);
        }
        self.order.push_back(dir.to_owned());
        if self.order.len() > MAX_SHOWN_FOLDERS
            && let Some(oldest) = self.order.pop_front()
        {
            self.known.remove(&oldest);
        }
    }

    fn contains(&self, dir: &str) -> bool {
        self.known.contains(dir)
    }

    /// Whether the file manager listed the folder this path is in. Only a
    /// path written the way a listing gives it: a `..` would lead back out.
    fn lists(&self, path: &str) -> bool {
        let path = Path::new(path);
        local::clean(path) == path
            && path
                .parent()
                .and_then(Path::to_str)
                .is_some_and(|dir| self.contains(dir))
    }
}

/// The arguments of one call, in the order the page gave them.
struct Args(std::vec::IntoIter<Value>);

impl Args {
    fn next(&mut self) -> Value {
        self.0.next().unwrap_or(Value::Null)
    }

    fn text(&mut self, what: &str) -> Result<String> {
        match self.next() {
            Value::String(text) => Ok(text),
            _ => Err(invalid(format!("{what} is missing."))),
        }
    }

    fn flag(&mut self) -> bool {
        self.next().as_bool().unwrap_or(false)
    }

    /// A terminal dimension; 0 when the page sent nothing usable.
    fn size(&mut self) -> u32 {
        match self.next().as_f64() {
            Some(size) if size >= 1.0 => size.min(10_000.0) as u32,
            _ => 0,
        }
    }

    fn parse<T: DeserializeOwned>(&mut self, what: &str) -> Result<T> {
        serde_json::from_value(self.next()).map_err(|_| invalid(format!("{what} is not valid.")))
    }
}

fn done(value: impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(|err| AppError::new("ERROR", err.to_string()))
}

fn system(err: String) -> AppError {
    AppError::new("ERROR", err)
}

fn outgoing(event: Event) -> Outgoing {
    match event {
        Event::TermData { session_id, data } => Outgoing::Terminal { session_id, data },
        other => Outgoing::Event {
            channel: other.channel(),
            payload: other.payload(),
        },
    }
}

impl Services {
    pub async fn start(setup: Setup) -> Arc<Self> {
        let Setup {
            platform,
            data_dir,
            version,
            key_cache,
            google,
            releases_api,
        } = setup;

        // Failing here is not the end: whatever is saved first reports it.
        let _ = tokio::fs::create_dir_all(&data_dir).await;
        let store = Arc::new(VaultStore::with_key_cache(&data_dir, key_cache));
        let prompts = Arc::new(PromptBroker::new(platform.clone()));
        let prompter: Arc<dyn Prompter> = prompts.clone();
        let emit: Emit = {
            let platform = platform.clone();
            Arc::new(move |event| platform.send(outgoing(event)))
        };

        let sync_state = data_dir.join("sync.json");
        let (clients, sync) = match google {
            GoogleSignIn::Browser { tokens, built_in } => {
                // The client of the build, unless the person entered their
                // own (id + secret): that one is kept in this file.
                let clients = Arc::new(
                    ClientSettings::new(data_dir.join("google-client.json"))
                        .with_built_in(built_in),
                );
                clients.load().await;
                let auth = GoogleAuth::new(
                    {
                        let clients = clients.clone();
                        move || clients.current()
                    },
                    tokens,
                    {
                        let platform = platform.clone();
                        move |url: &str| platform.open_url(url)
                    },
                );
                let account = GoogleAccount::new(clients.clone(), auth);
                let drive = account.drive.clone();
                let sync = SyncService::new(store.clone(), drive, account, sync_state);
                (Some(clients), sync)
            }
            GoogleSignIn::System(system) => {
                let signed_in = data_dir.join("google-signed-in");
                let account = SystemAccount::new(SystemAuth::new(system, signed_in));
                let drive = account.drive.clone();
                let sync = SyncService::new(store.clone(), drive, account, sync_state);
                (None, sync)
            }
        };
        sync.init().await;

        let mut updates = UpdateChecker::new(version.clone(), {
            let platform = platform.clone();
            move |newer: &str| {
                platform.send(Outgoing::Event {
                    channel: "app:newerVersion",
                    payload: Value::from(newer),
                })
            }
        });
        if let Some(api) = releases_api {
            updates = updates.with_api(api);
        }

        let services = Arc::new(Self {
            terminals: TerminalManager::new(store.clone(), prompter.clone(), emit.clone()),
            sftp: SftpManager::new(store.clone(), prompter.clone(), emit.clone()),
            forwards: ForwardManager::new(store.clone(), prompter, emit),
            platform,
            version,
            store,
            prompts,
            sync,
            clients,
            updates: Arc::new(updates),
            uploadable: Mutex::default(),
            shown: Mutex::default(),
            maximized: AtomicBool::new(false),
            relay: Mutex::default(),
        });

        services.relay_events();
        services.store.try_auto_unlock().await;
        services.updates.start();
        services
    }

    /// Passes on what the vault and sync announce, for as long as the app runs.
    fn relay_events(self: &Arc<Self>) {
        let mut vault = self.store.subscribe();
        let mut statuses = self.sync.subscribe();
        let services = Arc::downgrade(self);
        let relay = tokio::spawn(async move {
            loop {
                tokio::select! {
                    event = vault.recv() => {
                        let Some(services) = services.upgrade() else { break };
                        match event {
                            Ok(event) => services.vault_changed(event),
                            // Too far behind to tell what happened: show what is there now.
                            Err(RecvError::Lagged(_)) => services.show_vault(),
                            Err(RecvError::Closed) => break,
                        }
                    }
                    status = statuses.recv() => {
                        let Some(services) = services.upgrade() else { break };
                        match status {
                            Ok(status) => services.event("sync:status", json!(status)),
                            Err(RecvError::Lagged(_)) => {
                                services.event("sync:status", json!(services.sync.status()))
                            }
                            Err(RecvError::Closed) => break,
                        }
                    }
                }
            }
        });
        *self.relay() = Some(relay);
    }

    fn relay(&self) -> MutexGuard<'_, Option<JoinHandle<()>>> {
        self.relay
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The Google clients, where sign-in goes through one.
    fn clients(&self) -> Result<&ClientSettings> {
        self.clients
            .as_deref()
            .ok_or_else(|| invalid("This device signs in to Google without a client ID."))
    }

    fn uploadable(&self) -> MutexGuard<'_, HashSet<String>> {
        self.uploadable
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn shown(&self) -> MutexGuard<'_, Shown> {
        self.shown
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A folder of this device as it is typed in the file manager: `~` is
    /// the home folder.
    fn local_path(&self, text: &str) -> Result<PathBuf> {
        let text = text.trim();
        let below_home = match text.strip_prefix('~') {
            Some("") => "",
            Some(rest) if rest.starts_with(['/', '\\']) => &rest[1..],
            // No `~`, or a name that merely starts with one.
            _ => return Ok(PathBuf::from(text)),
        };
        let home = self
            .platform
            .home_dir()
            .ok_or_else(|| invalid("This device has no home folder to show."))?;
        Ok(home.join(below_home))
    }

    fn event(&self, channel: &'static str, payload: Value) {
        self.platform.send(Outgoing::Event { channel, payload });
    }

    /// `null` tells the page the vault is locked.
    fn show_vault(&self) {
        let view = self.store.read(records::vault_view).ok();
        self.event("vault:changed", json!(view));
    }

    fn vault_changed(&self, event: VaultEvent) {
        match event {
            VaultEvent::Changed(_) => {
                self.forwards.reconcile();
                self.show_vault();
            }
            VaultEvent::Unlocked => {
                self.show_vault();
                self.forwards.start_automatic();
            }
            VaultEvent::Locked => self.event("vault:changed", Value::Null),
        }
    }

    fn close_sessions(&self) {
        self.prompts.cancel_all();
        self.terminals.close_all();
        self.sftp.close_all();
        self.forwards.stop_all();
    }

    /// The window is gone: end every session and stop the timers.
    pub fn shutdown(&self) {
        self.close_sessions();
        self.sync.dispose();
        self.updates.dispose();
        if let Some(relay) = self.relay().take() {
            relay.abort();
        }
    }

    /// The window came to the front: sync now, and poll again.
    pub fn window_focused(&self) {
        self.sync.set_minimized(false);
        self.sync.on_focus();
    }

    /// The window was put away: the periodic poll can rest.
    pub fn window_minimized(&self, minimized: bool) {
        self.sync.set_minimized(minimized);
    }

    /// The window fills the screen, or no longer does: its own maximize
    /// button shows the other picture. A window being resized reports every
    /// step, so the page hears of it only when this changed.
    pub fn window_maximized(&self, maximized: bool) {
        if self.maximized.swap(maximized, Ordering::Relaxed) != maximized {
            self.event("window:maximized", Value::from(maximized));
        }
    }

    /// The person chose these files in a dialog or dropped them on the window.
    pub fn allow_upload(&self, paths: &[PathBuf]) {
        let mut uploadable = self.uploadable();
        if uploadable.len() + paths.len() > MAX_UPLOAD_GRANTS {
            uploadable.clear();
        }
        uploadable.extend(paths.iter().map(|path| path.to_string_lossy().into_owned()));
    }

    /// Files are being dragged over the window, or no longer are.
    pub fn files_dragged(&self, over: bool) {
        self.event("sftp:drag", Value::from(over));
    }

    pub fn files_dropped(&self, paths: &[PathBuf]) {
        self.allow_upload(paths);
        let paths: Vec<_> = paths.iter().map(|path| path.to_string_lossy()).collect();
        self.event("sftp:drag", Value::from(false));
        self.event("sftp:drop", json!(paths));
    }

    /// The "Close Tab" menu item or its shortcut was used.
    pub fn close_tab(&self) {
        self.event("menu:closeTab", Value::Null);
    }

    /// One request from the page, answered as `{ ok, value }` or `{ ok, code, message }`.
    pub async fn call(&self, channel: &str, args: Vec<Value>) -> Value {
        match self.handle(channel, Args(args.into_iter())).await {
            Ok(value) => json!({ "ok": true, "value": value }),
            Err(err) => json!({ "ok": false, "code": err.code, "message": err.message }),
        }
    }

    // An action with nothing to say answers null: `done(action())` keeps
    // such a channel to one line.
    #[allow(clippy::unit_arg)]
    async fn handle(&self, channel: &str, mut args: Args) -> Result<Value> {
        let store = &self.store;
        match channel {
            // ---------- vault ----------
            "vault:status" => done(store.status()),
            "vault:create" => {
                let passphrase = args.text("Passphrase")?;
                done(store.create(&passphrase, args.flag()).await?)
            }
            "vault:unlock" => {
                let passphrase = args.text("Passphrase")?;
                done(store.unlock(&passphrase, args.flag()).await?)
            }
            "vault:lock" => {
                self.close_sessions();
                done(store.lock(true).await)
            }
            "vault:changePassphrase" => {
                let current = args.text("Current passphrase")?;
                let next = args.text("New passphrase")?;
                done(self.sync.change_passphrase(&current, &next).await?)
            }
            "vault:snapshot" => done(store.read(records::vault_view)?),

            "vault:saveHost" => done(records::save_host(store, args.parse("Host")?).await?),
            "vault:deleteHost" => done(records::delete_host(store, &args.text("Host")?).await?),
            "vault:revealPassword" => done(records::reveal_password(store, &args.text("Host")?)?),
            "vault:saveGroup" => done(records::save_group(store, args.parse("Group")?).await?),
            "vault:deleteGroup" => done(records::delete_group(store, &args.text("Group")?).await?),

            "vault:generateKey" => done(records::generate_key(store, args.parse("Key")?).await?),
            "vault:importKey" => done(records::add_key(store, args.parse("Key")?).await?),
            "vault:pickKeyFile" => done(self.pick_key_file().await?),
            "vault:renameKey" => {
                let id = args.text("Key")?;
                done(records::rename_key(store, &id, &args.text("Name")?).await?)
            }
            "vault:deleteKey" => done(records::delete_key(store, &args.text("Key")?).await?),
            "vault:revealPrivateKey" => {
                done(records::reveal_private_key(store, &args.text("Key")?)?)
            }

            "vault:saveForward" => done(records::save_forward(store, args.parse("Tunnel")?).await?),
            "vault:deleteForward" => {
                done(records::delete_forward(store, &args.text("Tunnel")?).await?)
            }
            "vault:saveSnippet" => {
                done(records::save_snippet(store, args.parse("Snippet")?).await?)
            }
            "vault:deleteSnippet" => {
                done(records::delete_snippet(store, &args.text("Snippet")?).await?)
            }
            "vault:deleteKnownHost" => {
                done(records::delete_known_host(store, &args.text("Host key")?).await?)
            }
            "vault:importSshConfig" => {
                let home = self
                    .platform
                    .home_dir()
                    .ok_or_else(|| invalid("This device has no home folder to read from."))?;
                done(import_ssh_config(store, &home).await?)
            }

            // ---------- terminal ----------
            "term:open" => {
                let session = args.text("Session")?;
                let host = args.text("Host")?;
                let (cols, rows) = (args.size(), args.size());
                let (cols, rows) = (
                    if cols == 0 { 80 } else { cols },
                    if rows == 0 { 24 } else { rows },
                );
                done(self.terminals.open(&session, &host, cols, rows).await?)
            }
            "term:write" => {
                let session = args.text("Session")?;
                done(self.terminals.write(&session, &args.text("Data")?))
            }
            "term:resize" => {
                let session = args.text("Session")?;
                let (cols, rows) = (args.size(), args.size());
                if cols > 0 && rows > 0 {
                    self.terminals.resize(&session, cols, rows);
                }
                done(())
            }
            "term:close" => done(self.terminals.close(&args.text("Session")?)),

            "prompt:answer" => {
                let request = args.text("Question")?;
                let values = match args.next() {
                    Value::Array(values) => Some(
                        values
                            .into_iter()
                            .map(|value| match value {
                                Value::String(text) => text,
                                other => other.to_string(),
                            })
                            .collect(),
                    ),
                    _ => None,
                };
                done(self.prompts.answer(&request, values))
            }

            // ---------- sftp ----------
            "sftp:open" => {
                let session = args.text("Session")?;
                let home = self.sftp.open(&session, &args.text("Host")?).await?;
                done(json!({ "home": home }))
            }
            "sftp:list" => {
                let session = args.text("Session")?;
                done(self.sftp.list(&session, &args.text("Path")?).await?)
            }
            "sftp:mkdir" => {
                let session = args.text("Session")?;
                done(self.sftp.mkdir(&session, &args.text("Path")?).await?)
            }
            "sftp:rename" => {
                let session = args.text("Session")?;
                let from = args.text("Path")?;
                done(
                    self.sftp
                        .rename(&session, &from, &args.text("New name")?)
                        .await?,
                )
            }
            "sftp:remove" => {
                let session = args.text("Session")?;
                let entries: Vec<RemoteRef> = args.parse("Selection")?;
                done(self.sftp.remove(&session, &entries).await?)
            }
            "sftp:pickUpload" => {
                let what = if args.flag() {
                    Pick::UploadFolders
                } else {
                    Pick::UploadFiles
                };
                let picked = self.platform.pick(what).await;
                self.allow_upload(&picked);
                done(
                    picked
                        .iter()
                        .map(|path| path.to_string_lossy())
                        .collect::<Vec<_>>(),
                )
            }
            "sftp:upload" => {
                let session = args.text("Session")?;
                let paths: Vec<String> = args.parse("Files")?;
                let folder = args.text("Folder")?;
                {
                    let shown = self.shown();
                    let mut uploadable = self.uploadable();
                    if !paths
                        .iter()
                        .all(|path| uploadable.contains(path) || shown.lists(path))
                    {
                        return Err(invalid(
                            "Choose the files to upload with the Upload button, or drop them on the window.",
                        ));
                    }
                    for path in &paths {
                        uploadable.remove(path);
                    }
                }
                done(self.sftp.upload(&session, &paths, &folder).await?)
            }
            "sftp:download" => {
                let session = args.text("Session")?;
                let entries: Vec<RemoteRef> = args.parse("Selection")?;
                let Some(target) = self
                    .platform
                    .pick(Pick::DownloadFolder)
                    .await
                    .into_iter()
                    .next()
                else {
                    return done(false);
                };
                self.sftp.download(&session, &entries, &target).await?;
                done(true)
            }
            "sftp:downloadTo" => {
                let session = args.text("Session")?;
                let entries: Vec<RemoteRef> = args.parse("Selection")?;
                let folder = args.text("Folder")?;
                // Into the folder the file manager shows, or one listed in
                // it: the page does not get to write anywhere else.
                let known = {
                    let shown = self.shown();
                    shown.contains(&folder) || shown.lists(&folder)
                };
                if !known {
                    return Err(invalid(
                        "Open the folder on this device in the file manager before downloading into it.",
                    ));
                }
                done(
                    self.sftp
                        .download(&session, &entries, Path::new(&folder))
                        .await?,
                )
            }
            "sftp:close" => done(self.sftp.close(&args.text("Session")?)),
            "sftp:clearTransfers" => done(self.sftp.clear_finished()),

            // ---------- this device's files ----------
            "local:list" => {
                let folder = self.local_path(&args.text("Folder")?)?;
                let listing = local::list(&folder).await?;
                self.shown().add(&listing.path);
                done(listing)
            }

            // ---------- port forwarding ----------
            "forward:start" => done(self.forwards.start(&args.text("Tunnel")?).await?),
            "forward:stop" => done(self.forwards.stop(&args.text("Tunnel")?)),
            "forward:statuses" => done(self.forwards.statuses()),

            "keys:deploy" => {
                let key = args.text("Key")?;
                let prompter: Arc<dyn Prompter> = self.prompts.clone();
                done(deploy_key(store, &prompter, &key, &args.text("Host")?).await?)
            }

            // ---------- sync ----------
            "sync:status" => done(self.sync.status()),
            "sync:signIn" => done(self.sync.sign_in().await?),
            "sync:signOut" => done(self.sync.sign_out().await?),
            "sync:now" => {
                let remote_passphrase = args.next().as_str().map(str::to_owned);
                done(self.sync.sync_now(remote_passphrase).await)
            }
            "sync:restore" => {
                let passphrase = args.text("Passphrase")?;
                done(self.sync.restore(&passphrase, args.flag()).await?)
            }
            "sync:deleteRemote" => done(self.sync.delete_remote().await?),
            "sync:setClient" => {
                let clients = self.clients()?;
                let id = args.text("Client ID")?;
                let secret = args.text("Client secret")?;
                done(sync::set_client(&self.sync, clients, &id, &secret).await?)
            }
            "sync:clearClient" => done(sync::clear_client(&self.sync, self.clients()?).await?),

            // ---------- app ----------
            "app:info" => done(json!({
                "version": self.version,
                "platform": platform_name(),
                "newerVersion": self.updates.newer(),
            })),
            "app:openExternal" => {
                let url = args.text("Link")?;
                if !url
                    .get(..8)
                    .is_some_and(|start| start.eq_ignore_ascii_case("https://"))
                {
                    return Err(invalid("Only https links can be opened."));
                }
                done(self.platform.open_url(&url).map_err(system)?)
            }
            "app:downloadUpdate" => done(self.download_update().await?),
            "app:clipboardRead" => done(self.platform.clipboard_read().map_err(system)?),
            "app:clipboardWrite" => done(
                self.platform
                    .clipboard_write(&args.text("Text")?)
                    .map_err(system)?,
            ),

            // ---------- window ----------
            // The page's own window buttons, where it draws the title bar.
            "window:minimize" => done(self.platform.window_minimize()),
            "window:toggleMaximize" => done(self.platform.window_toggle_maximize()),
            "window:close" => done(self.platform.window_close()),

            _ => Err(AppError::new("FORBIDDEN", "Unknown channel.")),
        }
    }

    async fn pick_key_file(&self) -> Result<Option<Value>> {
        let Some(file) = self.platform.pick(Pick::KeyFile).await.into_iter().next() else {
            return Ok(None);
        };
        let unreadable = |err: std::io::Error| invalid(format!("Could not read that file: {err}"));
        if tokio::fs::metadata(&file).await.map_err(unreadable)?.len() > MAX_KEY_FILE_BYTES {
            return Err(invalid("That file is too large to be a key."));
        }
        let content = tokio::fs::read_to_string(&file).await.map_err(unreadable)?;
        let name = file
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        Ok(Some(
            json!({ "name": name.unwrap_or_default(), "content": content }),
        ))
    }

    /// Downloads the newer release's installer and opens it. A computer then
    /// quits, so the person can replace this running copy.
    async fn download_update(&self) -> Result<()> {
        let downloads = self.platform.download_dir().ok_or_else(|| {
            invalid("This device has no Downloads folder to save the installer in.")
        })?;
        let progress = self.platform.clone();
        let opened = self
            .updates
            .download_and_open(
                &downloads,
                move |fetched| {
                    progress.send(Outgoing::Event {
                        channel: "app:updateProgress",
                        payload: json!(fetched),
                    })
                },
                |file: &Path| self.platform.open_path(file),
            )
            .await?;
        // A phone's installer replaces the app itself, and the person may
        // still say no to it: Soffy stays open there.
        if opened.is_some() && cfg!(desktop) {
            self.platform.quit_soon();
        }
        Ok(())
    }
}
