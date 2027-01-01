//! Google sign-in for an installed app (system browser + loopback redirect +
//! PKCE) and storage of the vault file in the Drive "appDataFolder": a per-app
//! area the user does not see in Drive and other apps cannot read. The only
//! scope requested is drive.appdata, so the app cannot see any other Drive file.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::Method;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use soffy_core::{AppError, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use url::Url;

use super::backend::{RemoteFile, SyncBackend, conflict};
use super::client::{ClientSettings, GoogleClient, GoogleClientSource};
use super::service::SyncAccount;
use crate::BoxFuture;

const SCOPE: &str = "https://www.googleapis.com/auth/drive.appdata";
const FILE_NAME: &str = "vault.json";
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
/// Exchanging a code or renewing a token is one small request: it is tried a
/// few times, each for a short while.
const TOKEN_TIMEOUT: Duration = Duration::from_secs(30);
const TOKEN_TRIES: u32 = 3;
const TOKEN_PAUSE: Duration = Duration::from_secs(1);
/// How long a phone gets to hand the network back (see `DriveBackend`).
const RECONNECT_PAUSE: Duration = Duration::from_secs(1);
// A vault is a few kilobytes per host or key. Anything near this is not one.
const MAX_REMOTE_BYTES: usize = 32 * 1024 * 1024;

/// Where Google is. Only tests point these anywhere else.
#[derive(Clone, Debug)]
pub struct GoogleEndpoints {
    pub auth_url: String,
    pub token_url: String,
    pub api: String,
    pub upload_api: String,
}

impl Default for GoogleEndpoints {
    fn default() -> Self {
        Self {
            auth_url: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token_url: "https://oauth2.googleapis.com/token".into(),
            api: "https://www.googleapis.com/drive/v3".into(),
            upload_api: "https://www.googleapis.com/upload/drive/v3".into(),
        }
    }
}

/// Where the long-lived Google token is kept (the OS keychain). Calls may
/// block, as the keychain can ask the person first.
pub trait TokenStore: Send + Sync {
    fn load(&self) -> std::result::Result<Option<String>, String>;
    fn save(&self, token: &str) -> std::result::Result<(), String>;
    fn clear(&self) -> std::result::Result<(), String>;
}

/// Where an access token for Drive comes from: a sign-in of our own that is
/// renewed here ([`GoogleAuth`]), or the system the app runs on, which hands
/// them out itself ([`SystemAuth`](super::system::SystemAuth)).
pub trait AccessTokens: Send + Sync {
    /// A token that should work right now.
    fn access_token(&self) -> BoxFuture<'_, Result<String>>;

    /// Drive turned this one down before its time: the next has to be new.
    fn discard<'a>(&'a self, token: &'a str) -> BoxFuture<'a, ()>;
}

type ClientLookup = Box<dyn Fn() -> Option<GoogleClient> + Send + Sync>;
type BrowserOpener = Box<dyn Fn(&str) -> std::result::Result<(), String> + Send + Sync>;

struct Access {
    token: String,
    expires_at: Instant,
}

struct Granted {
    access_token: String,
    expires_in: u64,
    refresh_token: Option<String>,
}

fn random_token<const N: usize>() -> String {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).expect("the system random source is unavailable");
    URL_SAFE_NO_PAD.encode(bytes)
}

fn done_page(heading: &str, detail: &str) -> String {
    format!(
        "<!doctype html><meta charset=\"utf-8\"><title>Soffy</title>\n\
         <body style=\"font:16px system-ui;background:#11151c;color:#e6e9ef;display:grid;\
         place-items:center;height:100vh;margin:0\">\n\
         <div style=\"text-align:center\"><h2 style=\"margin:0 0 8px\">{heading}</h2>\
         <p style=\"opacity:.7;margin:0\">{detail}</p></div>"
    )
}

fn sign_in_error(message: impl Into<String>) -> AppError {
    AppError::new("SIGN_IN", message)
}

pub struct GoogleAuth {
    /// Asked every time, because the client can be changed in Settings.
    client: ClientLookup,
    tokens: Arc<dyn TokenStore>,
    open_browser: BrowserOpener,
    endpoints: GoogleEndpoints,
    http: reqwest::Client,
    access: Mutex<Option<Access>>,
    cancel_pending: Mutex<Option<oneshot::Sender<()>>>,
}

