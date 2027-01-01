use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse, Msg};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::AgentClient;
use russh::keys::{
    Algorithm, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate,
};
use russh::{Channel, ChannelMsg, Disconnect, MethodKind, MethodSet};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use super::keys::{fingerprint, parse_private_key};
use crate::error::{AppError, Result, cancelled, invalid, not_found};
use crate::types::{
    AuthMethod, ConnectStage, FromServer, Host, HostKeyRequest, InputRequest, PromptField,
};
use crate::vault::VaultStore;
use crate::vault::records::{known_host_id, trust_host_key};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Questions that can come up while connecting; answered by the UI.
pub trait Prompter: Send + Sync {
    /// Resolves None when the person cancels.
    fn input(&self, request: InputRequest) -> BoxFuture<'_, Option<Vec<String>>>;
    fn host_key(&self, request: HostKeyRequest) -> BoxFuture<'_, bool>;
}

pub type OnPhase = Arc<dyn Fn(ConnectStage) + Send + Sync>;

/// Text from a server, without control characters.
fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(*c as u32, 0..=8 | 0x0b..=0x1f | 0x7f..=0x9f))
        .collect::<String>()
        .trim()
        .to_owned()
}

fn truncated(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// The handshake clock. It stops while a question is on screen: time the
/// person spends reading must not count against the server.
struct Clock {
    limit: Duration,
    deadline: watch::Sender<Option<Instant>>,
}

impl Clock {
    fn new(limit: Duration) -> Self {
        Self {
            limit,
            deadline: watch::channel(None).0,
        }
    }

    fn start(&self) {
        self.deadline
            .send_replace(Some(Instant::now() + self.limit));
    }

    fn stop(&self) {
        self.deadline.send_replace(None);
    }

    async fn ask<T>(&self, question: impl Future<Output = T>) -> T {
        self.stop();
        let answer = question.await;
        self.start();
        answer
    }

    async fn expired(&self) {
        let mut deadline = self.deadline.subscribe();
        loop {
            let at = *deadline.borrow_and_update();
            match at {
                Some(at) => tokio::select! {
                    () = tokio::time::sleep_until(at) => return,
                    _ = deadline.changed() => {}
                },
                None => {
                    let _ = deadline.changed().await;
                }
            }
        }
    }
}

/// What the session task and the `Connection` both need to see.
struct Shared {
    closed: watch::Sender<bool>,
    /// Why the connection ended, when it did not end on our request.
    reason: Mutex<Option<String>>,
    /// `end()` was called: whatever follows is not worth reporting.
    ended: AtomicBool,
    host_key_declined: AtomicBool,
    /// Where channels of a remote (-R) forward are handed to.
    forwarded: Mutex<Option<mpsc::UnboundedSender<Channel<Msg>>>>,
    agent_forwarding: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub struct ClientHandler {
    store: Arc<VaultStore>,
    prompter: Arc<dyn Prompter>,
    clock: Arc<Clock>,
    address: String,
    port: u16,
    shared: Arc<Shared>,
}

// The session task owns the handler, so this runs exactly when it ends.
impl Drop for ClientHandler {
    fn drop(&mut self) {
        self.shared.closed.send_replace(true);
    }
}

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> std::result::Result<bool, Self::Error> {
        let key = match server_public_key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(cert) => {
                PublicKey::new(cert.public_key().clone(), "")
            }
        };
        let fingerprint = fingerprint(&key);
        let key_type = key.algorithm().as_str().to_owned();
        let id = known_host_id(&self.address, self.port);
        let known = self
            .store
            .read(|data| {
                data.known_hosts
                    .iter()
                    .find(|k| k.id == id)
                    .map(|k| k.fingerprint.clone())
            })
            .unwrap_or(None);
        if known.as_deref() == Some(fingerprint.as_str()) {
            return Ok(true);
        }

        let request = HostKeyRequest {
            host: self.address.clone(),
            port: self.port,
            key_type: key_type.clone(),
            fingerprint: fingerprint.clone(),
            previous_fingerprint: known,
        };
        let trusted = self.clock.ask(self.prompter.host_key(request)).await
            && trust_host_key(&self.store, &id, &key_type, &fingerprint)
                .await
                .is_ok();
        if !trusted {
            self.shared.host_key_declined.store(true, Ordering::Relaxed);
        }
        Ok(trusted)
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<Msg>,
        _connected_address: &str,
        _connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        // Dropping `reply` refuses the channel: nobody asked for a forward.
        let receiver = lock(&self.shared.forwarded).clone();
        if let Some(receiver) = receiver {
            reply.accept().await;
            let _ = receiver.send(channel);
        }
        Ok(())
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        channel: Channel<Msg>,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        if !self.shared.agent_forwarding {
            return Ok(());
        }
        if let Ok(mut agent) = agent::stream().await {
            reply.accept().await;
            tokio::spawn(async move {
                let mut remote = channel.into_stream();
                let _ = tokio::io::copy_bidirectional(&mut remote, &mut agent).await;
            });
        }
        Ok(())
    }

    async fn disconnected(
        &mut self,
        reason: client::DisconnectReason<Self::Error>,
    ) -> std::result::Result<(), Self::Error> {
        match reason {
            client::DisconnectReason::ReceivedDisconnect(info) => {
                let message = plain(&info.message);
                if !message.is_empty() {
                    *lock(&self.shared.reason) = Some(message);
                }
                Ok(())
            }
            client::DisconnectReason::Error(err) => {
                *lock(&self.shared.reason) = Some(match &err {
                    russh::Error::KeepaliveTimeout => "The server stopped answering.".into(),
                    russh::Error::HUP | russh::Error::Disconnect => {
                        "The connection was lost.".into()
                    }
                    other => other.to_string(),
                });
                Err(err)
            }
        }
    }
}

