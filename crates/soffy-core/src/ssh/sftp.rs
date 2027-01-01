use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::StatusCode;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use super::connect::{BoxFuture, Connection, Prompter, connect};
use crate::error::{AppError, Result, invalid};
use crate::events::{Emit, Event};
use crate::types::{RemoteEntry, RemoteRef, Transfer, TransferDirection, TransferState};
use crate::vault::VaultStore;

const MAX_ACTIVE_TRANSFERS: usize = 3;
// A server decides what a folder listing says. These stop one that never ends.
const MAX_DOWNLOAD_DEPTH: usize = 64;
const MAX_DOWNLOAD_FILES: usize = 100_000;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);
const CHUNK: usize = 64 * 1024;

const WINDOWS_DEVICES: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// A name the server sent is only used locally if it is a plain file name.
/// On Windows, characters and names the system gives a special meaning (a
/// colon, NUL, a trailing dot) are replaced, so the file is still downloaded.
pub fn safe_local_name(name: &str, windows: bool) -> Option<String> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
        return None;
    }
    if !windows {
        return Some(name.to_owned());
    }
    let mut safe: String = name
        .chars()
        .map(|c| {
            if "<>:\"|?*".contains(c) || ('\u{1}'..='\u{1f}').contains(&c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let kept = safe.trim_end_matches(['.', ' ']).len();
    let trailing = safe.len() - kept;
    safe.truncate(kept);
    safe.push_str(&"_".repeat(trailing));
    let stem = safe.split('.').next().unwrap_or("").to_lowercase();
    if WINDOWS_DEVICES.contains(&stem.as_str()) {
        safe.insert(0, '_');
    }
    Some(safe)
}

/// The path itself, or the first `name (n).ext` next to it that is free.
fn free_path(target: PathBuf) -> PathBuf {
    if !target.exists() {
        return target;
    }
    let stem = target
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let extension = target
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()));
    (1..)
        .map(|n| {
            target.with_file_name(format!(
                "{stem} ({n}){}",
                extension.as_deref().unwrap_or("")
            ))
        })
        .find(|candidate| !candidate.exists())
        .expect("a free name exists")
}

/// Remote paths always use `/`, whatever this device uses.
fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

fn base_name(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
}

fn sftp_error(err: SftpError, what: &str) -> AppError {
    let detail = match &err {
        SftpError::Status(status) if status.status_code == StatusCode::NoSuchFile => {
            "no such file.".to_owned()
        }
        SftpError::Status(status) if status.status_code == StatusCode::PermissionDenied => {
            "permission denied.".to_owned()
        }
        SftpError::Status(status) if !status.error_message.is_empty() => {
            status.error_message.clone()
        }
        other => other.to_string(),
    };
    AppError::new("SFTP", format!("{what}: {detail}"))
}

fn local_error(err: std::io::Error, what: &Path) -> AppError {
    AppError::new("SFTP", format!("{}: {err}", what.display()))
}

struct Session {
    connection: Arc<Connection>,
    sftp: Arc<SftpSession>,
}

#[derive(Default)]
struct State {
    sessions: HashMap<String, Arc<Session>>,
    transfers: HashMap<String, Transfer>,
    queue: VecDeque<Transfer>,
    active: usize,
}

struct Inner {
    store: Arc<VaultStore>,
    prompter: Arc<dyn Prompter>,
    emit: Emit,
    state: Mutex<State>,
}

/// File browsing and transfers, one SSH connection per SFTP tab.
#[derive(Clone)]
pub struct SftpManager {
    inner: Arc<Inner>,
}