impl GoogleAuth {
    pub fn new(
        client: impl Fn() -> Option<GoogleClient> + Send + Sync + 'static,
        tokens: Arc<dyn TokenStore>,
        open_browser: impl Fn(&str) -> std::result::Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            client: Box::new(client),
            tokens,
            open_browser: Box::new(open_browser),
            endpoints: GoogleEndpoints::default(),
            http: crate::http::client(true, REQUEST_TIMEOUT),
            access: Mutex::new(None),
            cancel_pending: Mutex::new(None),
        }
    }

    pub fn with_endpoints(mut self, endpoints: GoogleEndpoints) -> Self {
        self.endpoints = endpoints;
        self
    }

    fn require_client(&self) -> Result<GoogleClient> {
        (self.client)()
            .ok_or_else(|| AppError::new("SYNC_OFF", "Add a Google client ID in Settings first."))
    }

    fn access(&self) -> MutexGuard<'_, Option<Access>> {
        self.access
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn cancel_pending(&self) -> MutexGuard<'_, Option<oneshot::Sender<()>>> {
        self.cancel_pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn cancel_sign_in(&self) {
        if let Some(pending) = self.cancel_pending().take() {
            let _ = pending.send(());
        }
    }

    async fn tokens<T: Send + 'static>(
        &self,
        call: impl FnOnce(&dyn TokenStore) -> std::result::Result<T, String> + Send + 'static,
    ) -> std::result::Result<T, String> {
        let tokens = self.tokens.clone();
        tokio::task::spawn_blocking(move || call(tokens.as_ref()))
            .await
            .map_err(|err| err.to_string())?
    }

    async fn refresh_token(&self) -> Option<String> {
        self.tokens(|tokens| tokens.load()).await.ok().flatten()
    }

    pub async fn signed_in(&self) -> bool {
        self.refresh_token().await.is_some()
    }

    pub async fn sign_in(&self) -> Result<()> {
        let client_id = self.require_client()?.client_id;
        self.cancel_sign_in();

        let verifier = random_token::<48>();
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let state = random_token::<16>();

        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|err| sign_in_error(format!("Could not start Google sign-in: {err}")))?;
        let port = listener
            .local_addr()
            .map_err(|err| sign_in_error(format!("Could not start Google sign-in: {err}")))?
            .port();
        let redirect_uri = format!("http://127.0.0.1:{port}");

        let url = Url::parse_with_params(
            &self.endpoints.auth_url,
            &[
                ("client_id", client_id.as_str()),
                ("redirect_uri", &redirect_uri),
                ("response_type", "code"),
                ("scope", SCOPE),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
                ("state", &state),
                ("access_type", "offline"),
                ("prompt", "consent"),
            ],
        )
        .map_err(|_| sign_in_error("Google sign-in failed. Try again."))?;

        let (done, mut outcome) = mpsc::channel::<Result<String>>(1);
        let server = tokio::spawn(serve_redirect(listener, state, done));
        let (cancel, mut cancelled) = oneshot::channel();
        *self.cancel_pending() = Some(cancel);

        let code = match (self.open_browser)(url.as_str()) {
            Err(err) => Err(sign_in_error(format!("Could not open the browser: {err}"))),
            Ok(()) => {
                tokio::select! {
                    code = outcome.recv() => {
                        code.unwrap_or_else(|| Err(sign_in_error("Google sign-in failed. Try again.")))
                    }
                    _ = &mut cancelled => {
                        Err(AppError::new("CANCELLED", "Google sign-in was cancelled."))
                    }
                    _ = tokio::time::sleep(SIGN_IN_TIMEOUT) => {
                        Err(sign_in_error("Google sign-in timed out."))
                    }
                }
            }
        };
        server.abort();
        // Whoever cancelled this sign-in already took the sender; after that
        // the slot may belong to a newer sign-in.
        if !matches!(&code, Err(err) if err.code == "CANCELLED") {
            self.cancel_pending().take();
        }

        let granted = self
            .token_request(&[
                ("grant_type", "authorization_code"),
                ("code", &code?),
                ("code_verifier", &verifier),
                ("redirect_uri", &redirect_uri),
            ])
            .await?;
        let Some(refresh_token) = granted.refresh_token else {
            return Err(sign_in_error(
                "Google did not grant offline access. Try signing in again.",
            ));
        };
        self.tokens(move |tokens| tokens.save(&refresh_token))
            .await
            .map_err(|err| {
                let fallback = "This device has no keychain to keep that safely.";
                AppError::new(
                    "NO_KEYCHAIN",
                    if err.is_empty() {
                        fallback.to_owned()
                    } else {
                        err
                    },
                )
            })?;
        self.remember(granted.access_token, granted.expires_in);
        Ok(())
    }

    /// Forgets the sign-in on this device. The token is deliberately not
    /// revoked at Google: revoking one withdraws the user's consent for this
    /// app as a whole, which signs every other device out as well. To cut the
    /// app off everywhere, the user removes it in their Google Account.
    pub async fn sign_out(&self) -> Result<()> {
        self.cancel_sign_in();
        *self.access() = None;
        self.tokens(|tokens| tokens.clear())
            .await
            .map_err(|err| AppError::new("NO_KEYCHAIN", format!("Could not sign out: {err}")))
    }

    pub fn forget_access_token(&self) {
        *self.access() = None;
    }

    fn remember(&self, token: String, expires_in: u64) {
        let expires_at = Instant::now() + Duration::from_secs(expires_in);
        *self.access() = Some(Access { token, expires_at });
    }

    pub async fn access_token(&self) -> Result<String> {
        let fresh = |access: &&Access| {
            access.expires_at.saturating_duration_since(Instant::now()) > Duration::from_secs(60)
        };
        let remembered = self
            .access()
            .as_ref()
            .filter(fresh)
            .map(|access| access.token.clone());
        if let Some(token) = remembered {
            return Ok(token);
        }
        let Some(refresh_token) = self.refresh_token().await else {
            return Err(AppError::new("SIGNED_OUT", "Not signed in to Google."));
        };
        let granted = self
            .token_request(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", &refresh_token),
            ])
            .await?;
        self.remember(granted.access_token.clone(), granted.expires_in);
        Ok(granted.access_token)
    }

    async fn token_request(&self, params: &[(&str, &str)]) -> Result<Granted> {
        let client = self.require_client()?;
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id", &client.client_id)
            .append_pair("client_secret", &client.client_secret)
            .extend_pairs(params)
            .finish();
        // A phone is between networks, or only just back in front, right
        // when the browser hands the sign-in over: a request that did not get
        // through is sent again before the whole sign-in is called off.
        let mut tries = 0;
        let response = loop {
            tries += 1;
            let sent = self
                .http
                .post(&self.endpoints.token_url)
                .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                .timeout(TOKEN_TIMEOUT)
                .body(form.clone())
                .send()
                .await;
            match sent {
                Ok(response) => break response,
                Err(err) if tries == TOKEN_TRIES => return Err(unreachable("Google", err)),
                Err(_) => tokio::time::sleep(TOKEN_PAUSE).await,
            }
        };
        let status = response.status();
        let body: Value = response
            .bytes()
            .await
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or(Value::Null);
        let error = body.get("error").and_then(Value::as_str);

        if !status.is_success() {
            return Err(match error {
                // Access was removed in the Google account, or the token expired.
                Some("invalid_grant") => {
                    let _ = self.tokens(|tokens| tokens.clear()).await;
                    *self.access() = None;
                    AppError::new("SIGNED_OUT", "Google access has expired. Sign in again.")
                }
                Some("invalid_client" | "unauthorized_client") => sign_in_error(
                    "Google does not accept this client ID and secret. Check both in Settings.",
                ),
                Some(error) => sign_in_error(format!("Google rejected the request ({error}).")),
                None => sign_in_error(format!(
                    "Google rejected the request ({}).",
                    status.as_u16()
                )),
            });
        }
        let Some(access_token) = body.get("access_token").and_then(Value::as_str) else {
            return Err(sign_in_error(
                "Google rejected the request (no access token).",
            ));
        };
        Ok(Granted {
            access_token: access_token.to_owned(),
            expires_in: body.get("expires_in").and_then(Value::as_u64).unwrap_or(0),
            refresh_token: body
                .get("refresh_token")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    }
}

impl AccessTokens for GoogleAuth {
    fn access_token(&self) -> BoxFuture<'_, Result<String>> {
        Box::pin(GoogleAuth::access_token(self))
    }

    fn discard<'a>(&'a self, _token: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async move { self.forget_access_token() })
    }
}

