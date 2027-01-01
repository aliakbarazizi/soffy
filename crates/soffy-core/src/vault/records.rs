use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use uuid::Uuid;

use super::merge::tombstone_key;
use super::store::VaultStore;
use crate::error::{AppError, Result, invalid, not_found};
use crate::ssh::keys::{generate_key_pair, inspect_private_key};
use crate::types::{
    AuthMethod, EnvVar, ForwardInput, ForwardKind, GenerateKeyInput, Group, GroupInput, Host,
    HostInput, HostView, ImportKeyInput, KeyView, KnownHost, Num, PortForward, Snippet,
    SnippetInput, SshKey, Stamped, VaultData, VaultView,
};

// ---------- views (what is allowed to leave the core) ----------

pub fn host_view(host: &Host) -> HostView {
    let mut host = host.clone();
    let has_password = host.password.take().is_some_and(|p| !p.is_empty());
    HostView { host, has_password }
}

pub fn key_view(key: &SshKey) -> KeyView {
    KeyView {
        id: key.id.clone(),
        created_at: key.created_at,
        updated_at: key.updated_at,
        label: key.label.clone(),
        key_type: key.key_type.clone(),
        public_key: key.public_key.clone(),
        fingerprint: key.fingerprint.clone(),
        has_passphrase: key.passphrase.as_deref().is_some_and(|p| !p.is_empty()),
    }
}

pub fn vault_view(data: &VaultData) -> VaultView {
    VaultView {
        hosts: data.hosts.iter().map(host_view).collect(),
        groups: data.groups.clone(),
        keys: data.keys.iter().map(key_view).collect(),
        forwards: data.forwards.clone(),
        snippets: data.snippets.clone(),
        known_hosts: data.known_hosts.clone(),
    }
}

// ---------- helpers ----------

fn new_id() -> String {
    Uuid::new_v4().to_string()
}

fn remove_from<T: Stamped>(
    list: &mut Vec<T>,
    tombstones: &mut IndexMap<String, i64>,
    collection: &str,
    id: &str,
    now: i64,
) -> bool {
    let Some(index) = list.iter().position(|item| item.id() == id) else {
        return false;
    };
    list.remove(index);
    tombstones.insert(tombstone_key(collection, id), now);
    true
}

fn upsert<T: Stamped>(list: &mut Vec<T>, record: T) {
    match list.iter().position(|item| item.id() == record.id()) {
        Some(index) => list[index] = record,
        None => list.push(record),
    }
}

fn find<'a, T: Stamped>(list: &'a [T], id: &str) -> Option<&'a T> {
    list.iter().find(|item| item.id() == id)
}

/// The record being edited, or NOT_FOUND when the id names none.
fn existing<T: Stamped + Clone>(list: &[T], id: Option<&str>, what: &str) -> Result<Option<T>> {
    match id {
        Some(id) => find(list, id)
            .cloned()
            .map(Some)
            .ok_or_else(|| not_found(what)),
        None => Ok(None),
    }
}

/// An id is kept only while the record it points at exists.
fn reference<T: Stamped>(list: &[T], id: Option<String>) -> Option<String> {
    id.filter(|id| find(list, id).is_some())
}

fn port(value: Num, what: &str) -> Result<u16> {
    match value.0 {
        Some(n) if n.fract() == 0.0 && (1.0..=65535.0).contains(&n) => Ok(n as u16),
        _ => Err(invalid(format!("{what} must be between 1 and 65535."))),
    }
}

fn clamp(value: Num, min: u32, max: u32, fallback: u32) -> u32 {
    match value.0 {
        Some(n) if n.is_finite() => (n + 0.5).floor().clamp(f64::from(min), f64::from(max)) as u32,
        _ => fallback,
    }
}

static ENV_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("^[A-Za-z_][A-Za-z0-9_]*$").expect("a valid pattern"));

// ---------- hosts ----------