impl SftpManager {
    pub fn new(store: Arc<VaultStore>, prompter: Arc<dyn Prompter>, emit: Emit) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                prompter,
                emit,
                state: Mutex::default(),
            }),
        }
    }

    /// Connects and starts SFTP; resolves with the folder the session starts in.
    pub async fn open(&self, session_id: &str, host_id: &str) -> Result<String> {
        if self.inner.state().sessions.contains_key(session_id) {
            return Err(invalid("This SFTP session is already open."));
        }
        let connection =
            Arc::new(connect(&self.inner.store, host_id, &self.inner.prompter, None).await?);
        let started = async {
            let channel = connection
                .handle()
                .channel_open_session()
                .await
                .map_err(|e| e.to_string())?;
            channel
                .request_subsystem(true, "sftp")
                .await
                .map_err(|e| e.to_string())?;
            let sftp = SftpSession::new(channel.into_stream())
                .await
                .map_err(|e| e.to_string())?;
            let home = sftp.canonicalize(".").await.map_err(|e| e.to_string())?;
            Ok::<_, String>((sftp, home))
        };
        let (sftp, home) = started.await.map_err(|err| {
            AppError::new(
                "SFTP",
                format!("Could not start SFTP on {}: {err}", connection.host.label),
            )
        })?;

        let session = Arc::new(Session {
            connection: connection.clone(),
            sftp: Arc::new(sftp),
        });
        self.inner
            .state()
            .sessions
            .insert(session_id.to_owned(), session.clone());

        let (inner, session_id, closed) = (
            self.inner.clone(),
            session_id.to_owned(),
            connection.closed(),
        );
        tokio::spawn(async move {
            closed.await;
            let mut state = inner.state();
            if state
                .sessions
                .get(&session_id)
                .is_some_and(|s| Arc::ptr_eq(s, &session))
            {
                state.sessions.remove(&session_id);
            }
        });
        Ok(home)
    }

    pub async fn list(&self, session_id: &str, dir: &str) -> Result<Vec<RemoteEntry>> {
        let sftp = self.inner.sftp(session_id)?;
        let listing = sftp
            .read_dir(dir)
            .await
            .map_err(|err| sftp_error(err, dir))?;

        let mut entries: Vec<RemoteEntry> = listing
            .map(|entry| {
                let name = entry.file_name();
                let attrs = entry.metadata();
                RemoteEntry {
                    path: join(dir, &name),
                    name,
                    is_dir: attrs.file_type().is_dir(),
                    is_link: attrs.file_type().is_symlink(),
                    size: attrs.size.unwrap_or(0),
                    mtime: u64::from(attrs.mtime.unwrap_or(0)) * 1000,
                    mode: attrs.permissions.unwrap_or(0) & 0o7777,
                }
            })
            .collect();

        // Follow links so a link to a folder can be opened like one. A
        // broken link stays listed as a file.
        for entry in entries.iter_mut().filter(|e| e.is_link) {
            if let Ok(target) = sftp.metadata(entry.path.as_str()).await {
                entry.is_dir = target.file_type().is_dir();
                entry.size = target.size.unwrap_or(0);
            }
        }

        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(entries)
    }

    pub async fn mkdir(&self, session_id: &str, dir: &str) -> Result<()> {
        let sftp = self.inner.sftp(session_id)?;
        sftp.create_dir(dir)
            .await
            .map_err(|err| sftp_error(err, dir))
    }

    pub async fn rename(&self, session_id: &str, from: &str, to: &str) -> Result<()> {
        let sftp = self.inner.sftp(session_id)?;
        if sftp.symlink_metadata(to).await.is_ok() {
            return Err(AppError::new(
                "SFTP",
                format!("{} already exists.", base_name(to)),
            ));
        }
        sftp.rename(from, to)
            .await
            .map_err(|err| sftp_error(err, from))
    }

    pub async fn remove(&self, session_id: &str, entries: &[RemoteRef]) -> Result<()> {
        let sftp = self.inner.sftp(session_id)?;
        for entry in entries {
            remove_tree(&sftp, &entry.path)
                .await
                .map_err(|err| sftp_error(err, &entry.path))?;
        }
        Ok(())
    }

    pub async fn upload(
        &self,
        session_id: &str,
        local_paths: &[String],
        remote_dir: &str,
    ) -> Result<()> {
        let sftp = self.inner.sftp(session_id)?;
        for local_path in local_paths {
            let local = Path::new(local_path);
            let Some(name) = local.file_name() else {
                continue;
            };
            let remote = join(remote_dir, &name.to_string_lossy());
            let stat = tokio::fs::metadata(local)
                .await
                .map_err(|e| local_error(e, local))?;
            if stat.is_dir() {
                self.upload_tree(session_id, &sftp, local, &remote).await?;
            } else if stat.is_file() {
                self.inner.enqueue(
                    session_id,
                    TransferDirection::Upload,
                    local,
                    &remote,
                    stat.len(),
                );
            }
        }
        Ok(())
    }

    fn upload_tree<'a>(
        &'a self,
        session_id: &'a str,
        sftp: &'a SftpSession,
        local_dir: &'a Path,
        remote_dir: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            // Fails when the folder is already there, which is fine.
            let _ = sftp.create_dir(remote_dir).await;
            let mut children = tokio::fs::read_dir(local_dir)
                .await
                .map_err(|e| local_error(e, local_dir))?;
            while let Some(child) = children
                .next_entry()
                .await
                .map_err(|e| local_error(e, local_dir))?
            {
                let local = child.path();
                let remote = join(remote_dir, &child.file_name().to_string_lossy());
                let kind = child
                    .file_type()
                    .await
                    .map_err(|e| local_error(e, &local))?;
                if kind.is_dir() {
                    self.upload_tree(session_id, sftp, &local, &remote).await?;
                } else if kind.is_file() {
                    let size = child
                        .metadata()
                        .await
                        .map_err(|e| local_error(e, &local))?
                        .len();
                    self.inner.enqueue(
                        session_id,
                        TransferDirection::Upload,
                        &local,
                        &remote,
                        size,
                    );
                }
            }
            Ok(())
        })
    }

    pub async fn download(
        &self,
        session_id: &str,
        entries: &[RemoteRef],
        local_dir: &Path,
    ) -> Result<()> {
        let sftp = self.inner.sftp(session_id)?;
        for entry in entries {
            let Some(name) = safe_local_name(&entry.name, cfg!(windows)) else {
                continue;
            };
            let local = free_path(local_dir.join(name));
            let stat = sftp
                .metadata(entry.path.as_str())
                .await
                .map_err(|err| sftp_error(err, &entry.path))?;
            if stat.file_type().is_dir() {
                let mut seen = Seen::default();
                self.download_tree(session_id, &sftp, &entry.path, &local, &mut seen)
                    .await?;
            } else {
                let size = stat.size.unwrap_or(0);
                self.inner.enqueue(
                    session_id,
                    TransferDirection::Download,
                    &local,
                    &entry.path,
                    size,
                );
            }
        }
        Ok(())
    }

    fn download_tree<'a>(
        &'a self,
        session_id: &'a str,
        sftp: &'a SftpSession,
        remote_dir: &'a str,
        local_dir: &'a Path,
        seen: &'a mut Seen,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if seen.depth > MAX_DOWNLOAD_DEPTH {
                return Err(AppError::new(
                    "SFTP",
                    format!("{remote_dir}: folders are nested too deeply to download."),
                ));
            }
            tokio::fs::create_dir_all(local_dir)
                .await
                .map_err(|e| local_error(e, local_dir))?;
            let children = sftp
                .read_dir(remote_dir)
                .await
                .map_err(|err| sftp_error(err, remote_dir))?;
            for child in children {
                let remote_name = child.file_name();
                let Some(name) = safe_local_name(&remote_name, cfg!(windows)) else {
                    continue;
                };
                let remote = join(remote_dir, &remote_name);
                let local = local_dir.join(name);
                let kind = child.file_type();
                if kind.is_dir() {
                    seen.depth += 1;
                    self.download_tree(session_id, sftp, &remote, &local, seen)
                        .await?;
                    seen.depth -= 1;
                } else if !kind.is_symlink() {
                    seen.files += 1;
                    if seen.files > MAX_DOWNLOAD_FILES {
                        return Err(AppError::new(
                            "SFTP",
                            "That folder holds too many files to download in one go.",
                        ));
                    }
                    let size = child.metadata().size.unwrap_or(0);
                    self.inner.enqueue(
                        session_id,
                        TransferDirection::Download,
                        &local,
                        &remote,
                        size,
                    );
                }
            }
            Ok(())
        })
    }

    pub fn close(&self, session_id: &str) {
        let session = self.inner.state().sessions.remove(session_id);
        if let Some(session) = session {
            session.connection.end();
        }
    }

    pub fn close_all(&self) {
        let sessions: Vec<_> = self.inner.state().sessions.drain().collect();
        for (_, session) in sessions {
            session.connection.end();
        }
    }

    /// Forgets finished and failed transfers.
    pub fn clear_finished(&self) {
        self.inner
            .state()
            .transfers
            .retain(|_, t| !matches!(t.state, TransferState::Done | TransferState::Error));
        (self.inner.emit)(Event::SftpTransfersCleared);
    }
}