/// The local SSH agent, where there is one.
mod agent {
    use super::*;

    pub trait Duplex: AsyncRead + AsyncWrite + Send + Unpin {}
    impl<T: AsyncRead + AsyncWrite + Send + Unpin> Duplex for T {}

    pub fn location() -> Option<String> {
        if let Some(path) = std::env::var("SSH_AUTH_SOCK")
            .ok()
            .filter(|p| !p.is_empty())
        {
            return Some(path);
        }
        cfg!(windows).then(|| r"\\.\pipe\openssh-ssh-agent".to_owned())
    }

    #[cfg(unix)]
    pub async fn stream() -> std::io::Result<Box<dyn Duplex>> {
        let path = location().ok_or(std::io::ErrorKind::NotFound)?;
        Ok(Box::new(tokio::net::UnixStream::connect(path).await?))
    }

    #[cfg(windows)]
    pub async fn stream() -> std::io::Result<Box<dyn Duplex>> {
        let path = location().ok_or(std::io::ErrorKind::NotFound)?;
        Ok(Box::new(
            tokio::net::windows::named_pipe::ClientOptions::new().open(path)?,
        ))
    }

    pub async fn client() -> std::io::Result<AgentClient<Box<dyn Duplex>>> {
        Ok(AgentClient::connect(stream().await?))
    }
}

/// An authenticated SSH connection. Dropping it closes it, and any jump
/// connections underneath it.
pub struct Connection {
    handle: Arc<Handle<ClientHandler>>,
    pub host: Host,
    shared: Arc<Shared>,
    jump: Option<Arc<Connection>>,
}

impl Connection {
    pub fn handle(&self) -> &Handle<ClientHandler> {
        &self.handle
    }

