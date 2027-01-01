use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use super::connect::{Connection, Prompter, connect};
use crate::error::{AppError, Result, not_found};
use crate::events::{Emit, Event};
use crate::types::{ForwardKind, ForwardState, ForwardStatus, PortForward};
use crate::vault::VaultStore;

struct Running {
    forward: PortForward,
    status: Mutex<ForwardStatus>,
    stopped: AtomicBool,
    /// Flips to true to end the listener and every relayed connection.
    stop: watch::Sender<bool>,
    connection: Mutex<Option<Arc<Connection>>>,
    connections: AtomicUsize,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

const SOCKS_OK: [u8; 10] = [5, 0, 0, 1, 0, 0, 0, 0, 0, 0];
const SOCKS_UNREACHABLE: [u8; 10] = [5, 4, 0, 1, 0, 0, 0, 0, 0, 0];
const SOCKS_ONLY_CONNECT: [u8; 10] = [5, 7, 0, 1, 0, 0, 0, 0, 0, 0];
const SOCKS_BAD_ADDRESS: [u8; 10] = [5, 8, 0, 1, 0, 0, 0, 0, 0, 0];

/// Minimal SOCKS5 server side: no authentication, CONNECT only. Resolves with
/// the requested destination, and whatever the client sent after asking.
async fn socks_handshake(socket: &mut TcpStream) -> std::io::Result<(String, u16, Vec<u8>)> {
    let bad =
        |reason: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, reason.to_owned());
    let mut buffer: Vec<u8> = Vec::new();

    // Reads until `buffer` holds `wanted` bytes.
    async fn fill(
        socket: &mut TcpStream,
        buffer: &mut Vec<u8>,
        wanted: usize,
    ) -> std::io::Result<()> {
        let mut chunk = [0u8; 512];
        while buffer.len() < wanted {
            if buffer.len() > 600 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "oversized SOCKS request",
                ));
            }
            let read = socket.read(&mut chunk).await?;
            if read == 0 {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            buffer.extend_from_slice(&chunk[..read]);
        }
        Ok(())
    }

    fill(socket, &mut buffer, 2).await?;
    if buffer[0] != 5 {
        return Err(bad("not SOCKS5"));
    }
    let methods = usize::from(buffer[1]);
    fill(socket, &mut buffer, 2 + methods).await?;
    if !buffer[2..2 + methods].contains(&0) {
        socket.write_all(&[5, 0xff]).await?;
        return Err(bad("client requires authentication"));
    }
    socket.write_all(&[5, 0]).await?;
    buffer.drain(..2 + methods);

    fill(socket, &mut buffer, 4).await?;
    if buffer[0] != 5 {
        return Err(bad("not SOCKS5"));
    }
    if buffer[1] != 1 {
        socket.write_all(&SOCKS_ONLY_CONNECT).await?;
        return Err(bad("only CONNECT is supported"));
    }

    let (host, end) = match buffer[3] {
        1 => {
            fill(socket, &mut buffer, 10).await?;
            let octets: [u8; 4] = buffer[4..8].try_into().expect("four bytes");
            (Ipv4Addr::from(octets).to_string(), 8)
        }
        3 => {
            fill(socket, &mut buffer, 5).await?;
            let length = usize::from(buffer[4]);
            fill(socket, &mut buffer, 7 + length).await?;
            (
                String::from_utf8_lossy(&buffer[5..5 + length]).into_owned(),
                5 + length,
            )
        }
        4 => {
            fill(socket, &mut buffer, 22).await?;
            let octets: [u8; 16] = buffer[4..20].try_into().expect("sixteen bytes");
            (Ipv6Addr::from(octets).to_string(), 20)
        }
        _ => {
            socket.write_all(&SOCKS_BAD_ADDRESS).await?;
            return Err(bad("unknown address type"));
        }
    };
    let port = u16::from_be_bytes([buffer[end], buffer[end + 1]]);
    Ok((host, port, buffer.split_off(end + 2)))
}

struct Inner {
    store: Arc<VaultStore>,
    prompter: Arc<dyn Prompter>,
    emit: Emit,
    running: Mutex<HashMap<String, Arc<Running>>>,
}

/// Local (-L), remote (-R) and dynamic SOCKS (-D) tunnels, one connection each.
#[derive(Clone)]
pub struct ForwardManager {
    inner: Arc<Inner>,
}