pub async fn save_host(store: &VaultStore, input: HostInput) -> Result<HostView> {
    let address = input.address.trim().to_owned();
    if address.is_empty() {
        return Err(invalid("Address is required."));
    }
    if input.jump_host_id.is_some() && input.jump_host_id == input.id {
        return Err(invalid("A host cannot be its own jump host."));
    }

    store
        .mutate(move |data, now| {
            let existing = existing(&data.hosts, input.id.as_deref(), "Host")?;
            let auth = match input.auth.as_str() {
                "key" => AuthMethod::Key,
                "agent" => AuthMethod::Agent,
                _ => AuthMethod::Password,
            };

            let mut tags: Vec<String> = Vec::new();
            for tag in input
                .tags
                .iter()
                .map(|t| t.trim())
                .filter(|t| !t.is_empty())
            {
                if !tags.iter().any(|seen| seen == tag) {
                    tags.push(tag.to_owned());
                }
            }

            let label = input.label.trim();
            let mut host = Host {
                id: existing.as_ref().map_or_else(new_id, |h| h.id.clone()),
                created_at: existing.as_ref().map_or(now, |h| h.created_at),
                updated_at: now,
                label: if label.is_empty() {
                    address.clone()
                } else {
                    label.to_owned()
                },
                port: port(input.port, "Port")?,
                username: input.username.trim().to_owned(),
                auth,
                key_id: reference(&data.keys, input.key_id),
                group_id: reference(&data.groups, input.group_id),
                tags,
                color: input.color.filter(|c| !c.is_empty()),
                jump_host_id: reference(&data.hosts, input.jump_host_id),
                startup_command: input.startup_command,
                keep_alive_seconds: clamp(input.keep_alive_seconds, 0, 3600, 30),
                connect_timeout_seconds: clamp(input.connect_timeout_seconds, 3, 300, 20),
                agent_forwarding: input.agent_forwarding,
                env: input
                    .env
                    .into_iter()
                    .map(|e| EnvVar {
                        name: e.name.trim().to_owned(),
                        value: e.value,
                    })
                    .filter(|e| ENV_NAME.is_match(&e.name))
                    .collect(),
                terminal_font_size: match input.terminal_font_size.0 {
                    Some(n) if n != 0.0 && !n.is_nan() => {
                        Some(clamp(input.terminal_font_size, 8, 32, 13))
                    }
                    _ => None,
                },
                notes: input.notes,
                password: None,
                os: None,
                extra: existing
                    .as_ref()
                    .map(|h| h.extra.clone())
                    .unwrap_or_default(),
                address,
            };

            // Not given keeps what is stored, null or "" clears it. A host
            // that signs in with a key or the agent keeps no password: nobody
            // could see it there.
            let password = match input.password {
                None => existing.as_ref().and_then(|h| h.password.clone()),
                Some(given) => given,
            };
            if host.auth == AuthMethod::Password {
                host.password = password.filter(|p| !p.is_empty());
            }

            // The detected system belongs to the machine: keep it unless the
            // address now points somewhere else.
            if let Some(old) = &existing
                && old.address == host.address
                && old.port == host.port
            {
                host.os = old.os.clone().filter(|os| !os.is_empty());
            }

            let view = host_view(&host);
            upsert(&mut data.hosts, host);
            Ok(view)
        })
        .await
}

/// Records the system a host turned out to run. Writes only when it changed.
pub async fn set_host_os(store: &VaultStore, id: &str, os: &str) -> Result<()> {
    let unchanged = store.read(|data| match find(&data.hosts, id) {
        Some(host) => host.os.as_deref() == Some(os),
        None => true,
    })?;
    if unchanged {
        return Ok(());
    }
    store
        .mutate(|data, now| {
            if let Some(record) = data.hosts.iter_mut().find(|h| h.id == id) {
                record.os = Some(os.to_owned());
                record.updated_at = now;
            }
            Ok(())
        })
        .await
}

pub async fn delete_host(store: &VaultStore, id: &str) -> Result<()> {
    store
        .mutate(|data, now| {
            if !remove_from(&mut data.hosts, &mut data.tombstones, "hosts", id, now) {
                return Ok(());
            }
            let orphaned: Vec<String> = data
                .forwards
                .iter()
                .filter(|f| f.host_id == id)
                .map(|f| f.id.clone())
                .collect();
            for forward in orphaned {
                remove_from(
                    &mut data.forwards,
                    &mut data.tombstones,
                    "forwards",
                    &forward,
                    now,
                );
            }
            for host in &mut data.hosts {
                if host.jump_host_id.as_deref() == Some(id) {
                    host.jump_host_id = None;
                    host.updated_at = now;
                }
            }
            Ok(())
        })
        .await
}

/// The stored password of a host, for the "show password" button.
pub fn reveal_password(store: &VaultStore, host_id: &str) -> Result<Option<String>> {
    store
        .read(|data| find(&data.hosts, host_id).map(|h| h.password.clone()))?
        .ok_or_else(|| not_found("Host"))
}

// ---------- groups ----------

