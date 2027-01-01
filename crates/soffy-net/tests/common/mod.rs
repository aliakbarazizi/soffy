//! What the tests share: a web server on a local port, a stand-in for Google
//! built on it, and a keychain that is only memory. Nothing here leaves this
//! machine.

// Each test file uses its own part of this.
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use soffy_core::types::HostInput;
use soffy_core::vault::VaultStore;
use soffy_net::BoxFuture;
use soffy_net::sync::{GoogleClient, GoogleClientSource, GoogleEndpoints, SyncAccount, TokenStore};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    /// Names in lower case.
    pub headers: HashMap<String, String>,
    pub body: String,
}

pub struct Response {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn json(status: u16, body: Value) -> Self {
        Self {
            status,
            headers: vec![("Content-Type", "application/json".into())],
            body: body.to_string().into_bytes(),
        }
    }

    pub fn text(body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: 200,
            headers: Vec::new(),
            body: body.into(),
        }
    }

    pub fn empty(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    pub fn redirect(to: &str) -> Self {
        Self {
            status: 302,
            headers: vec![("Location", to.to_owned())],
            body: Vec::new(),
        }
    }
}

/// A web server on a free local port that answers every request with
/// `answer`. Returns its address, like `http://127.0.0.1:50123`.
pub async fn serve(answer: impl Fn(Request) -> Response + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let answer = Arc::new(answer);
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let answer = answer.clone();
            tokio::spawn(async move {
                let _ = exchange(socket, answer.as_ref()).await;
            });
        }
    });
    address
}

async fn exchange(
    mut socket: TcpStream,
    answer: &(dyn Fn(Request) -> Response + Send + Sync),
) -> std::io::Result<()> {
    let mut received = Vec::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let head_end = loop {
        if let Some(at) = received.windows(4).position(|window| window == b"\r\n\r\n") {
            break at;
        }
        let read = socket.read(&mut buffer).await?;
        if read == 0 {
            return Ok(());
        }
        received.extend_from_slice(&buffer[..read]);
    };
    let head = String::from_utf8_lossy(&received[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next().unwrap_or_default().split(' ');
    let method = request_line.next().unwrap_or_default().to_owned();
    let target = request_line.next().unwrap_or_default();
    let headers: HashMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_lowercase(), value.trim().to_owned()))
        .collect();

    let length = headers
        .get("content-length")
        .and_then(|length| length.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = received[head_end + 4..].to_vec();
    while body.len() < length {
        let read = socket.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&buffer[..read]);
    }

    let url = url::Url::parse(&format!("http://local{target}")).unwrap();
    let response = answer(Request {
        method,
        path: url.path().to_owned(),
        query: url.query_pairs().into_owned().collect(),
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    });

    let mut head = format!(
        "HTTP/1.1 {} Answer\r\nConnection: close\r\n",
        response.status
    );
    for (name, value) in &response.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if response.status != 204 {
        head.push_str(&format!("Content-Length: {}\r\n", response.body.len()));
    }
    head.push_str("\r\n");
    socket.write_all(head.as_bytes()).await?;
    socket.write_all(&response.body).await?;
    socket.shutdown().await
}

/// A plain GET, the way a browser tab or another program on this machine
/// would make one. Returns the status and the body.
pub async fn get(url: &str) -> (u16, String) {
    let url = url::Url::parse(url).unwrap();
    let address = (url.host_str().unwrap(), url.port().unwrap());
    let mut socket = TcpStream::connect(address).await.unwrap();
    let target = match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_owned(),
    };
    let request = format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    socket.read_to_end(&mut answer).await.unwrap();
    let answer = String::from_utf8_lossy(&answer).into_owned();
    let status = answer.split(' ').nth(1).unwrap().parse().unwrap();
    let body = answer
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_owned());
    (status, body.unwrap_or_default())
}

/// An address on this machine where nothing listens.
pub async fn nowhere() -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    format!("http://{}", listener.local_addr().unwrap())
}

/// Waits, for a while at most, until `done` says so.
pub async fn eventually(what: &str, done: impl Fn() -> bool) {
    for _ in 0..400 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never happened: {what}");
}

pub const CLIENT_ID: &str = "1234-abc.apps.googleusercontent.com";
pub const CLIENT_SECRET: &str = "client-secret";

pub fn client() -> Option<GoogleClient> {
    Some(GoogleClient {
        client_id: CLIENT_ID.into(),
        client_secret: CLIENT_SECRET.into(),
    })
}

pub struct FakeFile {
    pub id: String,
    pub version: u64,
    pub content: String,
    pub modified: u64,
}

