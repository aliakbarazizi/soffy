use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::ChannelMsg;
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::connect::{Connection, Prompter, connect};
use super::os::detect_os;
use crate::error::{AppError, Result, invalid};
use crate::events::{Emit, Event};
use crate::vault::VaultStore;
use crate::vault::records::set_host_os;

/// Output that follows other output this closely is gathered into one piece,
/// to keep the traffic to the web view cheap. What arrives after a quiet
/// moment goes out at once, so a typed letter is echoed without a wait.
const FLUSH_AFTER: Duration = Duration::from_millis(4);

enum Input {
    Data(Vec<u8>),
    Resize { cols: u32, rows: u32 },
}

#[derive(Default)]
struct Session {
    closed: AtomicBool,
    input: Mutex<Option<mpsc::UnboundedSender<Input>>>,
    connection: Mutex<Option<Arc<Connection>>>,
}

struct Inner {
    store: Arc<VaultStore>,
    prompter: Arc<dyn Prompter>,
    emit: Emit,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Interactive shells, one SSH connection per terminal tab.
#[derive(Clone)]
pub struct TerminalManager {
    inner: Arc<Inner>,
}

impl TerminalManager {
    pub fn new(store: Arc<VaultStore>, prompter: Arc<dyn Prompter>, emit: Emit) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                prompter,
                emit,
                sessions: Mutex::default(),
            }),
        }
    }

    pub async fn open(&self, session_id: &str, host_id: &str, cols: u32, rows: u32) -> Result<()> {
        let session = Arc::new(Session::default());
        {
            let mut sessions = lock(&self.inner.sessions);
            if sessions.contains_key(session_id) {
                return Err(invalid("This terminal is already open."));
            }
            sessions.insert(session_id.to_owned(), session.clone());
        }

        let opened = self.start(session_id, host_id, cols, rows, &session).await;
        if opened.is_err() {
            self.inner.forget(session_id, &session);
        }
        opened
    }

    async fn start(
        &self,
        session_id: &str,
        host_id: &str,
        cols: u32,
        rows: u32,
        session: &Arc<Session>,
    ) -> Result<()> {
        let inner = &self.inner;
        let on_phase = {
            let (emit, session, session_id) =
                (inner.emit.clone(), session.clone(), session_id.to_owned());
            Arc::new(move |stage| {
                if !session.closed.load(Ordering::Relaxed) {
                    emit(Event::TermPhase {
                        session_id: session_id.clone(),
                        stage,
                    });
                }
            })
        };
        let connection =
            Arc::new(connect(&inner.store, host_id, &inner.prompter, Some(on_phase)).await?);
        // The tab was closed while the connection was being made.
        if session.closed.load(Ordering::Relaxed) {
            return Ok(());
        }
        *lock(&session.connection) = Some(connection.clone());

        let ssh = |err: russh::Error| AppError::new("SSH_ERROR", err.to_string());
        let mut channel = connection
            .handle()
            .channel_open_session()
            .await
            .map_err(ssh)?;
        if connection.host.agent_forwarding {
            let _ = channel.agent_forward(false).await;
        }
        for var in &connection.host.env {
            // Servers only take the variables their AcceptEnv allows.
            let _ = channel
                .set_env(false, var.name.as_str(), var.value.as_str())
                .await;
        }
        channel
            .request_pty(false, "xterm-256color", cols.max(2), rows.max(2), 0, 0, &[])
            .await
            .map_err(ssh)?;
        channel.request_shell(true).await.map_err(ssh)?;
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => break,
                Some(ChannelMsg::Failure) | None => {
                    return Err(AppError::new(
                        "SSH_ERROR",
                        "The server refused to start a shell.",
                    ));
                }
                Some(_) => {}
            }
        }
        if session.closed.load(Ordering::Relaxed) {
            return Ok(());
        }

        let (mut output, input) = channel.split();
        let (sender, mut typed) = mpsc::unbounded_channel();
        let startup = connection.host.startup_command.trim();
        if !startup.is_empty() {
            let _ = sender.send(Input::Data(format!("{startup}\n").into_bytes()));
        }
        *lock(&session.input) = Some(sender);

        // Keystrokes and resizes, in the order they were made.
        tokio::spawn(async move {
            while let Some(action) = typed.recv().await {
                let sent = match action {
                    Input::Data(data) => input.data_bytes(data).await,
                    Input::Resize { cols, rows } => input.window_change(cols, rows, 0, 0).await,
                };
                if sent.is_err() {
                    break;
                }
            }
        });

        let (task_inner, task_session, task_id, lost) = (
            inner.clone(),
            session.clone(),
            session_id.to_owned(),
            connection.closed(),
        );
        tokio::spawn(async move {
            let mut pending: Vec<u8> = Vec::new();
            let mut flush_at: Option<Instant> = None;
            let mut gather_until = Instant::now();
            let mut ended_by_server = false;
            loop {
                let flush = async {
                    match flush_at {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    message = output.wait() => match message {
                        Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                            pending.extend_from_slice(&data);
                            let now = Instant::now();
                            if flush_at.is_none() && now >= gather_until {
                                task_inner.output(&task_session, &task_id, &mut pending);
                                gather_until = now + FLUSH_AFTER;
                            } else {
                                flush_at.get_or_insert(gather_until);
                            }
                        }
                        Some(ChannelMsg::Close) => {
                            ended_by_server = true;
                            break;
                        }
                        Some(_) => {}
                        None => break,
                    },
                    () = flush => {
                        flush_at = None;
                        gather_until = Instant::now() + FLUSH_AFTER;
                        task_inner.output(&task_session, &task_id, &mut pending);
                    }
                }
            }
            task_inner.output(&task_session, &task_id, &mut pending);
            // The shell ending is no error; the connection going away is.
            let reason = if ended_by_server {
                None
            } else {
                let told = tokio::time::timeout(Duration::from_secs(2), lost).await;
                Some(
                    told.ok()
                        .flatten()
                        .unwrap_or_else(|| "The connection was lost.".into()),
                )
            };
            task_inner.finish(&task_id, &task_session, reason);
        });

        // Once per host: find out what it runs, so the UI can show its logo.
        if connection.host.os.is_none() {
            let (store, session, host_id) =
                (inner.store.clone(), session.clone(), host_id.to_owned());
            tokio::spawn(async move {
                if let Some(os) = detect_os(&connection).await
                    && !session.closed.load(Ordering::Relaxed)
                {
                    let _ = set_host_os(&store, &host_id, &os).await;
                }
            });
        }
        Ok(())
    }

    pub fn write(&self, session_id: &str, data: &str) {
        self.inner
            .send(session_id, Input::Data(data.as_bytes().to_vec()));
    }

    pub fn resize(&self, session_id: &str, cols: u32, rows: u32) {
        if cols > 1 && rows > 1 {
            self.inner.send(session_id, Input::Resize { cols, rows });
        }
    }

    pub fn close(&self, session_id: &str) {
        let session = lock(&self.inner.sessions).remove(session_id);
        if let Some(session) = session {
            session.shut();
        }
    }

    pub fn close_all(&self) {
        let sessions: Vec<_> = lock(&self.inner.sessions).drain().collect();
        for (_, session) in sessions {
            session.shut();
        }
    }
}

