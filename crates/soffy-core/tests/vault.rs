use std::path::Path;
use std::sync::{Arc, Mutex};

use soffy_core::types::{
    ForwardInput, GenerateKeyInput, HostInput, ImportKeyInput, KeyAlgorithm, Num,
};
use soffy_core::vault::crypto::{derive_key, open, parse_envelope};
use soffy_core::vault::records::{
    add_key, delete_host, delete_key, generate_key, save_forward, save_host, vault_view,
};
use soffy_core::vault::sshconfig::import_ssh_config;
use soffy_core::vault::{KeyCache, VaultEvent, VaultStore};

fn host_input() -> HostInput {
    HostInput {
        label: "web".into(),
        address: "example.test".into(),
        port: 22.into(),
        username: "root".into(),
        keep_alive_seconds: 30.into(),
        connect_timeout_seconds: 20.into(),
        ..HostInput::default()
    }
}

fn ed25519(label: &str) -> GenerateKeyInput {
    GenerateKeyInput {
        label: label.into(),
        algorithm: KeyAlgorithm::Ed25519,
    }
}

async fn new_store(dir: &Path) -> VaultStore {
    let store = VaultStore::new(dir);
    store.create("correct horse", false).await.unwrap();
    store
}

#[derive(Default)]
struct MemoryCache(Mutex<Option<String>>);

impl MemoryCache {
    fn value(&self) -> Option<String> {
        self.0.lock().unwrap().clone()
    }
}

impl KeyCache for MemoryCache {
    fn available(&self) -> bool {
        true
    }
    fn save(&self, payload: &str) -> Result<(), String> {
        *self.0.lock().unwrap() = Some(payload.to_owned());
        Ok(())
    }
    fn load(&self) -> Result<Option<String>, String> {
        Ok(self.value())
    }
    fn clear(&self) -> Result<(), String> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

#[tokio::test]
async fn keeps_nothing_readable_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let store = new_store(dir.path()).await;
    let input = HostInput {
        address: "db.internal.test".into(),
        password: Some(Some("hunter2-secret".into())),
        ..host_input()
    };
    save_host(&store, input).await.unwrap();

    let on_disk = std::fs::read_to_string(dir.path().join("vault.json")).unwrap();
    assert!(!on_disk.contains("db.internal.test"));
    assert!(!on_disk.contains("hunter2-secret"));
}