impl ForwardManager {
    pub fn new(store: Arc<VaultStore>, prompter: Arc<dyn Prompter>, emit: Emit) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                prompter,
                emit,
                running: Mutex::default(),
            }),
        }
    }

    pub fn statuses(&self) -> Vec<ForwardStatus> {
        lock(&self.inner.running)
            .values()
            .map(|entry| lock(&entry.status).clone())
            .collect()
    }

    pub fn is_running(&self, id: &str) -> bool {
        lock(&self.inner.running).get(id).is_some_and(|entry| {
            matches!(
                lock(&entry.status).state,
                ForwardState::Running | ForwardState::Starting
            )
        })
    }

    pub async fn start(&self, id: &str) -> Result<()> {
        if self.is_running(id) {
            return Ok(());
        }
        let inner = &self.inner;
        let forward = inner
            .store
            .read(|data| data.forwards.iter().find(|f| f.id == id).cloned())?
            .ok_or_else(|| not_found("Port forward"))?;

        let entry = Arc::new(Running {
            status: Mutex::new(ForwardStatus {
                id: id.to_owned(),
                state: ForwardState::Starting,
                error: None,
                connections: 0,
            }),
            stopped: AtomicBool::new(false),
            stop: watch::channel(false).0,
            connection: Mutex::new(None),
            connections: AtomicUsize::new(0),
            forward,
        });
        lock(&inner.running).insert(id.to_owned(), entry.clone());
        inner.publish(&entry);

        let started = inner.bring_up(&entry).await;
        if let Err(err) = &started {
            inner.fail(&entry, &err.message);
        }
        started
    }

    pub fn stop(&self, id: &str) {
        let entry = lock(&self.inner.running).remove(id);
        if let Some(entry) = entry {
            entry.teardown();
            (self.inner.emit)(Event::ForwardStatus(ForwardStatus {
                id: id.to_owned(),
                state: ForwardState::Stopped,
                error: None,
                connections: 0,
            }));
        }
    }

    pub fn stop_all(&self) {
        let ids: Vec<String> = lock(&self.inner.running).keys().cloned().collect();
        for id in ids {
            self.stop(&id);
        }
    }

    /// Stops tunnels whose saved definition was edited or deleted.
    pub fn reconcile(&self) {
        let running: Vec<(String, i64)> = lock(&self.inner.running)
            .iter()
            .map(|(id, entry)| (id.clone(), entry.forward.updated_at))
            .collect();
        let Ok(saved) = self.inner.store.read(|data| {
            data.forwards
                .iter()
                .map(|f| (f.id.clone(), f.updated_at))
                .collect::<HashMap<_, _>>()
        }) else {
            // The vault was locked: nothing may keep running.
            return self.stop_all();
        };
        for (id, updated_at) in running {
            if saved.get(&id) != Some(&updated_at) {
                self.stop(&id);
            }
        }
    }

    /// Starts every tunnel marked "start automatically". Failures show up as status.
    pub fn start_automatic(&self) {
        let Ok(ids) = self.inner.store.read(|data| {
            data.forwards
                .iter()
                .filter(|f| f.auto_start)
                .map(|f| f.id.clone())
                .collect::<Vec<_>>()
        }) else {
            return;
        };
        for id in ids {
            let manager = self.clone();
            tokio::spawn(async move {
                let _ = manager.start(&id).await;
            });
        }
    }
}

impl Running {
    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    fn teardown(&self) {
        self.stopped.store(true, Ordering::Relaxed);
        self.stop.send_replace(true);
        if let Some(connection) = lock(&self.connection).take() {
            connection.end();
        }
    }

    /// Resolves when the tunnel is stopped.
    fn halted(&self) -> impl Future<Output = ()> + Send + 'static {
        let mut stop = self.stop.subscribe();
        async move {
            let _ = stop.wait_for(|stopped| *stopped).await;
        }
    }
}

impl Inner {
    async fn bring_up(self: &Arc<Self>, entry: &Arc<Running>) -> Result<()> {
        let connection =
            Arc::new(connect(&self.store, &entry.forward.host_id, &self.prompter, None).await?);
        // Stopped while the connection was being made.
        if entry.stopped() {
            return Ok(());
        }
        *lock(&entry.connection) = Some(connection.clone());

        let (inner, watched, closed) = (self.clone(), entry.clone(), connection.closed());
        tokio::spawn(async move {
            closed.await;
            inner.fail(&watched, "The connection was lost.");
        });

        if entry.forward.kind == ForwardKind::Remote {
            self.start_remote(entry, &connection).await?;
        } else {
            self.start_listener(entry, &connection).await?;
        }

        if !entry.stopped() {
            lock(&entry.status).state = ForwardState::Running;
            self.publish(entry);
        }
        Ok(())
    }

    /// Local and dynamic forwards: listen on this device, open a channel per connection.
    async fn start_listener(
        self: &Arc<Self>,
        entry: &Arc<Running>,
        connection: &Arc<Connection>,
    ) -> Result<()> {
        let forward = &entry.forward;
        let place = format!("{}:{}", forward.bind_address, forward.bind_port);
        let listener = TcpListener::bind((forward.bind_address.as_str(), forward.bind_port))
            .await
            .map_err(|err| {
                AppError::new(
                    "FORWARD",
                    match err.kind() {
                        std::io::ErrorKind::AddrInUse => {
                            format!(
                                "Port {} is already in use on this device.",
                                forward.bind_port
                            )
                        }
                        std::io::ErrorKind::PermissionDenied => {
                            format!("This device does not allow listening on {place}.")
                        }
                        _ => format!("Cannot listen on {place}: {err}"),
                    },
                )
            })?;

        let (inner, entry, connection) = (self.clone(), entry.clone(), connection.clone());
        tokio::spawn(async move {
            let halted = entry.halted();
            tokio::pin!(halted);
            loop {
                let socket = tokio::select! {
                    () = &mut halted => break,
                    accepted = listener.accept() => match accepted {
                        Ok((socket, _)) => socket,
                        Err(_) => continue,
                    },
                };
                let (inner, entry, connection) = (inner.clone(), entry.clone(), connection.clone());
                tokio::spawn(async move {
                    inner.track(&entry, 1);
                    tokio::select! {
                        () = entry.halted() => {}
                        () = relay_out(&entry.forward, &connection, socket) => {}
                    }
                    inner.track(&entry, -1);
                });
            }
        });
        Ok(())
    }