/// The page Google sends the browser back to. Runs until aborted.
async fn serve_redirect(listener: TcpListener, state: String, done: mpsc::Sender<Result<String>>) {
    let state: Arc<str> = state.into();
    while let Ok((socket, _)) = listener.accept().await {
        // Each visitor on its own, so one that says nothing holds up nobody.
        tokio::spawn(answer_redirect(socket, state.clone(), done.clone()));
    }
}

async fn answer_redirect(
    mut socket: TcpStream,
    state: Arc<str>,
    done: mpsc::Sender<Result<String>>,
) {
    let head = tokio::time::timeout(Duration::from_secs(10), read_request_head(&mut socket)).await;
    let Ok(Some(target)) = head else { return };
    let query = Url::parse(&format!("http://127.0.0.1{target}")).ok();
    let param = |name: &str| {
        query.as_ref().and_then(|url| {
            url.query_pairs()
                .find(|(key, value)| key == name && !value.is_empty())
        })
    };
    let error = param("error").map(|(_, value)| value.into_owned());
    let received = param("code").map(|(_, value)| value.into_owned());
    let own = param("state").is_some_and(|(_, value)| *value == *state);

    // Anything without this sign-in's own state is somebody else knocking on
    // the port: it can neither finish nor abort the sign-in.
    if !own || (error.is_none() && received.is_none()) {
        let _ = socket
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
        return;
    }

    let (page, outcome) = match (error.as_deref(), received) {
        (None, Some(code)) => (
            done_page("Soffy is connected", "You can close this tab."),
            Ok(code),
        ),
        (error, _) => (
            done_page(
                "Sign-in did not complete",
                "Go back to Soffy and try again.",
            ),
            Err(sign_in_error(if error == Some("access_denied") {
                "Google sign-in was declined."
            } else {
                "Google sign-in failed. Try again."
            })),
        ),
    };
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{page}",
        page.len()
    );
    let _ = socket.write_all(response.as_bytes()).await;
    let _ = socket.shutdown().await;
    let _ = done.try_send(outcome);
}