#[cfg(unix)]
#[tokio::test]
async fn keeps_the_file_private_to_the_account() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    new_store(dir.path()).await;
    let mode = std::fs::metadata(dir.path().join("vault.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[tokio::test]
async fn unlocks_with_the_right_passphrase_only() {
    let dir = tempfile::tempdir().unwrap();
    let first = new_store(dir.path()).await;
    save_host(&first, host_input()).await.unwrap();

    let second = VaultStore::new(dir.path());
    assert_eq!(
        second
            .unlock("nope nope nope", false)
            .await
            .unwrap_err()
            .code,
        "WRONG_PASSPHRASE"
    );
    assert!(!second.unlocked());
    assert_eq!(second.data().unwrap_err().code, "LOCKED");
    second.unlock("correct horse", false).await.unwrap();
    assert_eq!(second.data().unwrap().hosts.len(), 1);
}

#[tokio::test]
async fn rejects_short_passphrases_and_a_second_vault() {
    let dir = tempfile::tempdir().unwrap();
    let store = VaultStore::new(dir.path());
    assert_eq!(
        store.create("short", false).await.unwrap_err().code,
        "INVALID"
    );
    assert_eq!(
        store.unlock("correct horse", false).await.unwrap_err().code,
        "NO_VAULT"
    );
    store.create("correct horse", false).await.unwrap();
    assert_eq!(
        store.create("another one!", false).await.unwrap_err().code,
        "INVALID"
    );
}

#[tokio::test]
async fn never_hands_secrets_to_the_ui_view() {
    let dir = tempfile::tempdir().unwrap();
    let store = new_store(dir.path()).await;
    let input = HostInput {
        password: Some(Some("hunter2-secret".into())),
        ..host_input()
    };
    save_host(&store, input).await.unwrap();
    generate_key(&store, ed25519("laptop")).await.unwrap();

    let view = vault_view(&store.data().unwrap());
    let text = serde_json::to_string(&view).unwrap();
    assert!(!text.contains("hunter2-secret"));
    assert!(!text.contains("PRIVATE KEY"));
    assert!(view.hosts[0].has_password);
    assert!(text.contains("\"hasPassword\":true"));
    assert!(view.keys[0].public_key.starts_with("ssh-ed25519 "));
    assert!(view.keys[0].public_key.ends_with(" laptop"));
    assert!(view.keys[0].fingerprint.starts_with("SHA256:"));
    assert!(!format!("{:?}", store.data().unwrap()).contains("PRIVATE KEY"));
}

#[tokio::test]
async fn keeps_replaces_and_clears_a_stored_password_on_edit() {
    let dir = tempfile::tempdir().unwrap();
    let store = new_store(dir.path()).await;
    let stored = || store.data().unwrap().hosts[0].password.clone();
    let host = save_host(
        &store,
        HostInput {
            password: Some(Some("one".into())),
            ..host_input()
        },
    )
    .await
    .unwrap();
    let id = Some(host.host.id.clone());

    save_host(
        &store,
        HostInput {
            id: id.clone(),
            label: "renamed".into(),
            ..host_input()
        },
    )
    .await
    .unwrap();
    assert_eq!(stored().as_deref(), Some("one"));
    assert_eq!(store.data().unwrap().hosts[0].label, "renamed");

    let two = HostInput {
        id: id.clone(),
        password: Some(Some("two".into())),
        ..host_input()
    };
    save_host(&store, two).await.unwrap();
    assert_eq!(stored().as_deref(), Some("two"));

    save_host(
        &store,
        HostInput {
            id,
            password: Some(None),
            ..host_input()
        },
    )
    .await
    .unwrap();
    assert_eq!(stored(), None);
    assert_eq!(store.data().unwrap().hosts.len(), 1);
}

#[tokio::test]
async fn forgets_the_password_of_a_host_switched_to_a_key_or_the_agent() {
    let dir = tempfile::tempdir().unwrap();
    let store = new_store(dir.path()).await;
    let host = save_host(
        &store,
        HostInput {
            password: Some(Some("one".into())),
            ..host_input()
        },
    )
    .await
    .unwrap();
    let id = Some(host.host.id.clone());

    let switched = save_host(
        &store,
        HostInput {
            id: id.clone(),
            auth: "agent".into(),
            ..host_input()
        },
    )
    .await
    .unwrap();
    assert_eq!(store.data().unwrap().hosts[0].password, None);
    assert!(!switched.has_password);

    let typed_anyway = HostInput {
        id,
        auth: "key".into(),
        password: Some(Some("typed anyway".into())),
        ..host_input()
    };
    save_host(&store, typed_anyway).await.unwrap();
    assert_eq!(store.data().unwrap().hosts[0].password, None);
}

#[tokio::test]
async fn checks_what_the_form_sends() {
    let dir = tempfile::tempdir().unwrap();
    let store = new_store(dir.path()).await;

    // What the web view sends: loose JSON, numbers that may be missing.
    let from_ui = |json: serde_json::Value| serde_json::from_value::<HostInput>(json).unwrap();
    let bad_port = from_ui(serde_json::json!({ "address": "a.test", "port": null }));
    let err = save_host(&store, bad_port).await.unwrap_err();
    assert_eq!(
        (err.code, err.message.as_str()),
        ("INVALID", "Port must be between 1 and 65535.")
    );
    let no_address = from_ui(serde_json::json!({ "address": "  ", "port": 22 }));
    assert_eq!(
        save_host(&store, no_address).await.unwrap_err().message,
        "Address is required."
    );

    let saved = save_host(
        &store,
        from_ui(serde_json::json!({
            "label": "  ", "address": " a.test ", "port": "2222", "username": " me ",
            "auth": "nonsense", "keyId": "missing", "tags": ["x", " x ", "", "y"], "color": "",
            "keepAliveSeconds": 99999, "connectTimeoutSeconds": null, "terminalFontSize": 100,
            "env": [{ "name": " LANG ", "value": "C" }, { "name": "1BAD", "value": "x" }],
            "password": "pw", "agentForwarding": true
        })),
    )
    .await
    .unwrap()
    .host;
    assert_eq!(saved.label, "a.test");
    assert_eq!(saved.address, "a.test");
    assert_eq!(saved.port, 2222);
    assert_eq!(saved.username, "me");
    assert_eq!(saved.key_id, None);
    assert_eq!(saved.tags, ["x", "y"]);
    assert_eq!(saved.color, None);
    assert_eq!(saved.keep_alive_seconds, 3600);
    assert_eq!(saved.connect_timeout_seconds, 20);
    assert_eq!(saved.terminal_font_size, Some(32));
    assert_eq!(saved.env.len(), 1);
    assert_eq!(saved.env[0].name, "LANG");
    assert!(saved.agent_forwarding);

    let own_jump = HostInput {
        id: Some(saved.id.clone()),
        jump_host_id: Some(saved.id.clone()),
        ..host_input()
    };
    assert_eq!(
        save_host(&store, own_jump).await.unwrap_err().code,
        "INVALID"
    );
    let unknown = HostInput {
        id: Some("no-such-id".into()),
        ..host_input()
    };
    assert_eq!(
        save_host(&store, unknown).await.unwrap_err().code,
        "NOT_FOUND"
    );
    // A change that failed left nothing behind.
    assert_eq!(store.data().unwrap().hosts.len(), 1);
}

#[tokio::test]
async fn cleans_up_references_when_a_host_or_key_is_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let store = new_store(dir.path()).await;
    let key = generate_key(&store, ed25519("k")).await.unwrap();
    let bastion = save_host(
        &store,
        HostInput {
            label: "bastion".into(),
            ..host_input()
        },
    )
    .await
    .unwrap();
    let inner = save_host(
        &store,
        HostInput {
            label: "inner".into(),
            jump_host_id: Some(bastion.host.id.clone()),
            auth: "key".into(),
            key_id: Some(key.id.clone()),
            ..host_input()
        },
    )
    .await
    .unwrap();
    let forward = save_forward(
        &store,
        ForwardInput {
            host_id: bastion.host.id.clone(),
            kind: "local".into(),
            bind_address: "127.0.0.1".into(),
            bind_port: 8080.into(),
            dest_address: "localhost".into(),
            dest_port: 80.into(),
            ..ForwardInput::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(forward.label, "8080 \u{2192} localhost:80");

    delete_host(&store, &bastion.host.id).await.unwrap();
    delete_key(&store, &key.id).await.unwrap();

    let data = store.data().unwrap();
    let saved = data.hosts.iter().find(|h| h.id == inner.host.id).unwrap();
    assert_eq!(saved.jump_host_id, None);
    assert_eq!(saved.key_id, None);
    assert!(data.forwards.is_empty());
    assert_eq!(data.tombstones.len(), 3);
}

#[tokio::test]
async fn names_forwards_and_checks_their_ports() {
    let dir = tempfile::tempdir().unwrap();
    let store = new_store(dir.path()).await;
    let host = save_host(&store, host_input()).await.unwrap().host;
    let base = ForwardInput {
        host_id: host.id.clone(),
        bind_port: 1080.into(),
        ..ForwardInput::default()
    };

    let socks = save_forward(
        &store,
        ForwardInput {
            kind: "dynamic".into(),
            ..base.clone()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        (socks.label.as_str(), socks.bind_address.as_str()),
        ("SOCKS on 1080", "127.0.0.1")
    );
    assert_eq!((socks.dest_address.as_str(), socks.dest_port), ("", 0));

    let no_dest = save_forward(&store, base.clone()).await.unwrap_err();
    assert_eq!(no_dest.message, "Destination address is required.");
    let bad_port = ForwardInput {
        dest_address: "x".into(),
        dest_port: Num(Some(0.0)),
        ..base.clone()
    };
    assert!(
        save_forward(&store, bad_port)
            .await
            .unwrap_err()
            .message
            .contains("Destination port")
    );
    let no_host = ForwardInput {
        host_id: "gone".into(),
        ..base
    };
    assert_eq!(
        save_forward(&store, no_host).await.unwrap_err().message,
        "Pick a host for this forward."
    );
}

#[tokio::test]
async fn refuses_the_same_key_twice_and_a_public_key() {
    let dir = tempfile::tempdir().unwrap();
    let store = new_store(dir.path()).await;
    let key = generate_key(&store, ed25519("k")).await.unwrap();
    let private_key = store.data().unwrap().keys[0].private_key.clone();

    let again = ImportKeyInput {
        label: "again".into(),
        private_key,
        passphrase: None,
    };
    let err = add_key(&store, again).await.unwrap_err();
    assert_eq!(err.code, "INVALID");
    assert!(
        err.message.contains("already in the vault as \"k\""),
        "{err}"
    );

    let public = ImportKeyInput {
        label: "pub".into(),
        private_key: key.public_key,
        passphrase: None,
    };
    let err = add_key(&store, public).await.unwrap_err();
    assert_eq!(
        (err.code, err.message.as_str()),
        ("INVALID", "That is a public key. Paste the private key.")
    );
}

#[tokio::test]
async fn generates_every_kind_of_key() {
    let dir = tempfile::tempdir().unwrap();
    let store = new_store(dir.path()).await;
    let ecdsa = GenerateKeyInput {
        label: String::new(),
        algorithm: KeyAlgorithm::Ecdsa,
    };
    let key = generate_key(&store, ecdsa).await.unwrap();
    assert_eq!(
        (key.label.as_str(), key.key_type.as_str()),
        ("ecdsa key", "ecdsa-sha2-nistp256")
    );
    assert!(key.public_key.ends_with(" ecdsa-key"));
    assert!(
        store.data().unwrap().keys[0]
            .private_key
            .starts_with("-----BEGIN OPENSSH PRIVATE KEY-----")
    );
}

#[tokio::test]
async fn changes_the_passphrase() {
    let dir = tempfile::tempdir().unwrap();
    let store = new_store(dir.path()).await;
    save_host(&store, host_input()).await.unwrap();
    let err = store
        .change_passphrase("bad guess!", "battery staple")
        .await
        .unwrap_err();
    assert_eq!(err.code, "WRONG_PASSPHRASE");
    store
        .change_passphrase("correct horse", "battery staple")
        .await
        .unwrap();
    store.verify_passphrase("battery staple").await.unwrap();

    let reopened = VaultStore::new(dir.path());
    assert_eq!(
        reopened
            .unlock("correct horse", false)
            .await
            .unwrap_err()
            .code,
        "WRONG_PASSPHRASE"
    );
    reopened.unlock("battery staple", false).await.unwrap();
    assert_eq!(reopened.data().unwrap().hosts.len(), 1);
}

#[tokio::test]
async fn leaves_no_file_behind_that_the_old_passphrase_still_opens() {
    let dir = tempfile::tempdir().unwrap();
    let store = new_store(dir.path()).await;
    save_host(&store, host_input()).await.unwrap();
    save_host(
        &store,
        HostInput {
            label: "second".into(),
            ..host_input()
        },
    )
    .await
    .unwrap();
    // An ordinary save keeps the previous file as a safety copy.
    assert!(dir.path().join("vault.json.bak").exists());

    store
        .change_passphrase("correct horse", "battery staple")
        .await
        .unwrap();
    let files: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|f| f.unwrap().file_name())
        .collect();
    assert_eq!(files, ["vault.json"]);
    let text = std::fs::read_to_string(dir.path().join("vault.json")).unwrap();
    let header = parse_envelope(&text).unwrap();
    let old_key = derive_key("correct horse", &header.kdf).unwrap();
    assert!(open(&old_key, &header).is_err());

    // The safety copy is back with the next ordinary save, under the new key.
    save_host(
        &store,
        HostInput {
            label: "third".into(),
            ..host_input()
        },
    )
    .await
    .unwrap();
    let backup = std::fs::read_to_string(dir.path().join("vault.json.bak")).unwrap();
    assert_eq!(parse_envelope(&backup).unwrap().kdf.salt, header.kdf.salt);
}

#[tokio::test]
async fn stays_unlocked_through_the_key_cache_until_locked() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Arc::new(MemoryCache::default());
    let store = VaultStore::with_key_cache(dir.path(), cache.clone());
    store.create("correct horse", true).await.unwrap();
    assert!(cache.value().is_some());
    assert!(!cache.value().unwrap().contains("correct horse"));

    let restarted = VaultStore::with_key_cache(dir.path(), cache.clone());
    assert!(restarted.try_auto_unlock().await);
    assert!(restarted.unlocked());

    restarted.lock(true).await;
    assert!(!restarted.unlocked());
    assert!(cache.value().is_none());
    assert!(
        !VaultStore::with_key_cache(dir.path(), cache)
            .try_auto_unlock()
            .await
    );
}

#[tokio::test]
async fn does_not_auto_unlock_a_damaged_file() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Arc::new(MemoryCache::default());
    let store = VaultStore::with_key_cache(dir.path(), cache.clone());
    store.create("correct horse", true).await.unwrap();
    std::fs::write(dir.path().join("vault.json"), "not json").unwrap();
    assert!(
        !VaultStore::with_key_cache(dir.path(), cache.clone())
            .try_auto_unlock()
            .await
    );
    assert!(cache.value().is_none());
}

#[tokio::test]
async fn announces_what_happened() {
    let dir = tempfile::tempdir().unwrap();
    let store = VaultStore::new(dir.path());
    let mut events = store.subscribe();
    store.create("correct horse", false).await.unwrap();
    save_host(&store, host_input()).await.unwrap();
    store.lock(true).await;

    use soffy_core::vault::ChangeOrigin::Local;
    let mut seen = Vec::new();
    while let Ok(event) = events.try_recv() {
        seen.push(event);
    }
    assert_eq!(
        seen,
        [
            VaultEvent::Unlocked,
            VaultEvent::Changed(Local),
            VaultEvent::Locked
        ]
    );
}

#[tokio::test]
async fn opens_a_vault_written_by_the_first_release() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(
        "tests/fixtures/vault-v1.json",
        dir.path().join("vault.json"),
    )
    .unwrap();
    let store = VaultStore::new(dir.path());
    store.unlock("correct horse", false).await.unwrap();

    let data = store.data().unwrap();
    assert_eq!(data.hosts.len(), 1);
    let host = &data.hosts[0];
    assert_eq!(host.label, "fixture host");
    assert_eq!(host.password.as_deref(), Some("fixture-password"));
    assert_eq!(host.os.as_deref(), Some("ubuntu"));
    assert_eq!(host.group_id.as_deref(), Some(data.groups[0].id.as_str()));
    assert_eq!(host.env[0].name, "LANG");
    assert_eq!(data.keys[0].key_type, "ssh-ed25519");
    assert!(data.forwards[0].auto_start);
    assert_eq!(data.snippets[0].label, "uptime");
    assert_eq!(data.known_hosts[0].id, "example.test:22");
    assert_eq!(data.tombstones.len(), 1);

    // It still reads its own key, and keeps working after a save.
    let key = &data.keys[0];
    let again = ImportKeyInput {
        label: "again".into(),
        private_key: key.private_key.clone(),
        passphrase: None,
    };
    assert!(
        add_key(&store, again)
            .await
            .unwrap_err()
            .message
            .contains("already in the vault")
    );
    save_host(&store, host_input()).await.unwrap();
    let reopened = VaultStore::new(dir.path());
    reopened.unlock("correct horse", false).await.unwrap();
    assert_eq!(reopened.data().unwrap().hosts.len(), 2);
}

