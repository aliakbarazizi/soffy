use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use soffy_core::vault::crypto::{open, parse_envelope};
use soffy_core::vault::merge::{canonical, decode, merge_vaults};
use soffy_core::vault::store::derive;
use soffy_core::vault::store::now_ms;
use soffy_core::vault::{ChangeOrigin, VaultEvent, VaultStore};
use soffy_core::{AppError, Result};
use tokio::runtime::Handle;
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;
use tokio::task::JoinHandle;

use super::backend::{SyncBackend, is_conflict};
use super::client::{GoogleClientSource, write_private};
use crate::BoxFuture;

const MAX_ATTEMPTS: usize = 4;
const DEBOUNCE: Duration = Duration::from_millis(2_500);
const INTERVAL: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncOutcome {
    Ok,
    NeedsPassphrase,
}

#[derive(Clone, Default)]
pub struct SyncOptions {
    /// Passphrase of the remote copy, when it differs from the local one.
    pub remote_passphrase: Option<String>,
    /// The local passphrase was just changed: if the remote copy cannot be
    /// opened with the new key, replace it instead of asking for a passphrase.
    pub overwrite_unreadable: bool,
}

/// One round of sync: fetch the remote copy, merge it with the local one
/// record by record, store the result locally and upload it if the remote is
/// behind.
pub async fn sync_once(
    store: &VaultStore,
    backend: &dyn SyncBackend,
    options: &SyncOptions,
) -> Result<SyncOutcome> {
    for _ in 0..MAX_ATTEMPTS {
        match attempt(store, backend, options).await {
            // Another device uploaded in between: start over with its version.
            Err(err) if is_conflict(&err) => continue,
            outcome => return outcome,
        }
    }
    Err(AppError::new(
        "SYNC_BUSY",
        "Another device keeps changing the vault. Try again in a moment.",
    ))
}

async fn attempt(
    store: &VaultStore,
    backend: &dyn SyncBackend,
    options: &SyncOptions,
) -> Result<SyncOutcome> {
    let Some(remote) = backend.read().await? else {
        let sealed = store.sealed()?;
        backend.write(&sealed, None, false).await?;
        return Ok(SyncOutcome::Ok);
    };

    let envelope = parse_envelope(&remote.content)?;
    let mut rekey = None;
    let remote_data = match store.try_open(&envelope)? {
        Some(data) => data,
        None if options.overwrite_unreadable => {
            let sealed = store.sealed()?;
            backend.write(&sealed, Some(&remote.revision), true).await?;
            return Ok(SyncOutcome::Ok);
        }
        None => {
            let Some(passphrase) = &options.remote_passphrase else {
                return Ok(SyncOutcome::NeedsPassphrase);
            };
            let key = derive(passphrase, &envelope.kdf).await?;
            let data = decode(&open(&key, &envelope)?)?;
            rekey = Some((key, envelope.kdf.clone()));
            data
        }
    };

    let local = store.data()?;
    let merged = merge_vaults(&local, &remote_data);
    let merged_text = canonical(&merged);
    let behind = merged_text != canonical(&remote_data);
    if rekey.is_some() || merged_text != canonical(&local) {
        store.replace(merged, rekey).await?;
    }
    if behind {
        let sealed = store.sealed()?;
        backend
            .write(&sealed, Some(&remote.revision), false)
            .await?;
    }
    Ok(SyncOutcome::Ok)
}

/// What the service needs from the Google side; kept narrow so tests can fake it.
pub trait SyncAccount: Send + Sync {
    /// Which Google client sign-in goes through right now: where it comes
    /// from, and its ID.
    fn client(&self) -> (GoogleClientSource, Option<String>);
    fn signed_in(&self) -> BoxFuture<'_, bool>;
    fn sign_in(&self) -> BoxFuture<'_, Result<()>>;
    fn sign_out(&self) -> BoxFuture<'_, Result<()>>;
    fn account(&self) -> BoxFuture<'_, Option<String>>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SyncState {
    Idle,
    Syncing,
    Error,
    NeedsPassphrase,
}

impl SyncState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Syncing => "syncing",
            Self::Error => "error",
            Self::NeedsPassphrase => "needs-passphrase",
        }
    }
}

