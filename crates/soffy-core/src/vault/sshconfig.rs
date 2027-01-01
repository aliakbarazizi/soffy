use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use super::records::{add_key, save_host};
use super::store::VaultStore;
use crate::error::{AppError, Result};
use crate::types::{HostInput, ImportKeyInput, Num};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConfigHost {
    pub alias: String,
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: Option<f64>,
    pub identity_file: Option<String>,
    pub proxy_jump: Option<String>,
}

static LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\S+?)(?:\s*=\s*|\s+)(.+)$").expect("a valid pattern"));

fn set_once<T>(slot: &mut Option<T>, value: Option<T>) {
    // As in OpenSSH, the first value given for an option wins.
    if slot.is_none() {
        *slot = value;
    }
}

/// Reads the parts of an OpenSSH client config that map onto a saved host.
/// Wildcard patterns are not hosts; `Host *` only supplies defaults.
pub fn parse_ssh_config(text: &str) -> Vec<ConfigHost> {
    // Index 0 holds what `Host *` sets; the hosts follow.
    let mut entries = vec![ConfigHost::default()];
    let mut current: Vec<usize> = Vec::new();

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(parts) = LINE.captures(line) else {
            continue;
        };
        let keyword = parts[1].to_lowercase();
        let value = parts[2].trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(value)
            .to_owned();

        match keyword.as_str() {
            "match" => current.clear(),
            "host" => {
                current.clear();
                for pattern in value.split_whitespace() {
                    if pattern == "*" {
                        current.push(0);
                    } else if !pattern.contains(['*', '?', '!']) {
                        entries.push(ConfigHost {
                            alias: pattern.to_owned(),
                            ..Default::default()
                        });
                        current.push(entries.len() - 1);
                    }
                }
            }
            _ => {
                for &index in &current {
                    let target = &mut entries[index];
                    match keyword.as_str() {
                        "hostname" => set_once(&mut target.host_name, Some(value.clone())),
                        "user" => set_once(&mut target.user, Some(value.clone())),
                        "port" => {
                            set_once(&mut target.port, value.parse().ok().filter(|p| *p != 0.0))
                        }
                        "identityfile" => set_once(&mut target.identity_file, Some(value.clone())),
                        "proxyjump" => set_once(&mut target.proxy_jump, Some(value.clone())),
                        _ => {}
                    }
                }
            }
        }
    }

    let defaults = entries.remove(0);
    for host in &mut entries {
        set_once(&mut host.user, defaults.user.clone());
        set_once(&mut host.port, defaults.port);
        set_once(&mut host.identity_file, defaults.identity_file.clone());
    }
    entries
}

fn expand_home(file: &str, home: &Path) -> PathBuf {
    if file == "~" {
        return home.to_owned();
    }
    match file.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(file.replace("%d", &home.to_string_lossy())),
    }
}

fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned())
}