#[derive(Default)]
struct Seen {
    depth: usize,
    files: usize,
}

/// Links are removed themselves; what they point to is left alone.
fn remove_tree<'a>(
    sftp: &'a SftpSession,
    target: &'a str,
) -> BoxFuture<'a, std::result::Result<(), SftpError>> {
    Box::pin(async move {
        if !sftp.symlink_metadata(target).await?.file_type().is_dir() {
            return sftp.remove_file(target).await;
        }
        for child in sftp.read_dir(target).await? {
            remove_tree(sftp, &join(target, &child.file_name())).await?;
        }
        sftp.remove_dir(target).await
    })
}

impl Inner {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn sftp(&self, session_id: &str) -> Result<Arc<SftpSession>> {
        self.state()
            .sessions
            .get(session_id)
            .map(|s| s.sftp.clone())
            .ok_or_else(|| {
                AppError::new("SFTP_CLOSED", "This SFTP session is no longer connected.")
            })
    }

    fn enqueue(
        self: &Arc<Self>,
        session_id: &str,
        direction: TransferDirection,
        local: &Path,
        remote: &str,
        size: u64,
    ) {
        let transfer = Transfer {
            id: Uuid::new_v4().to_string(),
            session_id: session_id.to_owned(),
            direction,
            name: base_name(remote).to_owned(),
            local_path: local.to_string_lossy().into_owned(),
            remote_path: remote.to_owned(),
            size,
            transferred: 0,
            state: TransferState::Queued,
            error: None,
        };
        {
            let mut state = self.state();
            state
                .transfers
                .insert(transfer.id.clone(), transfer.clone());
            state.queue.push_back(transfer.clone());
        }
        (self.emit)(Event::SftpTransfer(transfer));
        self.pump();
    }