/// The request target (`/?code=...`) of a GET, or None for anything else.
async fn read_request_head(socket: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    let mut buffer = [0u8; 1024];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = socket.read(&mut buffer).await.ok()?;
        if read == 0 || head.len() + read > 16 * 1024 {
            return None;
        }
        head.extend_from_slice(&buffer[..read]);
    }
    let head = String::from_utf8_lossy(&head);
    let mut request_line = head.lines().next()?.split(' ');
    let (method, target) = (request_line.next()?, request_line.next()?);
    (method == "GET" && target.starts_with('/')).then(|| target.to_owned())
}

fn lenient_string<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<String, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::String(text) => text,
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    })
}

#[derive(Deserialize)]
struct DriveFile {
    id: String,
    // An int64, which Drive writes as text.
    #[serde(deserialize_with = "lenient_string")]
    version: String,
    #[serde(default)]
    size: Option<String>,
}

fn revision_of(file: &DriveFile) -> String {
    format!("{}:{}", file.id, file.version)
}

fn too_large() -> AppError {
    AppError::new(
        "BAD_VAULT",
        "The file in Google Drive is too large to be a Soffy vault.",
    )
}

/// A request that did not get through, with the reason in a few words:
/// "check the connection" alone leaves a person guessing between the network,
/// a VPN and the app. The address is left out, for a Drive one names files.
fn unreachable(what: &str, err: reqwest::Error) -> AppError {
    let err = err.without_url();
    let mut cause: &dyn std::error::Error = &err;
    while let Some(deeper) = cause.source() {
        cause = deeper;
    }
    AppError::new(
        "OFFLINE",
        format!("Cannot reach {what}. Check the internet connection ({cause})."),
    )
}

fn offline(err: reqwest::Error) -> AppError {
    unreachable("Google Drive", err)
}

fn unexpected(status: reqwest::StatusCode) -> AppError {
    AppError::new(
        "DRIVE",
        format!(
            "Google Drive answered {} with something unexpected.",
            status.as_u16()
        ),
    )
}

pub struct DriveBackend {
    tokens: Arc<dyn AccessTokens>,
    http: reqwest::Client,
    api: String,
    upload_api: String,
    /// A request that found no way out is sent once more, a moment later. A
    /// phone cuts the network of an app that is not in front, and hands it
    /// back a moment after the app returns: from the account sheet, or from
    /// the background.
    reconnects: bool,
}

impl DriveBackend {
    /// Drive as the sign-in made in the browser reaches it.
    pub fn new(auth: Arc<GoogleAuth>) -> Self {
        Self {
            http: auth.http.clone(),
            api: auth.endpoints.api.clone(),
            upload_api: auth.endpoints.upload_api.clone(),
            tokens: auth,
            reconnects: false,
        }
    }