impl Session {
    fn shut(&self) {
        self.closed.store(true, Ordering::Relaxed);
        lock(&self.input).take();
        if let Some(connection) = lock(&self.connection).take() {
            connection.end();
        }
    }
}

impl Inner {
    fn send(&self, session_id: &str, action: Input) {
        let session = lock(&self.sessions).get(session_id).cloned();
        if let Some(sender) = session.and_then(|s| lock(&s.input).clone()) {
            let _ = sender.send(action);
        }
    }

    fn output(&self, session: &Session, session_id: &str, pending: &mut Vec<u8>) {
        if pending.is_empty() || session.closed.load(Ordering::Relaxed) {
            pending.clear();
            return;
        }
        let data = std::mem::take(pending);
        (self.emit)(Event::TermData {
            session_id: session_id.to_owned(),
            data,
        });
    }

    /// Drops the session if it is still the one registered under this id.
    fn forget(&self, session_id: &str, session: &Arc<Session>) -> bool {
        let mut sessions = lock(&self.sessions);
        let ours = sessions
            .get(session_id)
            .is_some_and(|s| Arc::ptr_eq(s, session));
        if ours {
            sessions.remove(session_id);
        }
        drop(sessions);
        let was_open = !session.closed.load(Ordering::Relaxed);
        session.shut();
        ours && was_open
    }

    fn finish(&self, session_id: &str, session: &Arc<Session>, reason: Option<String>) {
        if self.forget(session_id, session) {
            (self.emit)(Event::TermExit {
                session_id: session_id.to_owned(),
                reason,
            });
        }
    }
}