    fn pump(self: &Arc<Self>) {
        loop {
            let next = {
                let mut state = self.state();
                if state.active >= MAX_ACTIVE_TRANSFERS {
                    return;
                }
                let Some(next) = state.queue.pop_front() else {
                    return;
                };
                state.active += 1;
                next
            };
            let inner = self.clone();
            tokio::spawn(async move {
                inner.run(next).await;
                inner.state().active -= 1;
                inner.pump();
            });
        }
    }

    /// Records where a transfer stands and tells the UI, unless it was
    /// cleared from the list meanwhile.
    fn publish(&self, transfer: &Transfer) {
        if let Some(stored) = self.state().transfers.get_mut(&transfer.id) {
            *stored = transfer.clone();
        }
        (self.emit)(Event::SftpTransfer(transfer.clone()));
    }

    async fn run(&self, mut transfer: Transfer) {
        let Ok(sftp) = self.sftp(&transfer.session_id) else {
            transfer.state = TransferState::Error;
            transfer.error = Some("The session was closed.".into());
            return self.publish(&transfer);
        };

        transfer.state = TransferState::Active;
        self.publish(&transfer);

        match self.copy(&sftp, &mut transfer).await {
            Ok(()) => {
                transfer.transferred = transfer.size;
                transfer.state = TransferState::Done;
            }
            Err(err) => {
                transfer.state = TransferState::Error;
                transfer.error = Some(err);
            }
        }
        self.publish(&transfer);
    }