/// What the UI shows about sync (`SyncStatus` in `src/shared/types.ts`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    /// There is a way to sign in: a Google client ID, or the system's own sign-in.
    pub configured: bool,
    pub client: GoogleClientSource,
    /// The client ID in use. Not a secret; shown so people can tell which one it is.
    pub client_id: Option<String>,
    pub signed_in: bool,
    pub account: Option<String>,
    pub state: SyncState,
    pub last_sync_at: Option<i64>,
    pub error: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Persisted {
    last_sync_at: Option<i64>,
    account: Option<String>,
    /// A passphrase change still has to be pushed to the remote copy.
    overwrite_unreadable: bool,
}

struct Inner {
    persisted: Persisted,
    state: SyncState,
    error: Option<String>,
    signed_in: bool,
    /// How many rounds have begun, and how the latest one ended: a request
    /// made while a round runs is answered by the next round, whoever runs it.
    rounds: u64,
    last_round: Option<SyncStatus>,
}

#[derive(Default)]
struct Tasks {
    events: Option<JoinHandle<()>>,
    interval: Option<JoinHandle<()>>,
    debounce: Option<JoinHandle<()>>,
}

/// Runs sync at the right moments (after unlock, after edits, periodically)
/// and keeps a status the UI can show. Announces every status to whoever
/// subscribed.
pub struct SyncService {
    store: Arc<VaultStore>,
    backend: Arc<dyn SyncBackend>,
    account: Arc<dyn SyncAccount>,
    state_file: PathBuf,
    inner: Mutex<Inner>,
    /// Held for the length of a round, so there is one at a time.
    running: tokio::sync::Mutex<()>,
    statuses: broadcast::Sender<SyncStatus>,
    tasks: Mutex<Tasks>,
    /// Window events arrive on threads tokio does not know; rounds and timers
    /// are started on the runtime the service first ran on.
    runtime: OnceLock<Handle>,
}

