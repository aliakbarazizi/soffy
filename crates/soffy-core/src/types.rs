//! Domain types. They serialize to the JSON the interface reads
//! (`src/shared/types.ts`) and the vault file holds: same names, and a fixed
//! field order, because two records with one timestamp are told apart by
//! their text.

use indexmap::IndexMap;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

pub type Id = String;

/// Every synced record carries these so two copies of the vault can be merged.
pub trait Stamped {
    fn id(&self) -> &str;
    fn updated_at(&self) -> i64;
}

macro_rules! stamped {
    ($($record:ty),*) => {$(
        impl Stamped for $record {
            fn id(&self) -> &str {
                &self.id
            }
            fn updated_at(&self) -> i64 {
                self.updated_at
            }
        }
    )*};
}

// ---------- hosts ----------

/// `password` with nothing stored means "ask on every connect".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthMethod {
    #[default]
    Password,
    Key,
    Agent,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnvVar {
    #[serde(deserialize_with = "text")]
    pub name: String,
    #[serde(deserialize_with = "text")]
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Host {
    pub id: Id,
    pub created_at: i64,
    pub updated_at: i64,
    pub label: String,
    pub address: String,
    pub port: u16,
    pub username: String,
    pub auth: AuthMethod,
    pub key_id: Option<Id>,
    pub group_id: Option<Id>,
    pub tags: Vec<String>,
    pub color: Option<String>,
    pub jump_host_id: Option<Id>,
    pub startup_command: String,
    pub keep_alive_seconds: u32,
    pub connect_timeout_seconds: u32,
    pub agent_forwarding: bool,
    pub env: Vec<EnvVar>,
    pub terminal_font_size: Option<u32>,
    pub notes: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// The server's system, looked up once after connecting (`ubuntu`,
    /// `debian`, `macos`, ...; `unknown` when it would not say). Missing: not
    /// looked up yet. Set by the app, never by the person.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    /// Fields a newer build wrote: kept, so syncing through this one loses nothing.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// What the UI gets: same record, secret replaced by a flag.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostView {
    #[serde(flatten)]
    pub host: Host,
    pub has_password: bool,
}

/// A number as the UI sends it: possibly missing, a string, or not a number.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Num(pub Option<f64>);

impl<'de> Deserialize<'de> for Num {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Num(match Value::deserialize(deserializer)? {
            Value::Number(n) => n.as_f64(),
            Value::String(s) if s.trim().is_empty() => Some(0.0),
            Value::String(s) => s.trim().parse().ok(),
            Value::Bool(b) => Some(f64::from(u8::from(b))),
            // JSON has no NaN: a field the person emptied arrives as null.
            _ => None,
        }))
    }
}

macro_rules! num_from {
    ($($int:ty),*) => {$(
        impl From<$int> for Num {
            fn from(value: $int) -> Self {
                Num(Some(f64::from(value)))
            }
        }
    )*};
}
num_from!(u8, u16, u32, i32, f64);

/// Anything that is not a string counts as empty, as the UI may send null.
fn text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::String(s) => s,
        _ => String::new(),
    })
}

fn texts<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Array(items) => items
            .into_iter()
            .map(|item| match item {
                Value::String(s) => s,
                _ => String::new(),
            })
            .collect(),
        _ => Vec::new(),
    })
}

fn optional_text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::String(s) if !s.is_empty() => Some(s),
        _ => None,
    })
}

fn flag<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Bool(b) => b,
        Value::Null => false,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    })
}

/// Tells "not given" (None) from "given as null" (Some(None)).
fn given<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Option<String>>, D::Error> {
    Ok(Some(optional_text(deserializer)?))
}

fn env_vars<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<EnvVar>, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Array(items) => items
            .into_iter()
            .filter_map(|item| serde_json::from_value(item).ok())
            .collect(),
        _ => Vec::new(),
    })
}