    /// Closes this connection and any jump connections underneath it.
    pub fn end(&self) {
        self.shared.ended.store(true, Ordering::Relaxed);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let handle = self.handle.clone();
            runtime.spawn(async move {
                let _ = handle.disconnect(Disconnect::ByApplication, "", "en").await;
            });
        }
        if let Some(jump) = &self.jump {
            jump.end();
        }
    }

    pub fn is_closed(&self) -> bool {
        *self.shared.closed.borrow()
    }

    /// Resolves once the connection is gone, with the reason when it was not
    /// ended from this side. Does not borrow the connection.
    pub fn closed(&self) -> impl Future<Output = Option<String>> + Send + 'static {
        let shared = self.shared.clone();
        async move {
            let mut closed = shared.closed.subscribe();
            let _ = closed.wait_for(|closed| *closed).await;
            if shared.ended.load(Ordering::Relaxed) {
                return None;
            }
            lock(&shared.reason).clone()
        }
    }

    /// Receives the channels the server opens for a remote (-R) forward.
    pub fn forwarded_channels(&self) -> mpsc::UnboundedReceiver<Channel<Msg>> {
        let (sender, receiver) = mpsc::unbounded_channel();
        *lock(&self.shared.forwarded) = Some(sender);
        receiver
    }

    /// Opens a channel to `host:port` as seen from the server.
    pub async fn direct_tcpip(
        &self,
        host: &str,
        port: u16,
        origin_address: &str,
        origin_port: u16,
    ) -> std::result::Result<Channel<Msg>, russh::Error> {
        self.handle
            .channel_open_direct_tcpip(
                host,
                u32::from(port),
                origin_address,
                u32::from(origin_port),
            )
            .await
    }

    /// Runs one command and collects what it printed (both streams, up to
    /// `max_output` bytes). The exit status is None when the server gave none.
    pub async fn exec(&self, command: &str, max_output: usize) -> Result<(String, Option<u32>)> {
        let ssh = |err: russh::Error| AppError::new("SSH_ERROR", err.to_string());
        let mut channel = self.handle.channel_open_session().await.map_err(ssh)?;
        if self.host.agent_forwarding {
            let _ = channel.agent_forward(false).await;
        }
        channel.exec(true, command).await.map_err(ssh)?;

        let mut output = Vec::new();
        let mut status = None;
        while let Some(message) = channel.wait().await {
            match message {
                ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                    let room = max_output.saturating_sub(output.len());
                    output.extend_from_slice(&data[..data.len().min(room)]);
                }
                ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                ChannelMsg::Failure => {
                    return Err(AppError::new(
                        "SSH_ERROR",
                        "The server refused to run commands.",
                    ));
                }
                _ => {}
            }
        }
        Ok((String::from_utf8_lossy(&output).into_owned(), status))
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.end();
    }
}

enum Credentials {
    Password(String),
    Key(Box<PrivateKey>),
    Agent,
}

fn describe_io(err: &std::io::Error, host: &Host) -> AppError {
    use std::io::ErrorKind::*;
    let target = format!("{}:{}", host.address, host.port);
    match err.kind() {
        ConnectionRefused => {
            AppError::new("UNREACHABLE", format!("{target} refused the connection."))
        }
        HostUnreachable | NetworkUnreachable => {
            AppError::new("UNREACHABLE", format!("{} is unreachable.", host.address))
        }
        TimedOut => AppError::new("TIMEOUT", format!("Connecting to {target} timed out.")),
        _ => AppError::new("SSH_ERROR", err.to_string()),
    }
}

fn describe(err: russh::Error, host: &Host, shared: &Shared) -> AppError {
    if shared.host_key_declined.load(Ordering::Relaxed) || matches!(err, russh::Error::UnknownKey) {
        return AppError::new(
            "HOST_KEY",
            format!(
                "The host key of {}:{} was not accepted.",
                host.address, host.port
            ),
        );
    }
    match err {
        russh::Error::IO(io) => describe_io(&io, host),
        russh::Error::Disconnect | russh::Error::HUP => {
            AppError::new("SSH_ERROR", "The server closed the connection.")
        }
        other => AppError::new("SSH_ERROR", other.to_string()),
    }
}

async fn dial(host: &Host) -> Result<TcpStream> {
    let unresolved = || AppError::new("UNREACHABLE", format!("Cannot resolve {}.", host.address));
    let addresses: Vec<_> = tokio::net::lookup_host((host.address.as_str(), host.port))
        .await
        .map_err(|_| unresolved())?
        .collect();
    let mut last = None;
    for address in addresses {
        match TcpStream::connect(address).await {
            Ok(stream) => {
                // Keystrokes are tiny packets: do not let them wait for company.
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(err) => last = Some(err),
        }
    }
    Err(last.map_or_else(unresolved, |err| describe_io(&err, host)))
}

fn refused(username: &str, host: &Host) -> AppError {
    AppError::new(
        "AUTH_FAILED",
        format!("{username}@{} refused these credentials.", host.address),
    )
}

struct Login<'a> {
    host: &'a Host,
    username: &'a str,
    prompter: &'a dyn Prompter,
    clock: &'a Clock,
    shared: &'a Shared,
}