impl SyncService {
    pub fn new(
        store: Arc<VaultStore>,
        backend: Arc<dyn SyncBackend>,
        account: Arc<dyn SyncAccount>,
        state_file: impl Into<PathBuf>,
    ) -> Arc<Self> {
        Arc::new(Self {
            store,
            backend,
            account,
            state_file: state_file.into(),
            inner: Mutex::new(Inner {
                persisted: Persisted::default(),
                state: SyncState::Idle,
                error: None,
                signed_in: false,
                rounds: 0,
                last_round: None,
            }),
            running: tokio::sync::Mutex::new(()),
            statuses: broadcast::channel(64).0,
            tasks: Mutex::new(Tasks::default()),
            runtime: OnceLock::new(),
        })
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn tasks(&self) -> MutexGuard<'_, Tasks> {
        self.tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn spawn<F>(&self, task: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.runtime.get_or_init(Handle::current).spawn(task)
    }

    /// Every status change, for the UI.
    pub fn subscribe(&self) -> broadcast::Receiver<SyncStatus> {
        self.statuses.subscribe()
    }

    pub async fn init(self: &Arc<Self>) {
        self.runtime.get_or_init(Handle::current);
        // First run: nothing saved yet.
        if let Ok(text) = tokio::fs::read_to_string(&self.state_file).await
            && let Ok(persisted) = serde_json::from_str(&text)
        {
            self.inner().persisted = persisted;
        }
        let configured = self.account.client().0 != GoogleClientSource::None;
        let signed_in = configured && self.account.signed_in().await;
        self.inner().signed_in = signed_in;

        let mut events = self.store.subscribe();
        let service = Arc::downgrade(self);
        let listener = self.spawn(async move {
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                };
                let Some(service) = service.upgrade() else {
                    break;
                };
                match event {
                    VaultEvent::Changed(ChangeOrigin::Local) => service.schedule(),
                    VaultEvent::Unlocked => service.sync_in_background(),
                    _ => {}
                }
            }
        });
        if let Some(previous) = self.tasks().events.replace(listener) {
            previous.abort();
        }
        self.start_interval();
    }

    /// Stops the timers. A round that is running finishes.
    pub fn dispose(&self) {
        let mut tasks = self.tasks();
        let stopped = [
            tasks.events.take(),
            tasks.interval.take(),
            tasks.debounce.take(),
        ];
        for task in stopped.into_iter().flatten() {
            task.abort();
        }
    }

    fn sync_in_background(self: &Arc<Self>) {
        drop(self.sync_now(None));
    }

    fn start_interval(self: &Arc<Self>) {
        let mut tasks = self.tasks();
        if tasks.interval.is_some() {
            return;
        }
        let service = Arc::downgrade(self);
        tasks.interval = Some(self.spawn(async move {
            loop {
                tokio::time::sleep(INTERVAL).await;
                let Some(service) = service.upgrade() else {
                    break;
                };
                service.sync_in_background();
            }
        }));
    }

    /// The window gained focus: sync at once so edits from another device
    /// show up the moment you come back, instead of waiting for the next
    /// interval.
    pub fn on_focus(self: &Arc<Self>) {
        self.sync_in_background();
    }

    /// Pause the periodic sync while the window is minimized (no point
    /// polling a hidden window); a window merely covered by another stays
    /// active. Resuming syncs once right away.
    pub fn set_minimized(self: &Arc<Self>, minimized: bool) {
        if minimized {
            if let Some(interval) = self.tasks().interval.take() {
                interval.abort();
            }
        } else if self.tasks().interval.is_none() {
            self.start_interval();
            self.sync_in_background();
        }
    }

    pub fn status(&self) -> SyncStatus {
        let (client, client_id) = self.account.client();
        let inner = self.inner();
        SyncStatus {
            configured: client != GoogleClientSource::None,
            client,
            client_id,
            signed_in: inner.signed_in,
            account: inner.persisted.account.clone(),
            state: inner.state,
            last_sync_at: inner.persisted.last_sync_at,
            error: inner.error.clone(),
        }
    }

    pub async fn sign_in(self: &Arc<Self>) -> Result<SyncStatus> {
        self.account.sign_in().await?;
        let account = self.account.account().await;
        {
            let mut inner = self.inner();
            inner.signed_in = true;
            inner.persisted.account = account;
        }
        self.save().await?;
        self.publish(SyncState::Idle, None);
        if self.store.unlocked() {
            return Ok(self.sync_now(None).await);
        }
        Ok(self.status())
    }

    pub async fn sign_out(&self) -> Result<SyncStatus> {
        self.account.sign_out().await?;
        {
            let mut inner = self.inner();
            inner.signed_in = false;
            inner.persisted = Persisted::default();
        }
        self.save().await?;
        self.publish(SyncState::Idle, None);
        Ok(self.status())
    }

    /// Takes the vault out of Google Drive and stops syncing on this device.
    /// The vault on this device stays. Another device that is still signed in
    /// uploads its own copy again the next time it syncs.
    pub async fn delete_remote(&self) -> Result<SyncStatus> {
        if !self.inner().signed_in {
            return Err(AppError::new("SIGNED_OUT", "Sign in to Google first."));
        }
        // Waits for a round in progress, and keeps the next one from putting
        // the copy back before this device is signed out.
        let _running = self.running.lock().await;
        self.backend.remove().await?;
        self.sign_out().await
    }

    /// The Google client is being replaced. A sign-in belongs to the client it
    /// was made with, so this device is signed out first. The vault itself
    /// stays.
    pub async fn change_client<Applied>(
        &self,
        apply: impl FnOnce() -> Applied,
    ) -> Result<SyncStatus>
    where
        Applied: Future<Output = Result<()>>,
    {
        let _running = self.running.lock().await;
        self.sign_out().await?;
        apply().await?;
        self.publish(SyncState::Idle, None);
        Ok(self.status())
    }

    /// Never fails: failures end up in the returned status.
    ///
    /// The round starts at once, on its own task: whoever asked may stop
    /// waiting for the answer, and a round dropped halfway would leave the
    /// status stuck at "syncing".
    pub fn sync_now(
        self: &Arc<Self>,
        remote_passphrase: Option<String>,
    ) -> BoxFuture<'static, SyncStatus> {
        let round = self.spawn(self.clone().run(remote_passphrase));
        let service = self.clone();
        Box::pin(async move { round.await.unwrap_or_else(|_| service.status()) })
    }

    fn nothing_to_do(&self, has_passphrase: bool) -> bool {
        let inner = self.inner();
        !inner.signed_in
            || !self.store.unlocked()
            // Nothing useful can happen until the user supplies the other
            // passphrase.
            || (inner.state == SyncState::NeedsPassphrase && !has_passphrase)
    }

    async fn run(self: Arc<Self>, remote_passphrase: Option<String>) -> SyncStatus {
        let has_passphrase = remote_passphrase.is_some();
        if self.nothing_to_do(has_passphrase) {
            return self.status();
        }
        let begun = self.inner().rounds;
        let _running = self.running.lock().await;
        {
            // A round that began after this was asked for has done the work.
            // One with a passphrase is nobody else's to do.
            let inner = self.inner();
            if !has_passphrase
                && inner.rounds > begun
                && let Some(ended) = &inner.last_round
            {
                return ended.clone();
            }
        }
        // Things may have changed while waiting: signed out, or locked.
        if self.nothing_to_do(has_passphrase) {
            return self.status();
        }
        self.inner().rounds += 1;
        let status = self.round(remote_passphrase).await;
        self.inner().last_round = Some(status.clone());
        status
    }

    async fn round(&self, remote_passphrase: Option<String>) -> SyncStatus {
        self.publish(SyncState::Syncing, None);
        let options = SyncOptions {
            remote_passphrase,
            overwrite_unreadable: self.inner().persisted.overwrite_unreadable,
        };
        let mut outcome = sync_once(&self.store, self.backend.as_ref(), &options).await;
        if matches!(outcome, Ok(SyncOutcome::Ok)) {
            {
                let mut inner = self.inner();
                inner.persisted.last_sync_at = Some(now_ms());
                inner.persisted.overwrite_unreadable = false;
            }
            outcome = self.save().await.map(|()| SyncOutcome::Ok);
        }
        match outcome {
            Ok(SyncOutcome::Ok) => self.publish(SyncState::Idle, None),
            Ok(SyncOutcome::NeedsPassphrase) => self.publish(SyncState::NeedsPassphrase, None),
            Err(err) => {
                if err.code == "SIGNED_OUT" {
                    {
                        let mut inner = self.inner();
                        inner.signed_in = false;
                        inner.persisted.account = None;
                    }
                    let _ = self.save().await;
                }
                if err.code == "WRONG_PASSPHRASE" {
                    self.publish(
                        SyncState::NeedsPassphrase,
                        Some("That passphrase does not open the copy in Google Drive.".into()),
                    );
                } else {
                    self.publish(SyncState::Error, Some(err.message));
                }
            }
        }
        self.status()
    }

    /// Changing the passphrase re-encrypts the vault under a new key. Other
    /// devices' edits are pulled in first, then the remote copy is replaced.
    pub async fn change_passphrase(self: &Arc<Self>, current: &str, next: &str) -> Result<()> {
        if self.inner().signed_in {
            self.store.verify_passphrase(current).await?;
            let before = self.sync_now(None).await;
            if before.state != SyncState::Idle {
                let why = before
                    .error
                    .unwrap_or_else(|| before.state.as_str().to_owned());
                return Err(AppError::new(
                    "SYNC_FIRST",
                    format!("Sync has to succeed before the passphrase can change ({why})."),
                ));
            }
            self.inner().persisted.overwrite_unreadable = true;
            self.save().await?;
        }
        // The `Changed` event from the store schedules the upload.
        self.store.change_passphrase(current, next).await
    }

    /// First run on a new device: download the vault and open it with its passphrase.
    pub async fn restore(&self, passphrase: &str, remember: bool) -> Result<()> {
        if !self.inner().signed_in {
            return Err(AppError::new("SIGNED_OUT", "Sign in to Google first."));
        }
        let Some(remote) = self.backend.read().await? else {
            return Err(AppError::new(
                "NO_REMOTE",
                "There is no Soffy vault in this Google account yet.",
            ));
        };
        self.store
            .adopt(&remote.content, passphrase, remember)
            .await
    }

    /// An edit was made: sync once things have been quiet for a moment.
    fn schedule(self: &Arc<Self>) {
        let service = Arc::downgrade(self);
        let debounce = self.spawn(async move {
            tokio::time::sleep(DEBOUNCE).await;
            if let Some(service) = service.upgrade() {
                service.sync_in_background();
            }
        });
        if let Some(previous) = self.tasks().debounce.replace(debounce) {
            previous.abort();
        }
    }

    fn publish(&self, state: SyncState, error: Option<String>) {
        {
            let mut inner = self.inner();
            inner.state = state;
            inner.error = error;
        }
        let _ = self.statuses.send(self.status());
    }

    async fn save(&self) -> Result<()> {
        let text = serde_json::to_string(&self.inner().persisted)
            .expect("the sync state always serializes");
        write_private(&self.state_file, text)
            .await
            .map_err(|err| AppError::new("IO", format!("Could not save the sync state: {err}")))
    }
}

impl Drop for SyncService {
    fn drop(&mut self) {
        self.dispose();
    }
}