/// `password`: None keeps the stored one, Some(None) clears it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HostInput {
    #[serde(deserialize_with = "optional_text")]
    pub id: Option<Id>,
    #[serde(deserialize_with = "text")]
    pub label: String,
    #[serde(deserialize_with = "text")]
    pub address: String,
    pub port: Num,
    #[serde(deserialize_with = "text")]
    pub username: String,
    #[serde(deserialize_with = "text")]
    pub auth: String,
    #[serde(deserialize_with = "optional_text")]
    pub key_id: Option<Id>,
    #[serde(deserialize_with = "optional_text")]
    pub group_id: Option<Id>,
    #[serde(deserialize_with = "texts")]
    pub tags: Vec<String>,
    #[serde(deserialize_with = "optional_text")]
    pub color: Option<String>,
    #[serde(deserialize_with = "optional_text")]
    pub jump_host_id: Option<Id>,
    #[serde(deserialize_with = "text")]
    pub startup_command: String,
    pub keep_alive_seconds: Num,
    pub connect_timeout_seconds: Num,
    #[serde(deserialize_with = "flag")]
    pub agent_forwarding: bool,
    #[serde(deserialize_with = "env_vars")]
    pub env: Vec<EnvVar>,
    pub terminal_font_size: Num,
    #[serde(deserialize_with = "text")]
    pub notes: String,
    #[serde(deserialize_with = "given")]
    pub password: Option<Option<String>>,
}