impl Login<'_> {
    fn ssh(&self, err: russh::Error) -> AppError {
        describe(err, self.host, self.shared)
    }

    async fn rsa_hash(
        &self,
        handle: &Handle<ClientHandler>,
        algorithm: &Algorithm,
    ) -> Result<Option<russh::keys::HashAlg>> {
        if !matches!(algorithm, Algorithm::Rsa { .. }) {
            return Ok(None);
        }
        // Old servers only know SHA-1 signatures; current ones say what they take.
        Ok(handle
            .best_supported_rsa_hash()
            .await
            .map_err(|e| self.ssh(e))?
            .flatten())
    }

    async fn with_agent(&self, handle: &mut Handle<ClientHandler>) -> Result<AuthResult> {
        let unreachable = || {
            AppError::new(
                "AUTH_FAILED",
                "Could not reach the SSH agent on this device.",
            )
        };
        let mut agent = agent::client().await.map_err(|_| unreachable())?;
        let identities = agent
            .request_identities()
            .await
            .map_err(|_| unreachable())?;
        let mut last = AuthResult::Failure {
            remaining_methods: MethodSet::empty(),
            partial_success: false,
        };
        for identity in identities {
            let AgentIdentity::PublicKey { key, .. } = identity else {
                continue;
            };
            let hash = self.rsa_hash(handle, &key.algorithm()).await?;
            match handle
                .authenticate_publickey_with(self.username, key, hash, &mut agent)
                .await
            {
                Ok(AuthResult::Success) => return Ok(AuthResult::Success),
                Ok(failure) => last = failure,
                // The agent would not sign with this key: try the next one.
                Err(_) => {}
            }
        }
        Ok(last)
    }

    /// Answers the server's questions; a stored password is offered once to
    /// a lone hidden prompt, everything else goes to the person.
    async fn keyboard_interactive(
        &self,
        handle: &mut Handle<ClientHandler>,
        password: Option<&str>,
    ) -> Result<bool> {
        let mut stored_password_tried = false;
        let mut reply = handle
            .authenticate_keyboard_interactive_start(self.username, None)
            .await
            .map_err(|e| self.ssh(e))?;
        loop {
            let (name, instructions, prompts) = match reply {
                KeyboardInteractiveAuthResponse::Success => return Ok(true),
                KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
                KeyboardInteractiveAuthResponse::InfoRequest {
                    name,
                    instructions,
                    prompts,
                } => (name, instructions, prompts),
            };

            let answers = if prompts.is_empty() {
                Vec::new()
            } else if let (Some(password), false, [only]) =
                (password, stored_password_tried, prompts.as_slice())
                && !only.echo
            {
                stored_password_tried = true;
                vec![password.to_owned()]
            } else {
                // Everything the server sent is shown as the server's words,
                // so it cannot pass for a question from Soffy itself.
                let text: Vec<String> = [name.as_str(), instructions.as_str()]
                    .iter()
                    .map(|part| plain(part))
                    .filter(|part| !part.is_empty())
                    .collect();
                let request = InputRequest {
                    title: self.host.label.clone(),
                    message: format!("The server at {} asks:", self.host.address),
                    from_server: Some(FromServer {
                        address: self.host.address.clone(),
                        text: truncated(&text.join("\n"), 600),
                    }),
                    fields: prompts
                        .iter()
                        .take(8)
                        .map(|prompt| {
                            let label = plain(&prompt.prompt);
                            let label =
                                truncated(label.strip_suffix(':').unwrap_or(&label).trim(), 120);
                            PromptField {
                                label: if label.is_empty() {
                                    "Answer".into()
                                } else {
                                    label
                                },
                                secret: !prompt.echo,
                            }
                        })
                        .collect(),
                };
                let mut answers = self
                    .clock
                    .ask(self.prompter.input(request))
                    .await
                    .ok_or_else(cancelled)?;
                // The server expects exactly one answer per question.
                answers.resize(prompts.len(), String::new());
                answers
            };
            reply = handle
                .authenticate_keyboard_interactive_respond(answers)
                .await
                .map_err(|e| self.ssh(e))?;
        }
    }

    async fn run(
        &self,
        handle: &mut Handle<ClientHandler>,
        credentials: Credentials,
    ) -> Result<()> {
        let password = match &credentials {
            Credentials::Password(password) => Some(password.clone()),
            _ => None,
        };
        let result = match credentials {
            Credentials::Password(password) => handle
                .authenticate_password(self.username, password)
                .await
                .map_err(|e| self.ssh(e))?,
            Credentials::Key(key) => {
                let hash = self.rsa_hash(handle, &key.algorithm()).await?;
                handle
                    .authenticate_publickey(
                        self.username,
                        PrivateKeyWithHashAlg::new(Arc::new(*key), hash),
                    )
                    .await
                    .map_err(|e| self.ssh(e))?
            }
            Credentials::Agent => self.with_agent(handle).await?,
        };

        let remaining = match result {
            AuthResult::Success => return Ok(()),
            AuthResult::Failure {
                remaining_methods, ..
            } => remaining_methods,
        };
        // Servers that ask through PAM, or want a second factor after the key.
        if remaining.contains(&MethodKind::KeyboardInteractive)
            && self
                .keyboard_interactive(handle, password.as_deref())
                .await?
        {
            return Ok(());
        }
        Err(refused(self.username, self.host))
    }
}