pub async fn save_group(store: &VaultStore, input: GroupInput) -> Result<Group> {
    let name = input.name.trim().to_owned();
    if name.is_empty() {
        return Err(invalid("Group name is required."));
    }
    store
        .mutate(move |data, now| {
            let existing = existing(&data.groups, input.id.as_deref(), "Group")?;
            let group = Group {
                id: existing.as_ref().map_or_else(new_id, |g| g.id.clone()),
                created_at: existing.as_ref().map_or(now, |g| g.created_at),
                updated_at: now,
                name,
                extra: existing.map(|g| g.extra).unwrap_or_default(),
            };
            upsert(&mut data.groups, group.clone());
            Ok(group)
        })
        .await
}

pub async fn delete_group(store: &VaultStore, id: &str) -> Result<()> {
    store
        .mutate(|data, now| {
            if !remove_from(&mut data.groups, &mut data.tombstones, "groups", id, now) {
                return Ok(());
            }
            for host in &mut data.hosts {
                if host.group_id.as_deref() == Some(id) {
                    host.group_id = None;
                    host.updated_at = now;
                }
            }
            Ok(())
        })
        .await
}

// ---------- keys ----------

pub async fn add_key(store: &VaultStore, input: ImportKeyInput) -> Result<KeyView> {
    let private_key = format!("{}\n", input.private_key.trim());
    let passphrase = input.passphrase.filter(|p| !p.is_empty());
    let details = inspect_private_key(&private_key, passphrase.as_deref())?;
    store
        .mutate(move |data, now| {
            if let Some(duplicate) = data
                .keys
                .iter()
                .find(|k| k.fingerprint == details.fingerprint)
            {
                return Err(invalid(format!(
                    "This key is already in the vault as \"{}\".",
                    duplicate.label
                )));
            }
            let label = input.label.trim();
            let key = SshKey {
                id: new_id(),
                created_at: now,
                updated_at: now,
                label: if label.is_empty() {
                    details.key_type.clone()
                } else {
                    label.to_owned()
                },
                key_type: details.key_type,
                private_key,
                public_key: details.public_key,
                fingerprint: details.fingerprint,
                passphrase,
                extra: Default::default(),
            };
            let view = key_view(&key);
            data.keys.push(key);
            Ok(view)
        })
        .await
}

pub async fn generate_key(store: &VaultStore, input: GenerateKeyInput) -> Result<KeyView> {
    let label = match input.label.trim() {
        "" => format!("{} key", input.algorithm.as_str()),
        label => label.to_owned(),
    };
    let comment = label.split_whitespace().collect::<Vec<_>>().join("-");
    let algorithm = input.algorithm;
    let (private_key, _public) =
        tokio::task::spawn_blocking(move || generate_key_pair(algorithm, &comment))
            .await
            .map_err(|_| AppError::new("KEYGEN", "Could not generate the key."))??;
    add_key(
        store,
        ImportKeyInput {
            label,
            private_key,
            passphrase: None,
        },
    )
    .await
}

pub async fn rename_key(store: &VaultStore, id: &str, label: &str) -> Result<KeyView> {
    let next = label.trim().to_owned();
    if next.is_empty() {
        return Err(invalid("Key name is required."));
    }
    store
        .mutate(move |data, now| {
            let key = data
                .keys
                .iter_mut()
                .find(|k| k.id == id)
                .ok_or_else(|| not_found("Key"))?;
            key.label = next;
            key.updated_at = now;
            Ok(key_view(key))
        })
        .await
}

pub async fn delete_key(store: &VaultStore, id: &str) -> Result<()> {
    store
        .mutate(|data, now| {
            if !remove_from(&mut data.keys, &mut data.tombstones, "keys", id, now) {
                return Ok(());
            }
            for host in &mut data.hosts {
                if host.key_id.as_deref() == Some(id) {
                    host.key_id = None;
                    host.updated_at = now;
                }
            }
            Ok(())
        })
        .await
}

/// A private key as stored, for the "show private key" button.
pub fn reveal_private_key(store: &VaultStore, id: &str) -> Result<String> {
    store
        .read(|data| find(&data.keys, id).map(|k| k.private_key.clone()))?
        .ok_or_else(|| not_found("Key"))
}

// ---------- port forwards ----------