fn local_user() -> String {
    ["USER", "LOGNAME", "USERNAME"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
        .unwrap_or_default()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Imported {
    pub hosts: usize,
    pub keys: usize,
}

/// Adds hosts (and their unencrypted key files) from `~/.ssh/config` to the vault.
pub async fn import_ssh_config(store: &VaultStore, home: &Path) -> Result<Imported> {
    let file = home.join(".ssh").join("config");
    let text = tokio::fs::read_to_string(&file).await.map_err(|_| {
        AppError::new(
            "NOT_FOUND",
            format!("No SSH config found at {}.", file.display()),
        )
    })?;

    let parsed = parse_ssh_config(&text);
    let existing: HashSet<String> =
        store.read(|data| data.hosts.iter().map(|h| h.label.clone()).collect())?;
    let mut added: HashMap<String, String> = HashMap::new();
    let mut keys = 0;

    for entry in &parsed {
        if existing.contains(&entry.alias) || added.contains_key(&entry.alias) {
            continue;
        }

        let mut key_id = None;
        if let Some(identity) = &entry.identity_file
            && let Ok(private_key) = tokio::fs::read_to_string(expand_home(identity, home)).await
        {
            let label = file_name(identity);
            let input = ImportKeyInput {
                label: label.clone(),
                private_key,
                passphrase: None,
            };
            key_id = match add_key(store, input).await {
                Ok(key) => {
                    keys += 1;
                    Some(key.id)
                }
                // Already imported, encrypted, or unreadable: reuse a
                // matching key if present.
                Err(_) => store.read(|data| {
                    data.keys
                        .iter()
                        .find(|k| k.label == label)
                        .map(|k| k.id.clone())
                })?,
            };
        }

        let saved = save_host(
            store,
            HostInput {
                label: entry.alias.clone(),
                address: entry
                    .host_name
                    .clone()
                    .unwrap_or_else(|| entry.alias.clone()),
                port: Num(Some(entry.port.unwrap_or(22.0))),
                username: entry.user.clone().unwrap_or_else(local_user),
                auth: if key_id.is_some() { "key" } else { "agent" }.into(),
                key_id,
                keep_alive_seconds: 30.into(),
                connect_timeout_seconds: 20.into(),
                ..HostInput::default()
            },
        )
        .await?;
        added.insert(entry.alias.clone(), saved.host.id);
    }

    // Second pass: link jump hosts now that every alias has an id.
    let id_by_label: HashMap<String, String> = store.read(|data| {
        data.hosts
            .iter()
            .map(|h| (h.label.clone(), h.id.clone()))
            .collect()
    })?;
    for entry in &parsed {
        let Some(id) = added.get(&entry.alias) else {
            continue;
        };
        let jump_alias = entry
            .proxy_jump
            .as_deref()
            .and_then(|j| j.split(',').next())
            .map(str::trim);
        let Some(jump_id) = jump_alias.and_then(|alias| id_by_label.get(alias)) else {
            continue;
        };
        if jump_id == id {
            continue;
        }
        store
            .mutate(|data, now| {
                if let Some(host) = data.hosts.iter_mut().find(|h| &h.id == id) {
                    host.jump_host_id = Some(jump_id.clone());
                    host.updated_at = now;
                }
                Ok(())
            })
            .await?;
    }

    Ok(Imported {
        hosts: added.len(),
        keys,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_hosts_defaults_and_first_values() {
        let hosts = parse_ssh_config(
            "# comment\n\
             Host web db-*\n\
             \tHostName 10.0.0.5\n\
             \tUser deploy\n\
             \tUser ignored\n\
             \tPort 2222\n\
             Host bastion\n\
             \tHostName=\"bastion.example.test\"\n\
             \tIdentityFile ~/.ssh/id_bastion\n\
             \tProxyJump web, other\n\
             Match host *.internal\n\
             \tUser nobody\n\
             Host *\n\
             \tUser fallback\n\
             \tPort 22\n",
        );
        assert_eq!(hosts.len(), 2);
        assert_eq!(hosts[0].alias, "web");
        assert_eq!(hosts[0].host_name.as_deref(), Some("10.0.0.5"));
        assert_eq!(hosts[0].user.as_deref(), Some("deploy"));
        assert_eq!(hosts[0].port, Some(2222.0));
        assert_eq!(hosts[1].host_name.as_deref(), Some("bastion.example.test"));
        assert_eq!(hosts[1].user.as_deref(), Some("fallback"));
        assert_eq!(hosts[1].port, Some(22.0));
        assert_eq!(hosts[1].identity_file.as_deref(), Some("~/.ssh/id_bastion"));
        assert_eq!(hosts[1].proxy_jump.as_deref(), Some("web, other"));
    }

    #[test]
    fn expands_the_home_folder() {
        let home = Path::new("/home/someone");
        assert_eq!(expand_home("~", home), home);
        assert_eq!(expand_home("~/.ssh/id", home), home.join(".ssh/id"));
        assert_eq!(
            expand_home("%d/keys/id", home),
            PathBuf::from("/home/someone/keys/id")
        );
        assert_eq!(expand_home("/abs/id", home), PathBuf::from("/abs/id"));
    }
}
