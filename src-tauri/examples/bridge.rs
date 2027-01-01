//! The app without its window, for the app test (`e2e/run.mjs`). The real
//! page runs in a headless browser; this serves it and carries what the page
//! asks to the real dispatcher, and what the dispatcher announces back.
//!
//!   bridge --root <folder> --dist <built page> --token <secret> [--csp <policy>]
//!
//! Prints the address it serves on, then runs until its standard input
//! closes, so it never outlives the test that started it.
//!
//!   GET  /...          the built page
//!   POST /call         one request of the page: `{ channel, args }`
//!   GET  /stream       everything announced, in order, as frames (below)
//!   POST /control/...  the test plays the system: file dialogs, dropped files

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};
use soffy_core::ssh::connect::BoxFuture;
use soffy_core::vault::KeyCache;
use soffy_lib::ipc::{GoogleSignIn, Services, Setup};
use soffy_lib::platform::{Outgoing, Pick, Platform, terminal_frame};
use soffy_net::sync::TokenStore;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

const TOKEN_HEADER: &str = "x-soffy-bridge";
const MAX_HEAD_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;

/// A frame of the stream: its kind, the length of what follows, then that.
const EVENT_FRAME: u8 = 0;
const TERMINAL_FRAME: u8 = 1;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A system made of a folder and a script: the test says what the file
/// dialog returns, and the clipboard is a string, so the person's own
/// clipboard and keychain are never touched.
struct Standin {
    root: PathBuf,
    /// Where the page listens. Replaced when the page loads again.
    stream: Mutex<Option<mpsc::UnboundedSender<Vec<u8>>>>,
    picks: Mutex<Vec<PathBuf>>,
    opened: Mutex<Vec<String>>,
    clipboard: Mutex<String>,
}

fn framed(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(5 + body.len());
    frame.push(kind);
    frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
    frame.extend_from_slice(body);
    frame
}

impl Platform for Standin {
    fn send(&self, message: Outgoing) {
        let frame = match message {
            Outgoing::Event { channel, payload } => framed(
                EVENT_FRAME,
                json!({ "channel": channel, "payload": payload })
                    .to_string()
                    .as_bytes(),
            ),
            Outgoing::Terminal { session_id, data } => {
                framed(TERMINAL_FRAME, &terminal_frame(&session_id, &data))
            }
        };
        if let Some(stream) = lock(&self.stream).as_ref() {
            let _ = stream.send(frame);
        }
    }

    fn has_window(&self) -> bool {
        true
    }

    fn pick(&self, _what: Pick) -> BoxFuture<'_, Vec<PathBuf>> {
        let picked = lock(&self.picks).clone();
        Box::pin(async move { picked })
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        lock(&self.opened).push(url.to_owned());
        Ok(())
    }

    fn open_path(&self, path: &Path) -> Result<(), String> {
        lock(&self.opened).push(path.display().to_string());
        Ok(())
    }

    fn clipboard_read(&self) -> Result<String, String> {
        Ok(lock(&self.clipboard).clone())
    }

    fn clipboard_write(&self, text: &str) -> Result<(), String> {
        *lock(&self.clipboard) = text.to_owned();
        Ok(())
    }

    fn home_dir(&self) -> Option<PathBuf> {
        Some(self.root.join("home"))
    }

    fn download_dir(&self) -> Option<PathBuf> {
        Some(self.root.join("downloads"))
    }

    fn quit_soon(&self) {}

    // There is no window here: the browser of the test has its own.
    fn window_minimize(&self) {}
    fn window_toggle_maximize(&self) {}
    fn window_close(&self) {}
}

/// A keychain that forgets everything when the test ends.
#[derive(Default)]
struct Memory(Mutex<Option<String>>);

impl KeyCache for Memory {
    fn available(&self) -> bool {
        true
    }
    fn save(&self, payload: &str) -> Result<(), String> {
        *lock(&self.0) = Some(payload.to_owned());
        Ok(())
    }
    fn load(&self) -> Result<Option<String>, String> {
        Ok(lock(&self.0).clone())
    }
    fn clear(&self) -> Result<(), String> {
        *lock(&self.0) = None;
        Ok(())
    }
}