#[tokio::test]
async fn imports_the_ssh_config() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    let store = new_store(&dir.path().join("vault")).await;
    assert_eq!(
        import_ssh_config(&store, &home).await.unwrap_err().code,
        "NOT_FOUND"
    );

    let key = generate_key(&store, ed25519("temp")).await.unwrap();
    let private_key = store.data().unwrap().keys[0].private_key.clone();
    delete_key(&store, &key.id).await.unwrap();
    std::fs::write(home.join(".ssh/id_test"), private_key).unwrap();
    std::fs::write(
        home.join(".ssh/config"),
        "Host bastion\n  HostName bastion.example.test\n  User jump\n  IdentityFile ~/.ssh/id_test\n\
         Host inner\n  HostName 10.0.0.9\n  Port 2200\n  ProxyJump bastion\n\
         Host *\n  User someone\n",
    )
    .unwrap();

    let imported = import_ssh_config(&store, &home).await.unwrap();
    assert_eq!((imported.hosts, imported.keys), (2, 1));
    let data = store.data().unwrap();
    let bastion = data.hosts.iter().find(|h| h.label == "bastion").unwrap();
    let inner = data.hosts.iter().find(|h| h.label == "inner").unwrap();
    assert_eq!(bastion.address, "bastion.example.test");
    assert_eq!(bastion.username, "jump");
    assert_eq!(bastion.key_id.as_deref(), Some(data.keys[0].id.as_str()));
    assert_eq!(data.keys[0].label, "id_test");
    assert_eq!((inner.port, inner.username.as_str()), (2200, "someone"));
    assert_eq!(inner.jump_host_id.as_deref(), Some(bastion.id.as_str()));

    // A second import adds nothing.
    let again = import_ssh_config(&store, &home).await.unwrap();
    assert_eq!((again.hosts, again.keys), (0, 0));
}