    /// Drive reached with tokens from somewhere else: the system's own
    /// sign-in on a phone.
    pub fn with_tokens(tokens: Arc<dyn AccessTokens>, endpoints: &GoogleEndpoints) -> Self {
        Self {
            tokens,
            http: crate::http::client(true, REQUEST_TIMEOUT),
            api: endpoints.api.clone(),
            upload_api: endpoints.upload_api.clone(),
            reconnects: true,
        }
    }

    fn api(&self) -> &str {
        &self.api
    }

    fn upload_api(&self) -> &str {
        &self.upload_api
    }

    async fn create(&self, content: &str) -> Result<String> {
        let boundary = format!("soffy-{}", random_token::<12>());
        let metadata = serde_json::json!({ "name": FILE_NAME, "parents": ["appDataFolder"] });
        let body = [
            format!("--{boundary}"),
            "Content-Type: application/json; charset=UTF-8".into(),
            String::new(),
            metadata.to_string(),
            format!("--{boundary}"),
            "Content-Type: application/json".into(),
            String::new(),
            content.to_owned(),
            format!("--{boundary}--"),
            String::new(),
        ]
        .join("\r\n");
        let url = format!(
            "{}/files?uploadType=multipart&fields=id,version",
            self.upload_api()
        );
        let content_type = format!("multipart/related; boundary={boundary}");
        let response = self
            .request(Method::POST, &url, Some((&content_type, body)))
            .await?;
        self.revision_in(response).await
    }

    async fn revision_in(&self, response: reqwest::Response) -> Result<String> {
        let status = response.status();
        let bytes = response.bytes().await.map_err(offline)?;
        let file: DriveFile = serde_json::from_slice(&bytes).map_err(|_| unexpected(status))?;
        Ok(revision_of(&file))
    }

    async fn delete(&self, file: &DriveFile) -> Result<()> {
        let url = format!("{}/files/{}", self.api(), file.id);
        self.request(Method::DELETE, &url, None).await.map(drop)
    }

    /// E-mail address of the connected account, for display only.
    pub async fn account(&self) -> Option<String> {
        let url = format!("{}/about?fields=user(emailAddress)", self.api());
        let response = self.request(Method::GET, &url, None).await.ok()?;
        let body: Value = serde_json::from_slice(&response.bytes().await.ok()?).ok()?;
        body.get("user")?
            .get("emailAddress")?
            .as_str()
            .map(str::to_owned)
    }

    /// The vault files in the app's Drive folder, newest first. If two
    /// devices both created a file, everyone settles on the newest one.
    async fn list(&self) -> Result<Vec<DriveFile>> {
        #[derive(Deserialize)]
        struct Listing {
            #[serde(default)]
            files: Vec<DriveFile>,
        }
        let url = Url::parse_with_params(
            &format!("{}/files", self.api()),
            &[
                ("spaces", "appDataFolder"),
                ("q", &format!("name = '{FILE_NAME}' and trashed = false")),
                ("fields", "files(id,version,size)"),
                ("orderBy", "modifiedTime desc"),
                ("pageSize", "20"),
            ],
        )
        .map_err(|_| AppError::new("DRIVE", "The address of Google Drive is not a valid one."))?;
        let response = self.request(Method::GET, url.as_str(), None).await?;
        let status = response.status();
        let bytes = response.bytes().await.map_err(offline)?;
        let listing: Listing = serde_json::from_slice(&bytes).map_err(|_| unexpected(status))?;
        Ok(listing.files)
    }

    async fn request(
        &self,
        method: Method,
        url: &str,
        body: Option<(&str, String)>,
    ) -> Result<reqwest::Response> {
        let mut retry = true;
        let mut reconnect = self.reconnects;
        loop {
            let token = self.tokens.access_token().await?;
            let mut request = self
                .http
                .request(method.clone(), url)
                .header(AUTHORIZATION, format!("Bearer {token}"));
            if let Some((content_type, body)) = &body {
                request = request
                    .header(CONTENT_TYPE, *content_type)
                    .body(body.clone());
            }
            let response = match request.send().await {
                Ok(response) => response,
                // Nothing left this device, so sending it again repeats nothing.
                Err(err) if reconnect && err.is_connect() => {
                    reconnect = false;
                    tokio::time::sleep(RECONNECT_PAUSE).await;
                    continue;
                }
                Err(err) => return Err(offline(err)),
            };

            let status = response.status();
            if status == reqwest::StatusCode::UNAUTHORIZED && retry {
                // The access token stopped working early: get a new one, once.
                self.tokens.discard(&token).await;
                retry = false;
                continue;
            }
            if !status.is_success() {
                let detail: String = response
                    .text()
                    .await
                    .unwrap_or_default()
                    .chars()
                    .take(200)
                    .collect();
                let message = format!("Google Drive answered {}. {detail}", status.as_u16());
                return Err(AppError::new("DRIVE", message.trim()));
            }
            return Ok(response);
        }
    }
}