impl TokenStore for Memory {
    fn load(&self) -> Result<Option<String>, String> {
        Ok(lock(&self.0).clone())
    }
    fn save(&self, token: &str) -> Result<(), String> {
        *lock(&self.0) = Some(token.to_owned());
        Ok(())
    }
    fn clear(&self) -> Result<(), String> {
        *lock(&self.0) = None;
        Ok(())
    }
}

struct Bridge {
    system: Arc<Standin>,
    services: Arc<Services>,
    dist: PathBuf,
    token: String,
    csp: Option<String>,
}

struct Request {
    method: String,
    path: String,
    token: Option<String>,
    body: Vec<u8>,
}

async fn read_request(reader: &mut BufReader<TcpStream>) -> Option<Request> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let read = reader.read_until(b'\n', &mut head).await.ok()?;
        if read == 0 || head.len() > MAX_HEAD_BYTES {
            return None;
        }
    }
    let head = String::from_utf8(head).ok()?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target) = (first.next()?.to_owned(), first.next()?);
    let path = target.split(['?', '#']).next()?.to_owned();

    let (mut length, mut token) = (0usize, None);
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse().ok()?,
            TOKEN_HEADER => token = Some(value.trim().to_owned()),
            _ => {}
        }
    }
    if length > MAX_BODY_BYTES {
        return None;
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).await.ok()?;
    Some(Request {
        method,
        path,
        token,
        body,
    })
}

fn content_type(file: &Path) -> &'static str {
    match file.extension().and_then(|extension| extension.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}

async fn respond(
    socket: &mut TcpStream,
    status: &str,
    content_type: &str,
    extra: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n{extra}\r\n",
        body.len()
    );
    socket.write_all(head.as_bytes()).await?;
    socket.write_all(body).await?;
    socket.shutdown().await
}

async fn respond_json(socket: &mut TcpStream, value: &Value) -> std::io::Result<()> {
    respond(
        socket,
        "200 OK",
        "application/json",
        "",
        value.to_string().as_bytes(),
    )
    .await
}

impl Bridge {
    async fn serve(self: Arc<Self>, socket: TcpStream) -> std::io::Result<()> {
        socket.set_nodelay(true)?;
        let mut reader = BufReader::new(socket);
        let Some(request) = read_request(&mut reader).await else {
            return Ok(());
        };
        let mut socket = reader.into_inner();
        let trusted = request.token.as_deref() == Some(self.token.as_str());
        let json = || serde_json::from_slice::<Value>(&request.body).unwrap_or(Value::Null);

        match (request.method.as_str(), request.path.as_str()) {
            // Only the page this test loaded, and the test itself, get past here.
            (_, "/call" | "/stream")
            | (_, "/control/picks" | "/control/drop" | "/control/drag" | "/control/opened")
                if !trusted =>
            {
                respond(&mut socket, "403 Forbidden", "text/plain", "", b"").await
            }
            ("POST", "/call") => {
                let mut call = json();
                let channel = call["channel"].as_str().unwrap_or_default().to_owned();
                let args = match call["args"].take() {
                    Value::Array(args) => args,
                    _ => Vec::new(),
                };
                let answer = self.services.call(&channel, args).await;
                respond_json(&mut socket, &answer).await
            }
            ("GET", "/stream") => self.stream(socket).await,

            ("POST", "/control/picks") => {
                *lock(&self.system.picks) = paths(&json());
                respond_json(&mut socket, &Value::Null).await
            }
            ("POST", "/control/drag") => {
                self.services
                    .files_dragged(json().as_bool().unwrap_or(false));
                respond_json(&mut socket, &Value::Null).await
            }
            ("POST", "/control/drop") => {
                self.services.files_dropped(&paths(&json()));
                respond_json(&mut socket, &Value::Null).await
            }
            ("GET", "/control/opened") => {
                let opened = json!(*lock(&self.system.opened));
                respond_json(&mut socket, &opened).await
            }

            ("GET", "/favicon.ico") => {
                respond(&mut socket, "204 No Content", "image/x-icon", "", b"").await
            }
            ("GET", path) => self.page(&mut socket, path).await,
            _ => respond(&mut socket, "405 Method Not Allowed", "text/plain", "", b"").await,
        }
    }