/// A stand-in for Google: the token endpoint and the part of the Drive API
/// the app uses.
#[derive(Default)]
pub struct FakeGoogle {
    pub files: BTreeMap<String, FakeFile>,
    /// Every version of every file Drive ever held, deleted ones removed.
    pub kept: BTreeMap<String, Vec<String>>,
    pub token_requests: Vec<HashMap<String, String>>,
    pub calls: Vec<String>,
    pub valid_tokens: HashSet<String>,
    pub refresh_tokens: HashSet<String>,
    /// Lists every file as tiny, whatever it holds.
    pub understates_sizes: bool,
    clock: u64,
    ids: u64,
}

pub type Google = Arc<Mutex<FakeGoogle>>;

/// Starts a fake Google and says where the app finds it. The sign-in page
/// keeps its real address: nothing ever fetches it, the tests play the browser.
pub async fn fake_google() -> (Google, GoogleEndpoints) {
    let google = Arc::new(Mutex::new(FakeGoogle {
        refresh_tokens: HashSet::from(["refresh-1".to_owned()]),
        ..FakeGoogle::default()
    }));
    let state = google.clone();
    let address = serve(move |request| state.lock().unwrap().answer(request)).await;
    let endpoints = GoogleEndpoints {
        token_url: format!("{address}/token"),
        api: format!("{address}/drive/v3"),
        upload_api: format!("{address}/upload/drive/v3"),
        ..GoogleEndpoints::default()
    };
    (google, endpoints)
}

impl FakeGoogle {
    /// Everything Drive still holds, old versions included.
    pub fn kept_contents(&self) -> Vec<String> {
        self.kept.values().flatten().cloned().collect()
    }

    pub fn count_calls(&self, call: &str) -> usize {
        self.calls.iter().filter(|made| *made == call).count()
    }

    fn answer(&mut self, request: Request) -> Response {
        self.calls
            .push(format!("{} {}", request.method, request.path));
        if request.path == "/token" {
            return self.token(&request);
        }

        let bearer = request
            .headers
            .get("authorization")
            .and_then(|value| value.strip_prefix("Bearer "));
        if !bearer.is_some_and(|token| self.valid_tokens.contains(token)) {
            return Response::json(401, json!({ "error": "unauthorized" }));
        }

        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/drive/v3/about") => Response::json(
                200,
                json!({ "user": { "emailAddress": "someone@example.com" } }),
            ),
            ("GET", "/drive/v3/files") => self.list(&request),
            ("POST", "/upload/drive/v3/files") => self.create(&request),
            (method, path) => {
                let id = path.rsplit_once("/files/").map(|(_, id)| id.to_owned());
                match id.filter(|id| self.files.contains_key(id)) {
                    Some(id) => self.file(method, &id, request.body),
                    None => Response::json(404, json!({ "error": "notFound" })),
                }
            }
        }
    }

    fn token(&mut self, request: &Request) -> Response {
        let params: HashMap<String, String> = url::form_urlencoded::parse(request.body.as_bytes())
            .into_owned()
            .collect();
        self.token_requests.push(params.clone());
        let param = |name: &str| params.get(name).map(String::as_str);

        if param("client_secret") != Some(CLIENT_SECRET) {
            return Response::json(401, json!({ "error": "invalid_client" }));
        }
        let refreshing = param("grant_type") == Some("refresh_token");
        if refreshing && !param("refresh_token").is_some_and(|t| self.refresh_tokens.contains(t)) {
            return Response::json(400, json!({ "error": "invalid_grant" }));
        }
        let token = format!("access-{}", self.valid_tokens.len() + 1);
        self.valid_tokens.insert(token.clone());
        let mut granted = json!({ "access_token": token, "expires_in": 3600 });
        if param("grant_type") == Some("authorization_code") {
            granted["refresh_token"] = json!("refresh-1");
        }
        Response::json(200, granted)
    }

    fn list(&self, request: &Request) -> Response {
        if request.query.get("spaces").map(String::as_str) != Some("appDataFolder") {
            let error = "the listing looked outside appDataFolder";
            return Response::json(400, json!({ "error": error }));
        }
        let mut newest_first: Vec<&FakeFile> = self.files.values().collect();
        newest_first.sort_by_key(|file| std::cmp::Reverse(file.modified));
        let files: Vec<Value> = newest_first
            .into_iter()
            .map(|file| {
                let size = if self.understates_sizes {
                    1
                } else {
                    file.content.len()
                };
                json!({ "id": file.id, "version": file.version.to_string(), "size": size.to_string() })
            })
            .collect();
        Response::json(200, json!({ "files": files }))
    }

    fn create(&mut self, request: &Request) -> Response {
        let refused = |why: &str| Response::json(400, json!({ "error": why }));
        let content_type = request
            .headers
            .get("content-type")
            .cloned()
            .unwrap_or_default();
        let Some((_, boundary)) = content_type.split_once("boundary=") else {
            return refused("the upload names no boundary");
        };
        let parts: Vec<&str> = request.body.split(&format!("--{boundary}")).collect();
        let part = |index: usize| {
            let (_, body) = parts.get(index)?.split_once("\r\n\r\n")?;
            body.strip_suffix("\r\n")
        };
        let (Some(metadata), Some(content)) = (part(1), part(2)) else {
            return refused("the upload is not two parts");
        };
        let expected = json!({ "name": "vault.json", "parents": ["appDataFolder"] });
        if serde_json::from_str::<Value>(metadata).ok() != Some(expected) {
            return refused("the upload is not vault.json in appDataFolder");
        }

        self.ids += 1;
        self.clock += 1;
        let id = format!("file-{}", self.ids);
        self.kept.insert(id.clone(), vec![content.to_owned()]);
        self.files.insert(
            id.clone(),
            FakeFile {
                id: id.clone(),
                version: 1,
                content: content.to_owned(),
                modified: self.clock,
            },
        );
        Response::json(200, json!({ "id": id, "version": "1" }))
    }

    fn file(&mut self, method: &str, id: &str, body: String) -> Response {
        match method {
            "GET" => Response::text(self.files[id].content.clone()),
            "PATCH" => {
                self.clock += 1;
                let file = self.files.get_mut(id).unwrap();
                file.content = body.clone();
                file.version += 1;
                file.modified = self.clock;
                self.kept.get_mut(id).unwrap().push(body);
                Response::json(
                    200,
                    json!({ "id": id, "version": file.version.to_string() }),
                )
            }
            "DELETE" => {
                self.files.remove(id);
                self.kept.remove(id);
                Response::empty(204)
            }
            _ => Response::json(500, json!({ "error": "unexpected" })),
        }
    }
}

