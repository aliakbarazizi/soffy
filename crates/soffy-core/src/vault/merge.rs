use indexmap::IndexMap;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::error::{AppError, Result};
use crate::types::{Stamped, VaultData};

pub fn empty_vault() -> VaultData {
    VaultData {
        schema: 1,
        hosts: Vec::new(),
        groups: Vec::new(),
        keys: Vec::new(),
        forwards: Vec::new(),
        snippets: Vec::new(),
        known_hosts: Vec::new(),
        tombstones: IndexMap::new(),
    }
}

pub fn tombstone_key(collection: &str, id: &str) -> String {
    format!("{collection}:{id}")
}

fn sorted(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|(a, _), (b, _)| a.cmp(b));
            Value::Object(entries.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

/// Stable text form: same content gives the same string on every device.
pub fn canonical(data: &VaultData) -> String {
    let mut ordered = data.clone();
    ordered.hosts.sort_by(|a, b| a.id.cmp(&b.id));
    ordered.groups.sort_by(|a, b| a.id.cmp(&b.id));
    ordered.keys.sort_by(|a, b| a.id.cmp(&b.id));
    ordered.forwards.sort_by(|a, b| a.id.cmp(&b.id));
    ordered.snippets.sort_by(|a, b| a.id.cmp(&b.id));
    ordered.known_hosts.sort_by(|a, b| a.id.cmp(&b.id));
    let value = serde_json::to_value(&ordered).expect("a vault always serializes");
    sorted(value).to_string()
}

fn text_of<T: Serialize>(record: &T) -> String {
    serde_json::to_string(record).expect("a record always serializes")
}

fn replaces<T: Stamped + Serialize>(candidate: &T, seen: &T) -> bool {
    if candidate.updated_at() != seen.updated_at() {
        return candidate.updated_at() > seen.updated_at();
    }
    // Same timestamp on both sides: pick by content so every device picks the same one.
    text_of(candidate) > text_of(seen)
}

fn merge_collection<T: Stamped + Serialize + Clone>(
    name: &str,
    a: &[T],
    b: &[T],
    tombstones: &IndexMap<String, i64>,
) -> Vec<T> {
    let mut by_id: IndexMap<String, T> = IndexMap::new();
    for item in a.iter().chain(b) {
        match by_id.get_mut(item.id()) {
            Some(seen) if replaces(item, seen) => *seen = item.clone(),
            Some(_) => {}
            None => {
                by_id.insert(item.id().to_owned(), item.clone());
            }
        }
    }
    by_id
        .into_values()
        .filter(
            |item| match tombstones.get(&tombstone_key(name, item.id())) {
                Some(&deleted_at) => item.updated_at() > deleted_at,
                None => true,
            },
        )
        .collect()
}

/// Combines two copies of the vault record by record. The most recently edited
/// version of each record wins, and a delete wins over any edit made before it.
/// The result is the same whichever side is passed first.
pub fn merge_vaults(a: &VaultData, b: &VaultData) -> VaultData {
    let mut tombstones = a.tombstones.clone();
    for (key, &at) in &b.tombstones {
        let entry = tombstones.entry(key.clone()).or_insert(at);
        *entry = (*entry).max(at);
    }

    VaultData {
        schema: 1,
        hosts: merge_collection("hosts", &a.hosts, &b.hosts, &tombstones),
        groups: merge_collection("groups", &a.groups, &b.groups, &tombstones),
        keys: merge_collection("keys", &a.keys, &b.keys, &tombstones),
        forwards: merge_collection("forwards", &a.forwards, &b.forwards, &tombstones),
        snippets: merge_collection("snippets", &a.snippets, &b.snippets, &tombstones),
        known_hosts: merge_collection("knownHosts", &a.known_hosts, &b.known_hosts, &tombstones),
        tombstones,
    }
}

fn unreadable() -> AppError {
    AppError::new(
        "BAD_VAULT",
        "The vault decrypted but its contents are not readable.",
    )
}

fn collection<T: DeserializeOwned>(raw: &mut Map<String, Value>, name: &str) -> Result<Vec<T>> {
    match raw.remove(name) {
        Some(list @ Value::Array(_)) => serde_json::from_value(list).map_err(|_| unreadable()),
        _ => Ok(Vec::new()),
    }
}

/// Reads decrypted vault contents, filling in anything the file lacks.
pub fn decode(plaintext: &[u8]) -> Result<VaultData> {
    let Ok(Value::Object(mut raw)) = serde_json::from_slice(plaintext) else {
        return Err(unreadable());
    };
    Ok(VaultData {
        schema: 1,
        hosts: collection(&mut raw, "hosts")?,
        groups: collection(&mut raw, "groups")?,
        keys: collection(&mut raw, "keys")?,
        forwards: collection(&mut raw, "forwards")?,
        snippets: collection(&mut raw, "snippets")?,
        known_hosts: collection(&mut raw, "knownHosts")?,
        tombstones: match raw.remove("tombstones") {
            Some(map @ Value::Object(_)) => {
                serde_json::from_value(map).map_err(|_| unreadable())?
            }
            _ => IndexMap::new(),
        },
    })
}

pub fn encode(data: &VaultData) -> Vec<u8> {
    serde_json::to_vec(data).expect("a vault always serializes")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Host;

    fn host(id: &str, label: &str, updated_at: i64) -> Host {
        Host {
            id: id.into(),
            created_at: 1,
            updated_at,
            label: label.into(),
            address: "example.test".into(),
            port: 22,
            ..Host::default()
        }
    }

    fn vault(hosts: Vec<Host>, tombstones: &[(&str, i64)]) -> VaultData {
        VaultData {
            hosts,
            tombstones: tombstones
                .iter()
                .map(|(k, at)| (k.to_string(), *at))
                .collect(),
            ..empty_vault()
        }
    }

    #[test]
    fn takes_the_newer_edit_of_the_same_record() {
        let a = vault(vec![host("1", "old", 10)], &[]);
        let b = vault(vec![host("1", "new", 20)], &[]);
        assert_eq!(merge_vaults(&a, &b).hosts[0].label, "new");
        assert_eq!(merge_vaults(&b, &a).hosts[0].label, "new");
    }

    #[test]
    fn keeps_records_that_exist_on_one_side_only() {
        let a = vault(vec![host("1", "a", 10)], &[]);
        let b = vault(vec![host("2", "b", 10)], &[]);
        let mut ids: Vec<_> = merge_vaults(&a, &b)
            .hosts
            .into_iter()
            .map(|h| h.id)
            .collect();
        ids.sort();
        assert_eq!(ids, ["1", "2"]);
    }

    #[test]
    fn lets_a_delete_win_over_an_older_edit_but_not_over_a_newer_one() {
        let deleted = vault(vec![], &[("hosts:1", 50)]);
        assert!(
            merge_vaults(&deleted, &vault(vec![host("1", "stale", 40)], &[]))
                .hosts
                .is_empty()
        );
        assert_eq!(
            merge_vaults(&deleted, &vault(vec![host("1", "fresh", 60)], &[]))
                .hosts
                .len(),
            1
        );
    }

    #[test]
    fn gives_the_same_result_in_either_order() {
        let a = vault(
            vec![
                host("1", "a1", 10),
                host("2", "a2", 30),
                host("4", "same-time-a", 5),
            ],
            &[("hosts:3", 15)],
        );
        let b = vault(
            vec![
                host("1", "b1", 20),
                host("3", "b3", 12),
                host("4", "same-time-b", 5),
            ],
            &[("hosts:2", 25)],
        );
        assert_eq!(
            canonical(&merge_vaults(&a, &b)),
            canonical(&merge_vaults(&b, &a))
        );
    }

    #[test]
    fn keeps_fields_it_does_not_know() {
        let text = br#"{"schema":1,"hosts":[{"id":"1","createdAt":1,"updatedAt":2,"label":"x",
            "address":"a","port":22,"fromTheFuture":{"kept":true}}],"tombstones":{"hosts:9":3}}"#;
        let data = decode(text).unwrap();
        assert_eq!(data.hosts[0].port, 22);
        assert_eq!(data.tombstones["hosts:9"], 3);
        let again: Value = serde_json::from_slice(&encode(&data)).unwrap();
        assert_eq!(again["hosts"][0]["fromTheFuture"]["kept"], true);
        assert!(again["hosts"][0].get("password").is_none());
    }

    #[test]
    fn refuses_contents_that_are_not_a_vault() {
        assert_eq!(decode(b"[]").unwrap_err().code, "BAD_VAULT");
        assert_eq!(
            decode(br#"{"hosts":[{"port":"twenty-two"}]}"#)
                .unwrap_err()
                .code,
            "BAD_VAULT"
        );
        assert_eq!(decode(b"{}").unwrap(), empty_vault());
    }
}