impl Default for HostInput {
    fn default() -> Self {
        Self {
            id: None,
            label: String::new(),
            address: String::new(),
            port: Num(None),
            username: String::new(),
            auth: "password".into(),
            key_id: None,
            group_id: None,
            tags: Vec::new(),
            color: None,
            jump_host_id: None,
            startup_command: String::new(),
            keep_alive_seconds: Num(None),
            connect_timeout_seconds: Num(None),
            agent_forwarding: false,
            env: Vec::new(),
            terminal_font_size: Num(None),
            notes: String::new(),
            password: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Group {
    pub id: Id,
    pub created_at: i64,
    pub updated_at: i64,
    pub name: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GroupInput {
    #[serde(deserialize_with = "optional_text")]
    pub id: Option<Id>,
    #[serde(deserialize_with = "text")]
    pub name: String,
}

// ---------- keys ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyAlgorithm {
    Ed25519,
    Rsa,
    Ecdsa,
}

impl KeyAlgorithm {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ed25519 => "ed25519",
            Self::Rsa => "rsa",
            Self::Ecdsa => "ecdsa",
        }
    }
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SshKey {
    pub id: Id,
    pub created_at: i64,
    pub updated_at: i64,
    pub label: String,
    pub key_type: String,
    pub private_key: String,
    pub public_key: String,
    pub fingerprint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub passphrase: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

// Hand-written so a stray `{:?}` can never print a private key.
impl std::fmt::Debug for SshKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshKey")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("key_type", &self.key_type)
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyView {
    pub id: Id,
    pub created_at: i64,
    pub updated_at: i64,
    pub label: String,
    pub key_type: String,
    pub public_key: String,
    pub fingerprint: String,
    pub has_passphrase: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct GenerateKeyInput {
    #[serde(deserialize_with = "text")]
    pub label: String,
    pub algorithm: KeyAlgorithm,
}

impl Default for GenerateKeyInput {
    fn default() -> Self {
        Self {
            label: String::new(),
            algorithm: KeyAlgorithm::Ed25519,
        }
    }
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImportKeyInput {
    #[serde(deserialize_with = "text")]
    pub label: String,
    #[serde(deserialize_with = "text")]
    pub private_key: String,
    #[serde(deserialize_with = "optional_text")]
    pub passphrase: Option<String>,
}

// ---------- port forwarding ----------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ForwardKind {
    #[default]
    Local,
    Remote,
    Dynamic,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PortForward {
    pub id: Id,
    pub created_at: i64,
    pub updated_at: i64,
    pub label: String,
    pub host_id: Id,
    pub kind: ForwardKind,
    /// local/dynamic: listens on this device. remote: listens on the server.
    pub bind_address: String,
    pub bind_port: u16,
    /// Unused for dynamic (SOCKS) forwards.
    pub dest_address: String,
    pub dest_port: u16,
    pub auto_start: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ForwardInput {
    #[serde(deserialize_with = "optional_text")]
    pub id: Option<Id>,
    #[serde(deserialize_with = "text")]
    pub label: String,
    #[serde(deserialize_with = "text")]
    pub host_id: Id,
    #[serde(deserialize_with = "text")]
    pub kind: String,
    #[serde(deserialize_with = "text")]
    pub bind_address: String,
    pub bind_port: Num,
    #[serde(deserialize_with = "text")]
    pub dest_address: String,
    pub dest_port: Num,
    #[serde(deserialize_with = "flag")]
    pub auto_start: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ForwardState {
    Stopped,
    Starting,
    Running,
    Error,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ForwardStatus {
    pub id: Id,
    pub state: ForwardState,
    pub error: Option<String>,
    pub connections: usize,
}

// ---------- snippets / known hosts ----------

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Snippet {
    pub id: Id,
    pub created_at: i64,
    pub updated_at: i64,
    pub label: String,
    pub command: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SnippetInput {
    #[serde(deserialize_with = "optional_text")]
    pub id: Option<Id>,
    #[serde(deserialize_with = "text")]
    pub label: String,
    #[serde(deserialize_with = "text")]
    pub command: String,
}

/// id is `host:port`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct KnownHost {
    pub id: Id,
    pub created_at: i64,
    pub updated_at: i64,
    pub key_type: String,
    pub fingerprint: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

stamped!(Host, Group, SshKey, PortForward, Snippet, KnownHost);

// ---------- vault ----------

pub const COLLECTIONS: [&str; 6] = [
    "hosts",
    "groups",
    "keys",
    "forwards",
    "snippets",
    "knownHosts",
];

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultData {
    pub schema: u32,
    pub hosts: Vec<Host>,
    pub groups: Vec<Group>,
    pub keys: Vec<SshKey>,
    pub forwards: Vec<PortForward>,
    pub snippets: Vec<Snippet>,
    pub known_hosts: Vec<KnownHost>,
    /// `<collection>:<id>` -> time of deletion, so deletes survive a merge.
    pub tombstones: IndexMap<String, i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultView {
    pub hosts: Vec<HostView>,
    pub groups: Vec<Group>,
    pub keys: Vec<KeyView>,
    pub forwards: Vec<PortForward>,
    pub snippets: Vec<Snippet>,
    pub known_hosts: Vec<KnownHost>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultStatus {
    pub exists: bool,
    pub unlocked: bool,
    /// The OS keychain is usable, so "stay unlocked on this device" can be offered.
    pub can_remember: bool,
}

// ---------- prompts raised while connecting ----------

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PromptField {
    pub label: String,
    pub secret: bool,
}

/// Set when the question and its labels were written by the server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FromServer {
    pub address: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputRequest {
    pub title: String,
    pub message: String,
    pub fields: Vec<PromptField>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_server: Option<FromServer>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostKeyRequest {
    pub host: String,
    pub port: u16,
    pub key_type: String,
    pub fingerprint: String,
    /// Set when the server presents a different key than the one saved.
    pub previous_fingerprint: Option<String>,
}

// ---------- terminal ----------

/// How far a connection has got, so the UI can show the steps rather than a
/// bare spinner: reaching the jump host, reaching the target, authenticating.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ConnectStage {
    Jump,
    Reaching,
    Authenticating,
}

// ---------- sftp ----------

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    /// ms since epoch
    pub mtime: u64,
    pub mode: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteRef {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
}

/// A file or folder of this device, as the file manager lists it next to
/// the server's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    /// ms since epoch
    pub mtime: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalListing {
    /// The folder that was listed, as this device writes it.
    pub path: String,
    /// None at the top: there is nothing to go up to.
    pub parent: Option<String>,
    pub entries: Vec<LocalEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TransferDirection {
    Upload,
    Download,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TransferState {
    Queued,
    Active,
    Done,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    pub id: String,
    pub session_id: String,
    pub direction: TransferDirection,
    pub name: String,
    pub local_path: String,
    pub remote_path: String,
    pub size: u64,
    pub transferred: u64,
    pub state: TransferState,
    pub error: Option<String>,
}