    async fn copy(
        &self,
        sftp: &SftpSession,
        transfer: &mut Transfer,
    ) -> std::result::Result<(), String> {
        let text = |err: std::io::Error| err.to_string();
        let local = PathBuf::from(&transfer.local_path);
        let mut buffer = vec![0u8; CHUNK];
        let mut last_emit = Instant::now();
        let mut total = 0u64;

        macro_rules! pipe {
            ($from:expr, $to:expr) => {
                loop {
                    let read = $from.read(&mut buffer).await.map_err(text)?;
                    if read == 0 {
                        break;
                    }
                    $to.write_all(&buffer[..read]).await.map_err(text)?;
                    total += read as u64;
                    transfer.transferred = total;
                    if last_emit.elapsed() >= PROGRESS_INTERVAL {
                        last_emit = Instant::now();
                        self.publish(transfer);
                    }
                }
            };
        }

        if transfer.direction == TransferDirection::Upload {
            let mut from = tokio::fs::File::open(&local).await.map_err(text)?;
            let mut to = sftp
                .create(transfer.remote_path.as_str())
                .await
                .map_err(|e| e.to_string())?;
            pipe!(from, to);
            // Waits for the server to confirm every write and the close.
            to.shutdown().await.map_err(text)?;
        } else {
            if let Some(parent) = local.parent() {
                tokio::fs::create_dir_all(parent).await.map_err(text)?;
            }
            let mut from = sftp
                .open(transfer.remote_path.as_str())
                .await
                .map_err(|e| e.to_string())?;
            let mut to = tokio::fs::File::create(&local).await.map_err(text)?;
            pipe!(from, to);
            to.flush().await.map_err(text)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_never_lead_outside_the_folder_being_downloaded_into() {
        for name in ["", ".", "..", "../up", "a/b", "a\\b", "nul\0"] {
            assert_eq!(safe_local_name(name, false), None);
            assert_eq!(safe_local_name(name, true), None);
        }
    }

    #[test]
    fn names_are_used_as_they_are_on_macos_and_linux() {
        for name in [
            "notes.txt",
            "log 12:30.txt",
            "CON",
            "ends with dot.",
            ".hidden",
            "a*b?",
        ] {
            assert_eq!(safe_local_name(name, false).as_deref(), Some(name));
        }
    }

    #[test]
    fn names_lose_what_windows_gives_a_special_meaning_and_are_still_downloaded() {
        let win = |name: &str| safe_local_name(name, true).unwrap();
        assert_eq!(win("notes.txt"), "notes.txt");
        assert_eq!(win("log 12:30.txt"), "log 12_30.txt");
        assert_eq!(win("file.txt:hidden-stream"), "file.txt_hidden-stream");
        assert_eq!(win("a<b>c\"d|e?f*g"), "a_b_c_d_e_f_g");
        assert_eq!(win("ends with dot."), "ends with dot_");
        assert_eq!(win("ends with space "), "ends with space_");
        for device in ["CON", "nul", "NUL.txt", "com1", "LPT9.log", "aux.tar.gz"] {
            assert_eq!(win(device), format!("_{device}"));
        }
        assert_eq!(win("aux."), "aux_"); // no longer a device name
        assert_eq!(win("console.log"), "console.log");
        assert_eq!(win("com10"), "com10");
    }

    #[test]
    fn remote_paths_are_joined_with_slashes() {
        assert_eq!(join("/", "etc"), "/etc");
        assert_eq!(join("/home/me", "notes.txt"), "/home/me/notes.txt");
        assert_eq!(base_name("/home/me/notes.txt"), "notes.txt");
        assert_eq!(base_name("/home/me/folder/"), "folder");
    }

    #[test]
    fn a_download_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        assert_eq!(free_path(file.clone()), file);
        std::fs::write(&file, "x").unwrap();
        assert_eq!(free_path(file.clone()), dir.path().join("notes (1).txt"));
        std::fs::write(dir.path().join("notes (1).txt"), "x").unwrap();
        assert_eq!(free_path(file), dir.path().join("notes (2).txt"));
        std::fs::write(dir.path().join(".hidden"), "x").unwrap();
        assert_eq!(
            free_path(dir.path().join(".hidden")),
            dir.path().join(".hidden (1)")
        );
    }
}