pub async fn save_forward(store: &VaultStore, input: ForwardInput) -> Result<PortForward> {
    let kind = match input.kind.as_str() {
        "remote" => ForwardKind::Remote,
        "dynamic" => ForwardKind::Dynamic,
        _ => ForwardKind::Local,
    };
    store
        .mutate(move |data, now| {
            let existing = existing(&data.forwards, input.id.as_deref(), "Port forward")?;
            if find(&data.hosts, &input.host_id).is_none() {
                return Err(invalid("Pick a host for this forward."));
            }

            let dynamic = kind == ForwardKind::Dynamic;
            let dest_address = input.dest_address.trim().to_owned();
            if !dynamic && dest_address.is_empty() {
                return Err(invalid("Destination address is required."));
            }
            let bind_address = input.bind_address.trim();

            let mut forward = PortForward {
                id: existing.as_ref().map_or_else(new_id, |f| f.id.clone()),
                created_at: existing.as_ref().map_or(now, |f| f.created_at),
                updated_at: now,
                label: input.label.trim().to_owned(),
                host_id: input.host_id,
                kind,
                bind_address: if bind_address.is_empty() {
                    "127.0.0.1"
                } else {
                    bind_address
                }
                .to_owned(),
                bind_port: port(input.bind_port, "Listen port")?,
                dest_address: if dynamic { String::new() } else { dest_address },
                dest_port: if dynamic {
                    0
                } else {
                    port(input.dest_port, "Destination port")?
                },
                auto_start: input.auto_start,
                extra: existing.map(|f| f.extra).unwrap_or_default(),
            };
            if forward.label.is_empty() {
                forward.label = if dynamic {
                    format!("SOCKS on {}", forward.bind_port)
                } else {
                    format!(
                        "{} \u{2192} {}:{}",
                        forward.bind_port, forward.dest_address, forward.dest_port
                    )
                };
            }
            upsert(&mut data.forwards, forward.clone());
            Ok(forward)
        })
        .await
}

pub async fn delete_forward(store: &VaultStore, id: &str) -> Result<()> {
    store
        .mutate(|data, now| {
            remove_from(
                &mut data.forwards,
                &mut data.tombstones,
                "forwards",
                id,
                now,
            );
            Ok(())
        })
        .await
}

// ---------- snippets ----------

pub async fn save_snippet(store: &VaultStore, input: SnippetInput) -> Result<Snippet> {
    if input.command.trim().is_empty() {
        return Err(invalid("Command is required."));
    }
    store
        .mutate(move |data, now| {
            let existing = existing(&data.snippets, input.id.as_deref(), "Snippet")?;
            let label = match input.label.trim() {
                // Unnamed: the start of its first line.
                "" => input
                    .command
                    .trim()
                    .lines()
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(40)
                    .collect(),
                label => label.to_owned(),
            };
            let snippet = Snippet {
                id: existing.as_ref().map_or_else(new_id, |s| s.id.clone()),
                created_at: existing.as_ref().map_or(now, |s| s.created_at),
                updated_at: now,
                label,
                command: input.command,
                extra: existing.map(|s| s.extra).unwrap_or_default(),
            };
            upsert(&mut data.snippets, snippet.clone());
            Ok(snippet)
        })
        .await
}

pub async fn delete_snippet(store: &VaultStore, id: &str) -> Result<()> {
    store
        .mutate(|data, now| {
            remove_from(
                &mut data.snippets,
                &mut data.tombstones,
                "snippets",
                id,
                now,
            );
            Ok(())
        })
        .await
}

// ---------- known hosts ----------

pub fn known_host_id(host: &str, port: u16) -> String {
    format!("{host}:{port}")
}

pub async fn trust_host_key(
    store: &VaultStore,
    id: &str,
    key_type: &str,
    fingerprint: &str,
) -> Result<()> {
    store
        .mutate(|data, now| {
            let existing = find(&data.known_hosts, id).cloned();
            upsert(
                &mut data.known_hosts,
                KnownHost {
                    id: id.to_owned(),
                    created_at: existing.as_ref().map_or(now, |k| k.created_at),
                    updated_at: now,
                    key_type: key_type.to_owned(),
                    fingerprint: fingerprint.to_owned(),
                    extra: existing.map(|k| k.extra).unwrap_or_default(),
                },
            );
            Ok(())
        })
        .await
}

pub async fn delete_known_host(store: &VaultStore, id: &str) -> Result<()> {
    store
        .mutate(|data, now| {
            remove_from(
                &mut data.known_hosts,
                &mut data.tombstones,
                "knownHosts",
                id,
                now,
            );
            Ok(())
        })
        .await
}