async fn ask_input(
    prompter: &dyn Prompter,
    host: &Host,
    message: String,
    label: &str,
    secret: bool,
) -> Result<String> {
    let request = InputRequest {
        title: host.label.clone(),
        message,
        fields: vec![PromptField {
            label: label.into(),
            secret,
        }],
        from_server: None,
    };
    let answer = prompter.input(request).await.ok_or_else(cancelled)?;
    Ok(answer.into_iter().next().unwrap_or_default())
}

/// Opens an authenticated SSH connection to a saved host, going through its
/// jump host first when one is set.
pub async fn connect(
    store: &Arc<VaultStore>,
    host_id: &str,
    prompter: &Arc<dyn Prompter>,
    on_phase: Option<OnPhase>,
) -> Result<Connection> {
    connect_via(store, host_id, prompter, on_phase, &mut HashSet::new()).await
}

fn connect_via<'a>(
    store: &'a Arc<VaultStore>,
    host_id: &'a str,
    prompter: &'a Arc<dyn Prompter>,
    on_phase: Option<OnPhase>,
    visited: &'a mut HashSet<String>,
) -> BoxFuture<'a, Result<Connection>> {
    Box::pin(async move {
        let host = store
            .read(|data| data.hosts.iter().find(|h| h.id == host_id).cloned())?
            .ok_or_else(|| not_found("Host"))?;
        if !visited.insert(host_id.to_owned()) {
            return Err(invalid("The jump hosts for this host form a loop."));
        }
        let phase = |stage| {
            if let Some(on_phase) = &on_phase {
                on_phase(stage);
            }
        };

        // From here on, an early return drops `jump`, which closes it.
        let mut jump = None;
        let mut tunnel = None;
        if let Some(jump_id) = &host.jump_host_id {
            phase(ConnectStage::Jump);
            let via = connect_via(store, jump_id, prompter, None, visited).await?;
            let channel = via
                .direct_tcpip(&host.address, host.port, "127.0.0.1", 0)
                .await
                .map_err(|err| {
                    AppError::new(
                        "UNREACHABLE",
                        format!(
                            "{} could not reach {}:{} ({err}).",
                            via.host.label, host.address, host.port
                        ),
                    )
                })?;
            tunnel = Some(channel.into_stream());
            jump = Some(Arc::new(via));
        }

        phase(ConnectStage::Reaching);

        let username = match host.username.as_str() {
            "" => {
                let message = format!("User name for {}", host.address);
                let name = ask_input(prompter.as_ref(), &host, message, "User name", false).await?;
                if name.is_empty() {
                    return Err(cancelled());
                }
                name
            }
            name => name.to_owned(),
        };

        // A password saved earlier is only ever offered to a host that is set
        // to sign in with a password.
        let credentials = match host.auth {
            AuthMethod::Password => Credentials::Password(match &host.password {
                Some(password) if !password.is_empty() => password.clone(),
                _ => {
                    let message = format!("Password for {username}@{}", host.address);
                    ask_input(prompter.as_ref(), &host, message, "Password", true).await?
                }
            }),
            AuthMethod::Key => {
                let key = store
                    .read(|data| {
                        data.keys
                            .iter()
                            .find(|k| Some(&k.id) == host.key_id.as_ref())
                            .cloned()
                    })?
                    .ok_or_else(|| {
                        invalid(format!(
                            "No key is selected for {}, or it was deleted.",
                            host.label
                        ))
                    })?;
                let parsed = match parse_private_key(&key.private_key, key.passphrase.as_deref()) {
                    Err(err) if err.code == "KEY_NEEDS_PASSPHRASE" => {
                        let message = format!("Passphrase for key \"{}\"", key.label);
                        let passphrase =
                            ask_input(prompter.as_ref(), &host, message, "Passphrase", true)
                                .await?;
                        parse_private_key(&key.private_key, Some(&passphrase))
                    }
                    other => other,
                };
                Credentials::Key(Box::new(parsed?))
            }
            AuthMethod::Agent => {
                if agent::location().is_none() {
                    return Err(invalid("No SSH agent is running on this device."));
                }
                Credentials::Agent
            }
        };

        let shared = Arc::new(Shared {
            closed: watch::channel(false).0,
            reason: Mutex::new(None),
            ended: AtomicBool::new(false),
            host_key_declined: AtomicBool::new(false),
            forwarded: Mutex::new(None),
            agent_forwarding: host.agent_forwarding && agent::location().is_some(),
        });
        let clock = Arc::new(Clock::new(Duration::from_secs(
            host.connect_timeout_seconds.into(),
        )));
        let handler = ClientHandler {
            store: store.clone(),
            prompter: prompter.clone(),
            clock: clock.clone(),
            address: host.address.clone(),
            port: host.port,
            shared: shared.clone(),
        };

        let mut config = client::Config::default();
        config.client_id =
            russh::SshId::Standard(concat!("SSH-2.0-Soffy_", env!("CARGO_PKG_VERSION")).into());
        config.keepalive_interval = (host.keep_alive_seconds > 0)
            .then(|| Duration::from_secs(host.keep_alive_seconds.into()));
        config.keepalive_max = 3;
        let config = Arc::new(config);

        let login = Login {
            host: &host,
            username: &username,
            prompter: prompter.as_ref(),
            clock: &clock,
            shared: &shared,
        };
        let attempt = async {
            let mut handle = match tunnel {
                Some(stream) => client::connect_stream(config, stream, handler).await,
                None => client::connect_stream(config, dial(&host).await?, handler).await,
            }
            .map_err(|err| describe(err, &host, &shared))?;
            // The transport is up (keys exchanged); authentication comes next.
            phase(ConnectStage::Authenticating);
            login.run(&mut handle, credentials).await?;
            Ok::<_, AppError>(handle)
        };

        clock.start();
        let handle = tokio::select! {
            attempt = attempt => attempt,
            () = clock.expired() => Err(AppError::new(
                "TIMEOUT",
                format!("Connecting to {}:{} timed out.", host.address, host.port),
            )),
        };
        clock.stop();
        let handle = handle?;

        let connection = Connection {
            handle: Arc::new(handle),
            host,
            shared,
            jump,
        };
        if let Some(jump) = connection.jump.clone() {
            // The jump connection has no other use once this one is gone.
            let closed = connection.closed();
            tokio::spawn(async move {
                closed.await;
                jump.end();
            });
        }
        Ok(connection)
    })
}