    /// A file of the built page, served under the policy the app ships with.
    async fn page(&self, socket: &mut TcpStream, path: &str) -> std::io::Result<()> {
        let relative = path.trim_start_matches('/');
        let relative = if relative.is_empty() {
            "index.html"
        } else {
            relative
        };
        let inside = !relative
            .split(['/', '\\'])
            .any(|part| part == ".." || part.is_empty());
        let file = self.dist.join(relative);
        let content = match inside {
            true => tokio::fs::read(&file).await.ok(),
            false => None,
        };
        let Some(content) = content else {
            return respond(socket, "404 Not Found", "text/plain", "", b"").await;
        };
        let policy = match (
            &self.csp,
            file.extension()
                .is_some_and(|extension| extension == "html"),
        ) {
            (Some(csp), true) => format!("Content-Security-Policy: {csp}\r\n"),
            _ => String::new(),
        };
        respond(socket, "200 OK", content_type(&file), &policy, &content).await
    }

    /// Everything announced from now on goes to this connection, until the
    /// page goes away or loads again and asks anew.
    async fn stream(&self, mut socket: TcpStream) -> std::io::Result<()> {
        let (frames, mut queued) = mpsc::unbounded_channel();
        *lock(&self.system.stream) = Some(frames);
        // No length: the body ends when the connection does.
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n\
                  X-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\n\
                  Connection: close\r\n\r\n",
            )
            .await?;
        socket.flush().await?;
        while let Some(frame) = queued.recv().await {
            socket.write_all(&frame).await?;
            socket.flush().await?;
        }
        Ok(())
    }
}

fn paths(list: &Value) -> Vec<PathBuf> {
    list.as_array()
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

fn argument(name: &str) -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == name {
            return args.next();
        }
    }
    None
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let usage =
        "usage: bridge --root <folder> --dist <built page> --token <secret> [--csp <policy>]";
    let (Some(root), Some(dist), Some(token)) =
        (argument("--root"), argument("--dist"), argument("--token"))
    else {
        eprintln!("{usage}");
        std::process::exit(2);
    };
    let root = PathBuf::from(root);
    for folder in ["data", "home", "downloads"] {
        std::fs::create_dir_all(root.join(folder))?;
    }

    let system = Arc::new(Standin {
        root: root.clone(),
        stream: Mutex::default(),
        picks: Mutex::default(),
        opened: Mutex::default(),
        clipboard: Mutex::default(),
    });
    let services = Services::start(Setup {
        platform: system.clone(),
        data_dir: root.join("data"),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        key_cache: Arc::new(Memory::default()),
        google: GoogleSignIn::Browser {
            tokens: Arc::new(Memory::default()),
            built_in: None,
        },
        // Nothing listens there: the release check finds nothing, quietly.
        releases_api: Some("http://127.0.0.1:9/latest".to_owned()),
    })
    .await;

    let bridge = Arc::new(Bridge {
        system,
        services: services.clone(),
        dist: PathBuf::from(dist),
        token,
        csp: argument("--csp"),
    });
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    println!("http://127.0.0.1:{}", listener.local_addr()?.port());

    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(bridge.clone().serve(socket));
        }
    });

    // Whoever started this holds the other end of standard input.
    let mut stdin = tokio::io::stdin();
    let mut ignored = [0u8; 256];
    while matches!(stdin.read(&mut ignored).await, Ok(read) if read > 0) {}
    services.shutdown();
    Ok(())
}