/// The keychain, in memory.
#[derive(Default)]
pub struct MemoryTokens(Mutex<Option<String>>);

impl MemoryTokens {
    pub fn empty() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn holding(token: &str) -> Arc<Self> {
        Arc::new(Self(Mutex::new(Some(token.to_owned()))))
    }

    pub fn value(&self) -> Option<String> {
        self.0.lock().unwrap().clone()
    }
}

impl TokenStore for MemoryTokens {
    fn load(&self) -> Result<Option<String>, String> {
        Ok(self.value())
    }
    fn save(&self, token: &str) -> Result<(), String> {
        *self.0.lock().unwrap() = Some(token.to_owned());
        Ok(())
    }
    fn clear(&self) -> Result<(), String> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

pub fn host_input(label: &str) -> HostInput {
    HostInput {
        label: label.into(),
        address: "example.test".into(),
        port: 22.into(),
        username: "root".into(),
        keep_alive_seconds: 30.into(),
        connect_timeout_seconds: 20.into(),
        ..HostInput::default()
    }
}

pub fn labels(store: &VaultStore) -> Vec<String> {
    let mut labels: Vec<String> = store
        .data()
        .unwrap()
        .hosts
        .into_iter()
        .map(|host| host.label)
        .collect();
    labels.sort();
    labels
}

/// The Google side without Google: signing in and out only flips a flag.
pub struct FakeAccount {
    client: Box<dyn Fn() -> (GoogleClientSource, Option<String>) + Send + Sync>,
    pub signed_in: AtomicBool,
    pub sign_outs: AtomicUsize,
}

impl FakeAccount {
    pub fn new(
        client: impl Fn() -> (GoogleClientSource, Option<String>) + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            client: Box::new(client),
            signed_in: AtomicBool::new(false),
            sign_outs: AtomicUsize::new(0),
        })
    }

    /// An account that has a client and is already signed in.
    pub fn signed_in() -> Arc<Self> {
        let account = Self::new(|| (GoogleClientSource::Custom, Some(CLIENT_ID.into())));
        account.signed_in.store(true, Ordering::SeqCst);
        account
    }
}

impl SyncAccount for FakeAccount {
    fn client(&self) -> (GoogleClientSource, Option<String>) {
        (self.client)()
    }
    fn signed_in(&self) -> BoxFuture<'_, bool> {
        Box::pin(async { self.signed_in.load(Ordering::SeqCst) })
    }
    fn sign_in(&self) -> BoxFuture<'_, soffy_core::Result<()>> {
        Box::pin(async {
            self.signed_in.store(true, Ordering::SeqCst);
            Ok(())
        })
    }
    fn sign_out(&self) -> BoxFuture<'_, soffy_core::Result<()>> {
        Box::pin(async {
            self.signed_in.store(false, Ordering::SeqCst);
            self.sign_outs.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }
    fn account(&self) -> BoxFuture<'_, Option<String>> {
        Box::pin(async { Some("someone@example.com".to_owned()) })
    }
}