    /// Remote forwards: the server listens, each connection is relayed to a local target.
    async fn start_remote(
        self: &Arc<Self>,
        entry: &Arc<Running>,
        connection: &Arc<Connection>,
    ) -> Result<()> {
        let forward = &entry.forward;
        let mut incoming = connection.forwarded_channels();
        connection
            .handle()
            .tcpip_forward(forward.bind_address.as_str(), u32::from(forward.bind_port))
            .await
            .map_err(|err| {
                AppError::new(
                    "FORWARD",
                    format!(
                        "{} refused to listen on port {}: {err}",
                        connection.host.label, forward.bind_port
                    ),
                )
            })?;

        let (inner, entry) = (self.clone(), entry.clone());
        tokio::spawn(async move {
            let halted = entry.halted();
            tokio::pin!(halted);
            loop {
                let channel = tokio::select! {
                    () = &mut halted => break,
                    channel = incoming.recv() => match channel {
                        Some(channel) => channel,
                        None => break,
                    },
                };
                let (inner, entry) = (inner.clone(), entry.clone());
                tokio::spawn(async move {
                    let target = (entry.forward.dest_address.as_str(), entry.forward.dest_port);
                    // Dropping the channel closes it: the target is not there.
                    let Ok(mut socket) = TcpStream::connect(target).await else {
                        return;
                    };
                    let _ = socket.set_nodelay(true);
                    inner.track(&entry, 1);
                    let mut remote = channel.into_stream();
                    tokio::select! {
                        () = entry.halted() => {}
                        _ = tokio::io::copy_bidirectional(&mut socket, &mut remote) => {}
                    }
                    inner.track(&entry, -1);
                });
            }
        });
        Ok(())
    }

    fn track(&self, entry: &Arc<Running>, change: isize) {
        let connections = if change > 0 {
            entry.connections.fetch_add(1, Ordering::Relaxed) + 1
        } else {
            entry.connections.fetch_sub(1, Ordering::Relaxed) - 1
        };
        if entry.stopped() {
            return;
        }
        lock(&entry.status).connections = connections;
        self.publish(entry);
    }

    fn fail(&self, entry: &Arc<Running>, reason: &str) {
        if entry.stopped() {
            return;
        }
        entry.teardown();
        *lock(&entry.status) = ForwardStatus {
            id: entry.forward.id.clone(),
            state: ForwardState::Error,
            error: Some(reason.to_owned()),
            connections: 0,
        };
        self.publish(entry);
    }

    /// Only the entry currently registered under its id may speak for it.
    fn publish(&self, entry: &Arc<Running>) {
        let current = lock(&self.running)
            .get(&entry.forward.id)
            .is_some_and(|registered| Arc::ptr_eq(registered, entry));
        if current {
            (self.emit)(Event::ForwardStatus(lock(&entry.status).clone()));
        }
    }
}

/// One connection accepted on this device, carried to its destination
/// through the server.
async fn relay_out(forward: &PortForward, connection: &Connection, mut socket: TcpStream) {
    let _ = socket.set_nodelay(true);
    let dynamic = forward.kind == ForwardKind::Dynamic;
    let (host, port, early) = if dynamic {
        match socks_handshake(&mut socket).await {
            Ok(target) => target,
            Err(_) => return,
        }
    } else {
        (forward.dest_address.clone(), forward.dest_port, Vec::new())
    };

    let origin = socket.peer_addr().ok();
    let origin_address = origin.map_or_else(|| "127.0.0.1".to_owned(), |a| a.ip().to_string());
    let origin_port = origin.map_or(0, |a| a.port());
    let channel = match connection
        .direct_tcpip(&host, port, &origin_address, origin_port)
        .await
    {
        Ok(channel) => channel,
        Err(_) => {
            if dynamic {
                let _ = socket.write_all(&SOCKS_UNREACHABLE).await;
                let _ = socket.shutdown().await;
            }
            return;
        }
    };

    let mut remote = channel.into_stream();
    if dynamic && socket.write_all(&SOCKS_OK).await.is_err() {
        return;
    }
    if !early.is_empty() && remote.write_all(&early).await.is_err() {
        return;
    }
    let _ = tokio::io::copy_bidirectional(&mut socket, &mut remote).await;
}