impl SyncBackend for DriveBackend {
    fn read(&self) -> BoxFuture<'_, Result<Option<RemoteFile>>> {
        Box::pin(async move {
            let Some(file) = self.list().await?.into_iter().next() else {
                return Ok(None);
            };
            let claimed = file
                .size
                .as_deref()
                .and_then(|size| size.parse::<u64>().ok());
            if claimed.is_some_and(|size| size > MAX_REMOTE_BYTES as u64) {
                return Err(too_large());
            }
            let url = format!("{}/files/{}?alt=media", self.api(), file.id);
            let mut response = self.request(Method::GET, &url, None).await?;
            // Not trusting the size above: stop reading once it is too much.
            let mut content = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(offline)? {
                if content.len() + chunk.len() > MAX_REMOTE_BYTES {
                    return Err(too_large());
                }
                content.extend_from_slice(&chunk);
            }
            Ok(Some(RemoteFile {
                content: String::from_utf8_lossy(&content).into_owned(),
                revision: revision_of(&file),
            }))
        })
    }

    fn write<'a>(
        &'a self,
        content: &'a str,
        expected: Option<&'a str>,
        fresh: bool,
    ) -> BoxFuture<'a, Result<String>> {
        Box::pin(async move {
            let existing = self.list().await?;
            let current = existing.first();
            if current.map(revision_of).as_deref() != expected {
                return Err(conflict());
            }
            let Some(current) = current else {
                return self.create(content).await;
            };

            // Drive keeps earlier versions of a file that is updated in place.
            if fresh {
                let revision = self.create(content).await?;
                for file in &existing {
                    self.delete(file).await?;
                }
                return Ok(revision);
            }

            let url = format!(
                "{}/files/{}?uploadType=media&fields=id,version",
                self.upload_api(),
                current.id
            );
            let body = Some(("application/json", content.to_owned()));
            let response = self.request(Method::PATCH, &url, body).await?;
            self.revision_in(response).await
        })
    }

    /// Deletes every copy of the vault file in the app's Drive folder.
    fn remove(&self) -> BoxFuture<'_, Result<()>> {
        Box::pin(async move {
            for file in self.list().await? {
                self.delete(&file).await?;
            }
            Ok(())
        })
    }
}

/// The Google side as the sync service sees it: the entered client, the
/// sign-in made with it, and the account it belongs to.
pub struct GoogleAccount {
    pub clients: Arc<ClientSettings>,
    pub auth: Arc<GoogleAuth>,
    pub drive: Arc<DriveBackend>,
}

impl GoogleAccount {
    /// The sign-in, and the Drive folder reached through it. `auth` is to
    /// look its client up in `clients`.
    pub fn new(clients: Arc<ClientSettings>, auth: GoogleAuth) -> Arc<Self> {
        let auth = Arc::new(auth);
        let drive = Arc::new(DriveBackend::new(auth.clone()));
        Arc::new(Self {
            clients,
            auth,
            drive,
        })
    }
}

impl SyncAccount for GoogleAccount {
    fn client(&self) -> (GoogleClientSource, Option<String>) {
        (
            self.clients.source(),
            self.clients.current().map(|client| client.client_id),
        )
    }

    fn signed_in(&self) -> BoxFuture<'_, bool> {
        Box::pin(self.auth.signed_in())
    }

    fn sign_in(&self) -> BoxFuture<'_, Result<()>> {
        Box::pin(self.auth.sign_in())
    }

    fn sign_out(&self) -> BoxFuture<'_, Result<()>> {
        Box::pin(self.auth.sign_out())
    }

    fn account(&self) -> BoxFuture<'_, Option<String>> {
        Box::pin(self.drive.account())
    }
}
