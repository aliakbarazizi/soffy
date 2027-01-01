//! Runs the real OpenSSH server as the current user on a random localhost
//! port, with its own host key, its own authorized_keys and HOME pointed at a
//! temp folder. Skipped where sshd is not installed.
#![cfg(unix)]

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use soffy_core::events::{Emit, Event};
use soffy_core::ssh::connect::{BoxFuture, connect};
use soffy_core::ssh::deploy::{authorized_keys_line, deploy_key};
use soffy_core::ssh::keys::parse_private_key;
use soffy_core::ssh::{ForwardManager, Prompter, SftpManager, TerminalManager};
use soffy_core::types::{
    ForwardInput, ForwardState, ForwardStatus, GenerateKeyInput, HostInput, HostKeyRequest,
    ImportKeyInput, InputRequest, KeyAlgorithm, RemoteRef, Transfer, TransferState,
};
use soffy_core::vault::VaultStore;
use soffy_core::vault::records::{add_key, generate_key, save_forward, save_host, trust_host_key};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const SSHD: &str = "/usr/sbin/sshd";
const GREETING: &str = "hello through the tunnel";

#[derive(Default)]
struct TestPrompter {
    decline_host_keys: AtomicBool,
    host_key_questions: Mutex<Vec<HostKeyRequest>>,
    input_questions: Mutex<Vec<InputRequest>>,
    /// What to type when asked; None cancels.
    answer: Mutex<Option<String>>,
}

impl Prompter for TestPrompter {
    fn input(&self, request: InputRequest) -> BoxFuture<'_, Option<Vec<String>>> {
        self.input_questions.lock().unwrap().push(request);
        let answer = self.answer.lock().unwrap().clone();
        Box::pin(async move { answer.map(|a| vec![a]) })
    }

    fn host_key(&self, request: HostKeyRequest) -> BoxFuture<'_, bool> {
        self.host_key_questions.lock().unwrap().push(request);
        let accept = !self.decline_host_keys.load(Ordering::Relaxed);
        Box::pin(async move { accept })
    }
}

struct Server {
    dir: tempfile::TempDir,
    home: PathBuf,
    port: u16,
    web_port: u16,
    sshd: Child,
    store: Arc<VaultStore>,
    host_id: String,
    key_id: String,
    prompter: Arc<TestPrompter>,
    events: Arc<Mutex<Vec<Event>>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.sshd.kill();
        let _ = self.sshd.wait();
    }
}

async fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn user() -> String {
    std::env::var("USER").expect("USER is set")
}

async fn wait_for<T>(mut probe: impl FnMut() -> Option<T>, what: &str) -> T {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(value) = probe() {
            return value;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn host_input(server_port: u16) -> HostInput {
    HostInput {
        label: "web".into(),
        address: "127.0.0.1".into(),
        port: server_port.into(),
        username: user(),
        keep_alive_seconds: 30.into(),
        connect_timeout_seconds: 10.into(),
        ..HostInput::default()
    }
}

impl Server {
    /// None where there is no sshd to test against.
    async fn start() -> Option<Self> {
        if !Path::new(SSHD).exists() {
            eprintln!("skipped: no {SSHD}");
            return None;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        let home = path("home");
        std::fs::create_dir(&home).unwrap();
        let keygen = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(path("hostkey"))
            .status()
            .unwrap();
        assert!(keygen.success());

        let store = Arc::new(VaultStore::new(path("vault")));
        store.create("correct horse", false).await.unwrap();
        let key = generate_key(
            &store,
            GenerateKeyInput {
                label: "test".into(),
                algorithm: KeyAlgorithm::Ed25519,
            },
        )
        .await
        .unwrap();
        std::fs::write(path("authorized_keys"), format!("{}\n", key.public_key)).unwrap();

        let port = free_port().await;
        let config = [
            format!("Port {port}"),
            "ListenAddress 127.0.0.1".into(),
            format!("HostKey {}", path("hostkey").display()),
            format!("PidFile {}", path("sshd.pid").display()),
            format!("AuthorizedKeysFile {}", path("authorized_keys").display()),
            "PasswordAuthentication no".into(),
            "KbdInteractiveAuthentication no".into(),
            "UsePAM no".into(),
            "StrictModes no".into(),
            "Subsystem sftp internal-sftp".into(),
            "AllowTcpForwarding yes".into(),
            format!("SetEnv HOME={}", home.display()),
            String::new(),
        ]
        .join("\n");
        std::fs::write(path("sshd_config"), config).unwrap();

        let mut sshd = Command::new(SSHD)
            .args(["-D", "-e", "-f"])
            .arg(path("sshd_config"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let log = Arc::new(Mutex::new(String::new()));
        let mut stderr = sshd.stderr.take().unwrap();
        let sink = log.clone();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 1024];
            while let Ok(read) = stderr.read(&mut chunk) {
                if read == 0 {
                    break;
                }
                sink.lock()
                    .unwrap()
                    .push_str(&String::from_utf8_lossy(&chunk[..read]));
            }
        });
        wait_for(
            || {
                log.lock()
                    .unwrap()
                    .contains("Server listening")
                    .then_some(())
            },
            "sshd to start",
        )
        .await;

        // A tiny web server that stands for "a service behind the tunnel".
        let web = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let web_port = web.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = web.accept().await {
                tokio::spawn(async move {
                    let mut request = [0u8; 1024];
                    let _ = socket.read(&mut request).await;
                    let reply = format!(
                        "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{GREETING}",
                        GREETING.len()
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });

        let host = save_host(
            &store,
            HostInput {
                label: "local sshd".into(),
                auth: "key".into(),
                key_id: Some(key.id.clone()),
                ..host_input(port)
            },
        )
        .await
        .unwrap();

        Some(Server {
            dir,
            home,
            port,
            web_port,
            sshd,
            store,
            host_id: host.host.id,
            key_id: key.id,
            prompter: Arc::new(TestPrompter::default()),
            events: Arc::default(),
        })
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn prompter(&self) -> Arc<dyn Prompter> {
        self.prompter.clone()
    }

    fn emit(&self) -> Emit {
        let events = self.events.clone();
        Arc::new(move |event| events.lock().unwrap().push(event))
    }

    /// A host that signs in with the authorized key, changed by `change`.
    async fn host(&self, change: impl FnOnce(&mut HostInput)) -> String {
        let mut input = HostInput {
            auth: "key".into(),
            key_id: Some(self.key_id.clone()),
            ..host_input(self.port)
        };
        change(&mut input);
        save_host(&self.store, input).await.unwrap().host.id
    }

    fn terminal_output(&self, session: &str) -> String {
        let events = self.events.lock().unwrap();
        let bytes: Vec<u8> = events
            .iter()
            .filter_map(|event| match event {
                Event::TermData { session_id, data } if session_id == session => Some(data.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn forward_status(&self, id: &str) -> Option<ForwardStatus> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find_map(|event| match event {
                Event::ForwardStatus(status) if status.id == id => Some(status.clone()),
                _ => None,
            })
    }

    /// The latest state of every transfer that has finished, either way.
    fn finished_transfers(&self) -> Vec<Transfer> {
        let mut latest: Vec<Transfer> = Vec::new();
        for event in self.events.lock().unwrap().iter() {
            if let Event::SftpTransfer(transfer) = event {
                match latest.iter_mut().find(|t| t.id == transfer.id) {
                    Some(seen) => *seen = transfer.clone(),
                    None => latest.push(transfer.clone()),
                }
            }
        }
        latest.retain(|t| matches!(t.state, TransferState::Done | TransferState::Error));
        latest
    }

    async fn forward(&self, kind: &str, listen: u16, dest_port: u16) -> String {
        let input = ForwardInput {
            host_id: self.host_id.clone(),
            kind: kind.into(),
            bind_address: "127.0.0.1".into(),
            bind_port: listen.into(),
            dest_address: if kind == "dynamic" {
                String::new()
            } else {
                "127.0.0.1".into()
            },
            dest_port: dest_port.into(),
            ..ForwardInput::default()
        };
        save_forward(&self.store, input).await.unwrap().id
    }
}

async fn fetch(port: u16) -> std::io::Result<String> {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await?;
    socket.write_all(b"GET / HTTP/1.0\r\n\r\n").await?;
    let mut reply = String::new();
    socket.read_to_string(&mut reply).await?;
    Ok(reply)
}

#[tokio::test]
async fn asks_about_an_unknown_host_key_once_then_remembers_it() {
    let Some(server) = Server::start().await else {
        return;
    };
    let questions = || server.prompter.host_key_questions.lock().unwrap().clone();

    let first = connect(&server.store, &server.host_id, &server.prompter(), None)
        .await
        .unwrap();
    first.end();
    assert_eq!(questions().len(), 1);
    assert_eq!(questions()[0].key_type, "ssh-ed25519");
    assert_eq!(questions()[0].previous_fingerprint, None);

    let expected = Command::new("ssh-keygen")
        .arg("-lf")
        .arg(server.path("hostkey.pub"))
        .output();
    let expected = String::from_utf8(expected.unwrap().stdout).unwrap();
    assert!(expected.contains(&questions()[0].fingerprint), "{expected}");
    assert_eq!(server.store.data().unwrap().known_hosts.len(), 1);

    let second = connect(&server.store, &server.host_id, &server.prompter(), None)
        .await
        .unwrap();
    assert_eq!(questions().len(), 1);
    let (output, status) = second.exec("echo soffy-$((6*7))", 1024).await.unwrap();
    assert_eq!((output.trim(), status), ("soffy-42", Some(0)));

    // Ending it is noticed, and nothing is reported as having gone wrong.
    let closed = second.closed();
    second.end();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), closed)
            .await
            .unwrap(),
        None
    );
    assert!(second.is_closed());
}

#[tokio::test]
async fn does_not_connect_when_the_host_key_is_declined_and_flags_a_changed_key() {
    let Some(server) = Server::start().await else {
        return;
    };
    let id = format!("127.0.0.1:{}", server.port);
    trust_host_key(&server.store, &id, "ssh-ed25519", "SHA256:somethingelse")
        .await
        .unwrap();
    server
        .prompter
        .decline_host_keys
        .store(true, Ordering::Relaxed);

    let refused = connect(&server.store, &server.host_id, &server.prompter(), None).await;
    assert_eq!(refused.err().unwrap().code, "HOST_KEY");
    let questions = server.prompter.host_key_questions.lock().unwrap().clone();
    assert_eq!(
        questions[0].previous_fingerprint.as_deref(),
        Some("SHA256:somethingelse")
    );
    assert_eq!(
        server.store.data().unwrap().known_hosts[0].fingerprint,
        "SHA256:somethingelse"
    );

    // Accepting the new key replaces the saved one.
    server
        .prompter
        .decline_host_keys
        .store(false, Ordering::Relaxed);
    connect(&server.store, &server.host_id, &server.prompter(), None)
        .await
        .unwrap();
    let saved = server.store.data().unwrap().known_hosts[0]
        .fingerprint
        .clone();
    assert_eq!(saved, questions[0].fingerprint);
}

#[tokio::test]
async fn reports_rejected_credentials_and_unreachable_hosts_clearly() {
    let Some(server) = Server::start().await else {
        return;
    };
    let stranger = generate_key(
        &server.store,
        GenerateKeyInput {
            label: "not authorized".into(),
            algorithm: KeyAlgorithm::Ed25519,
        },
    )
    .await
    .unwrap();
    let denied = server.host(|h| h.key_id = Some(stranger.id.clone())).await;
    let err = connect(&server.store, &denied, &server.prompter(), None)
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, "AUTH_FAILED");
    assert_eq!(
        err.message,
        format!("{}@127.0.0.1 refused these credentials.", user())
    );

    let closed_port = free_port().await;
    let closed = server.host(|h| h.port = closed_port.into()).await;
    let err = connect(&server.store, &closed, &server.prompter(), None)
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, "UNREACHABLE");
    assert_eq!(
        err.message,
        format!("127.0.0.1:{closed_port} refused the connection.")
    );

    let nowhere = server
        .host(|h| h.address = "no-such-host.invalid".into())
        .await;
    let err = connect(&server.store, &nowhere, &server.prompter(), None)
        .await
        .err()
        .unwrap();
    assert_eq!(err.message, "Cannot resolve no-such-host.invalid.");

    let keyless = server.host(|h| h.key_id = None).await;
    let err = connect(&server.store, &keyless, &server.prompter(), None)
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, "INVALID");

    let err = connect(&server.store, "no-such-host-id", &server.prompter(), None).await;
    assert_eq!(err.err().unwrap().code, "NOT_FOUND");
}

#[tokio::test]
async fn asks_for_what_it_was_not_given() {
    let Some(server) = Server::start().await else {
        return;
    };

    // No user name saved: asked, and cancelling stops the connection.
    let nameless = server.host(|h| h.username = String::new()).await;
    let err = connect(&server.store, &nameless, &server.prompter(), None)
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, "CANCELLED");
    *server.prompter.answer.lock().unwrap() = Some(user());
    connect(&server.store, &nameless, &server.prompter(), None)
        .await
        .unwrap();
    let asked = server.prompter.input_questions.lock().unwrap()[0].clone();
    assert_eq!(asked.message, "User name for 127.0.0.1");
    assert!(!asked.fields[0].secret);

    // A key with a passphrase that was not saved: asked for on connect.
    let file = server.path("protected");
    let keygen = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "open sesame", "-f"])
        .arg(&file)
        .status()
        .unwrap();
    assert!(keygen.success());
    let public = std::fs::read_to_string(file.with_extension("pub")).unwrap();
    let mut authorized = std::fs::OpenOptions::new()
        .append(true)
        .open(server.path("authorized_keys"))
        .unwrap();
    std::io::Write::write_all(&mut authorized, public.as_bytes()).unwrap();
    let private_key = std::fs::read_to_string(&file).unwrap();

    let needs = add_key(
        &server.store,
        ImportKeyInput {
            label: "p".into(),
            private_key: private_key.clone(),
            passphrase: None,
        },
    )
    .await;
    assert_eq!(needs.err().unwrap().code, "KEY_NEEDS_PASSPHRASE");
    let wrong = ImportKeyInput {
        label: "p".into(),
        private_key: private_key.clone(),
        passphrase: Some("nope".into()),
    };
    assert_eq!(
        add_key(&server.store, wrong).await.err().unwrap().code,
        "KEY_BAD_PASSPHRASE"
    );
    let right = ImportKeyInput {
        label: "protected".into(),
        private_key,
        passphrase: Some("open sesame".into()),
    };
    let key = add_key(&server.store, right).await.unwrap();
    assert!(key.has_passphrase);

    // Saved with its passphrase: connects without a question.
    let before = server.prompter.input_questions.lock().unwrap().len();
    let protected = server.host(|h| h.key_id = Some(key.id.clone())).await;
    connect(&server.store, &protected, &server.prompter(), None)
        .await
        .unwrap();
    assert_eq!(
        server.prompter.input_questions.lock().unwrap().len(),
        before
    );

    // Passphrase forgotten by the vault: asked, and a wrong one is reported as such.
    server
        .store
        .mutate(|data, _| {
            data.keys
                .iter_mut()
                .find(|k| k.id == key.id)
                .unwrap()
                .passphrase = None;
            Ok(())
        })
        .await
        .unwrap();
    *server.prompter.answer.lock().unwrap() = Some("not it".into());
    let err = connect(&server.store, &protected, &server.prompter(), None)
        .await
        .err()
        .unwrap();
    assert_eq!(err.code, "KEY_BAD_PASSPHRASE");
    *server.prompter.answer.lock().unwrap() = Some("open sesame".into());
    connect(&server.store, &protected, &server.prompter(), None)
        .await
        .unwrap();
    let asked = server
        .prompter
        .input_questions
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(asked.message, "Passphrase for key \"protected\"");
    assert!(asked.fields[0].secret);
}

#[tokio::test]
async fn runs_an_interactive_shell() {
    let Some(server) = Server::start().await else {
        return;
    };
    let terminals = TerminalManager::new(server.store.clone(), server.prompter(), server.emit());
    terminals
        .open("t1", &server.host_id, 100, 30)
        .await
        .unwrap();
    let err = terminals
        .open("t1", &server.host_id, 100, 30)
        .await
        .unwrap_err();
    assert_eq!(err.message, "This terminal is already open.");

    let phases: Vec<_> = server
        .events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            Event::TermPhase { stage, .. } => Some(serde_json::to_value(stage).unwrap()),
            _ => None,
        })
        .collect();
    assert_eq!(phases, ["reaching", "authenticating"]);

    terminals.write("t1", "echo soffy-$((6*7))\n");
    wait_for(
        || {
            server
                .terminal_output("t1")
                .contains("soffy-42")
                .then_some(())
        },
        "command output",
    )
    .await;

    terminals.resize("t1", 132, 43);
    terminals.write("t1", "stty size\n");
    wait_for(
        || {
            server
                .terminal_output("t1")
                .contains("43 132")
                .then_some(())
        },
        "resized terminal",
    )
    .await;

    // Once per host, it finds out what the server runs.
    wait_for(
        || {
            server
                .store
                .data()
                .unwrap()
                .hosts
                .iter()
                .find(|h| h.id == server.host_id)?
                .os
                .clone()
        },
        "the detected system",
    )
    .await;

    terminals.write("t1", "exit\n");
    let reason = wait_for(
        || {
            server.events.lock().unwrap().iter().find_map(|e| match e {
                Event::TermExit { session_id, reason } if session_id == "t1" => {
                    Some(reason.clone())
                }
                _ => None,
            })
        },
        "shell exit",
    )
    .await;
    assert_eq!(reason, None);
    // The tab is gone: it can be opened again under the same id.
    terminals.open("t1", &server.host_id, 80, 24).await.unwrap();
    terminals.close_all();
}

/// Typing must feel immediate: a letter sent to a shell on this machine comes
/// back at once, not after a wait in a buffer on the way.
#[tokio::test]
async fn echoes_a_typed_letter_without_a_wait() {
    let Some(server) = Server::start().await else {
        return;
    };
    let terminals = TerminalManager::new(server.store.clone(), server.prompter(), server.emit());
    terminals
        .open("t1", &server.host_id, 100, 30)
        .await
        .unwrap();
    terminals.write("t1", "echo ready-$((6*7))\n");
    wait_for(
        || {
            server
                .terminal_output("t1")
                .contains("ready-42")
                .then_some(())
        },
        "the prompt",
    )
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    let mut waits = Vec::new();
    for letter in ["a", "b", "c", "d", "e", "f", "g", "h", "i"] {
        let before = server.terminal_output("t1").len();
        let typed = std::time::Instant::now();
        terminals.write("t1", letter);
        while server.terminal_output("t1").len() == before {
            assert!(typed.elapsed() < Duration::from_secs(5), "no echo");
            tokio::time::sleep(Duration::from_micros(200)).await;
        }
        waits.push(typed.elapsed());
        // People type with pauses; each letter starts from a quiet line.
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    waits.sort();
    let median = waits[waits.len() / 2];
    println!("echo waits: {waits:?}");
    assert!(
        median < Duration::from_millis(30),
        "a typed letter took {median:?} to come back"
    );
    terminals.close_all();
}

#[tokio::test]
async fn runs_the_startup_command_and_passes_through_a_jump_host() {
    let Some(server) = Server::start().await else {
        return;
    };
    let jump = server.host_id.clone();
    let inner = server
        .host(|h| {
            h.label = "inner".into();
            h.jump_host_id = Some(jump);
            h.startup_command = "echo started-$((20+3))".into();
            h.env = vec![];
        })
        .await;
    let terminals = TerminalManager::new(server.store.clone(), server.prompter(), server.emit());
    terminals.open("t2", &inner, 80, 24).await.unwrap();
    wait_for(
        || {
            server
                .terminal_output("t2")
                .contains("started-23")
                .then_some(())
        },
        "startup command output",
    )
    .await;
    let first_phase = server.events.lock().unwrap().iter().find_map(|e| match e {
        Event::TermPhase { stage, .. } => Some(serde_json::to_value(stage).unwrap()),
        _ => None,
    });
    assert_eq!(first_phase.unwrap(), "jump");

    // Closing the tab says nothing: the person did it.
    terminals.close("t2");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let exits = server
        .events
        .lock()
        .unwrap()
        .iter()
        .filter(|e| matches!(e, Event::TermExit { .. }))
        .count();
    assert_eq!(exits, 0);
}

#[tokio::test]
async fn refuses_a_jump_host_loop() {
    let Some(server) = Server::start().await else {
        return;
    };
    let a = server.host(|h| h.label = "loop-a".into()).await;
    let b = server
        .host(|h| {
            h.label = "loop-b".into();
            h.jump_host_id = Some(a.clone());
        })
        .await;
    server
        .store
        .mutate(|data, _| {
            data.hosts
                .iter_mut()
                .find(|h| h.id == a)
                .unwrap()
                .jump_host_id = Some(b.clone());
            Ok(())
        })
        .await
        .unwrap();
    let err = connect(&server.store, &a, &server.prompter(), None)
        .await
        .err()
        .unwrap();
    assert_eq!(
        (err.code, err.message.as_str()),
        ("INVALID", "The jump hosts for this host form a loop.")
    );
}

#[tokio::test]
async fn browses_uploads_renames_downloads_and_deletes_over_sftp() {
    let Some(server) = Server::start().await else {
        return;
    };
    let sftp = SftpManager::new(server.store.clone(), server.prompter(), server.emit());
    let (remote, local, downloads) = (
        server.path("remote"),
        server.path("local"),
        server.path("downloads"),
    );
    let text = |path: &Path| path.to_string_lossy().into_owned();
    std::fs::create_dir(&remote).unwrap();
    std::fs::create_dir_all(local.join("folder/nested")).unwrap();
    std::fs::create_dir(&downloads).unwrap();
    std::fs::write(local.join("note.txt"), "first file").unwrap();
    std::fs::write(local.join("folder/a.bin"), vec![7u8; 300_000]).unwrap();
    std::fs::write(local.join("folder/nested/b.txt"), "deep").unwrap();

    let home = sftp.open("s1", &server.host_id).await.unwrap();
    assert!(home.starts_with('/'));
    assert_eq!(
        sftp.open("s1", &server.host_id).await.unwrap_err().code,
        "INVALID"
    );
    assert!(sftp.list("s1", &text(&remote)).await.unwrap().is_empty());
    let missing = sftp
        .list("s1", &text(&remote.join("nope")))
        .await
        .unwrap_err();
    assert!(
        missing.message.ends_with("nope: no such file."),
        "{missing}"
    );

    sftp.upload(
        "s1",
        &[text(&local.join("note.txt")), text(&local.join("folder"))],
        &text(&remote),
    )
    .await
    .unwrap();
    wait_for(
        || (server.finished_transfers().len() == 3).then_some(()),
        "uploads",
    )
    .await;
    let uploads = server.finished_transfers();
    assert!(
        uploads.iter().all(|t| t.state == TransferState::Done),
        "{uploads:?}"
    );
    assert!(uploads.iter().all(|t| t.transferred == t.size));
    assert_eq!(
        std::fs::read_to_string(remote.join("folder/nested/b.txt")).unwrap(),
        "deep"
    );
    assert_eq!(
        std::fs::read(remote.join("folder/a.bin")).unwrap(),
        vec![7u8; 300_000]
    );

    let listing = sftp.list("s1", &text(&remote)).await.unwrap();
    let names: Vec<_> = listing
        .iter()
        .map(|e| (e.name.as_str(), e.is_dir))
        .collect();
    assert_eq!(names, [("folder", true), ("note.txt", false)]);
    assert_eq!(listing[1].size, 10);
    assert_eq!(listing[1].path, text(&remote.join("note.txt")));
    assert!(listing[1].mtime > 1_600_000_000_000);

    // A link to a folder opens like one.
    std::os::unix::fs::symlink(remote.join("folder"), remote.join("shortcut")).unwrap();
    let listing = sftp.list("s1", &text(&remote)).await.unwrap();
    let shortcut = listing.iter().find(|e| e.name == "shortcut").unwrap();
    assert!(shortcut.is_link && shortcut.is_dir);
    std::fs::remove_file(remote.join("shortcut")).unwrap();

    sftp.mkdir("s1", &text(&remote.join("made"))).await.unwrap();
    sftp.rename(
        "s1",
        &text(&remote.join("note.txt")),
        &text(&remote.join("renamed.txt")),
    )
    .await
    .unwrap();
    let taken = sftp
        .rename(
            "s1",
            &text(&remote.join("renamed.txt")),
            &text(&remote.join("folder")),
        )
        .await
        .unwrap_err();
    assert_eq!(
        (taken.code, taken.message.as_str()),
        ("SFTP", "folder already exists.")
    );

    // A download never overwrites: a second copy gets a new name.
    std::fs::write(downloads.join("renamed.txt"), "already here").unwrap();
    let entry = |name: &str, is_dir: bool| RemoteRef {
        path: text(&remote.join(name)),
        name: name.into(),
        is_dir,
    };
    sftp.download(
        "s1",
        &[entry("renamed.txt", false), entry("folder", true)],
        &downloads,
    )
    .await
    .unwrap();
    wait_for(
        || (server.finished_transfers().len() == 6).then_some(()),
        "downloads",
    )
    .await;
    assert!(
        server
            .finished_transfers()
            .iter()
            .all(|t| t.state == TransferState::Done)
    );
    assert_eq!(
        std::fs::read_to_string(downloads.join("renamed.txt")).unwrap(),
        "already here"
    );
    assert_eq!(
        std::fs::read_to_string(downloads.join("renamed (1).txt")).unwrap(),
        "first file"
    );
    assert_eq!(
        std::fs::read(downloads.join("folder/a.bin")).unwrap().len(),
        300_000
    );
    assert_eq!(
        std::fs::read_to_string(downloads.join("folder/nested/b.txt")).unwrap(),
        "deep"
    );

    sftp.remove(
        "s1",
        &[
            entry("folder", true),
            entry("renamed.txt", false),
            entry("made", true),
        ],
    )
    .await
    .unwrap();
    assert!(sftp.list("s1", &text(&remote)).await.unwrap().is_empty());

    sftp.clear_finished();
    assert!(
        server
            .events
            .lock()
            .unwrap()
            .contains(&Event::SftpTransfersCleared)
    );
    sftp.close("s1");
    assert_eq!(
        sftp.list("s1", &text(&remote)).await.unwrap_err().code,
        "SFTP_CLOSED"
    );
}

#[tokio::test]
async fn local_forward_reaches_a_service_behind_the_server() {
    let Some(server) = Server::start().await else {
        return;
    };
    let forwards = ForwardManager::new(server.store.clone(), server.prompter(), server.emit());
    let listen = free_port().await;
    let id = server.forward("local", listen, server.web_port).await;

    forwards.start(&id).await.unwrap();
    assert_eq!(
        server.forward_status(&id).unwrap().state,
        ForwardState::Running
    );
    assert!(forwards.is_running(&id));
    assert_eq!(forwards.statuses().len(), 1);
    assert!(fetch(listen).await.unwrap().ends_with(GREETING));
    assert!(fetch(listen).await.unwrap().ends_with(GREETING));

    forwards.stop(&id);
    assert_eq!(
        server.forward_status(&id).unwrap().state,
        ForwardState::Stopped
    );
    assert!(!forwards.is_running(&id));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(fetch(listen).await.is_err());
}

#[tokio::test]
async fn local_forward_says_so_when_the_port_is_taken() {
    let Some(server) = Server::start().await else {
        return;
    };
    let forwards = ForwardManager::new(server.store.clone(), server.prompter(), server.emit());
    let id = server
        .forward("local", server.web_port, server.web_port)
        .await;
    let err = forwards.start(&id).await.unwrap_err();
    assert!(err.message.contains("already in use"), "{err}");
    let status = server.forward_status(&id).unwrap();
    assert_eq!(status.state, ForwardState::Error);
    assert!(status.error.unwrap().contains("already in use"));
    assert!(!forwards.is_running(&id));
}

#[tokio::test]
async fn remote_forward_reaches_a_service_on_this_device() {
    let Some(server) = Server::start().await else {
        return;
    };
    let forwards = ForwardManager::new(server.store.clone(), server.prompter(), server.emit());
    let listen = free_port().await;
    let id = server.forward("remote", listen, server.web_port).await;
    forwards.start(&id).await.unwrap();
    assert!(fetch(listen).await.unwrap().ends_with(GREETING));
    forwards.stop(&id);
}

#[tokio::test]
async fn dynamic_forward_works_as_a_socks5_proxy() {
    let Some(server) = Server::start().await else {
        return;
    };
    let forwards = ForwardManager::new(server.store.clone(), server.prompter(), server.emit());
    let listen = free_port().await;
    let id = server.forward("dynamic", listen, 0).await;
    forwards.start(&id).await.unwrap();

    async fn via_socks(proxy: u16, host: &str, port: u16) -> Result<String, String> {
        let mut socket = TcpStream::connect(("127.0.0.1", proxy)).await.unwrap();
        socket.write_all(&[5, 1, 0]).await.unwrap();
        let mut greeting = [0u8; 2];
        socket.read_exact(&mut greeting).await.unwrap();
        assert_eq!(greeting, [5, 0]);

        let mut request = vec![5, 1, 0, 3, host.len() as u8];
        request.extend_from_slice(host.as_bytes());
        request.extend_from_slice(&port.to_be_bytes());
        socket.write_all(&request).await.unwrap();
        let mut reply = [0u8; 10];
        socket.read_exact(&mut reply).await.unwrap();
        if reply[1] != 0 {
            return Err(format!("SOCKS reply {}", reply[1]));
        }
        socket
            .write_all(format!("GET / HTTP/1.0\r\nHost: {host}\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut body = String::new();
        socket.read_to_string(&mut body).await.unwrap();
        Ok(body)
    }

    assert!(
        via_socks(listen, "localhost", server.web_port)
            .await
            .unwrap()
            .contains(GREETING)
    );
    let closed = free_port().await;
    assert_eq!(
        via_socks(listen, "127.0.0.1", closed).await.unwrap_err(),
        "SOCKS reply 4"
    );
    forwards.stop_all();
    assert!(forwards.statuses().is_empty());
}

#[tokio::test]
async fn stops_a_running_tunnel_when_its_definition_is_edited_or_the_vault_is_locked() {
    let Some(server) = Server::start().await else {
        return;
    };
    let forwards = ForwardManager::new(server.store.clone(), server.prompter(), server.emit());
    let (first, second) = (free_port().await, free_port().await);
    let edited = server.forward("local", first, server.web_port).await;
    let kept = server.forward("local", second, server.web_port).await;
    forwards.start(&edited).await.unwrap();
    forwards.start(&kept).await.unwrap();

    let change = ForwardInput {
        id: Some(edited.clone()),
        host_id: server.host_id.clone(),
        kind: "local".into(),
        bind_port: first.into(),
        dest_address: "127.0.0.1".into(),
        dest_port: (server.web_port + 1).into(),
        ..ForwardInput::default()
    };
    // Timestamps are in milliseconds: make sure the edit gets a later one.
    tokio::time::sleep(Duration::from_millis(5)).await;
    save_forward(&server.store, change).await.unwrap();
    forwards.reconcile();
    assert!(!forwards.is_running(&edited));
    assert!(forwards.is_running(&kept));

    server.store.lock(true).await;
    forwards.reconcile();
    assert!(!forwards.is_running(&kept));
}

#[tokio::test]
async fn installs_a_public_key_on_the_server() {
    let Some(server) = Server::start().await else {
        return;
    };
    let connection = connect(&server.store, &server.host_id, &server.prompter(), None)
        .await
        .unwrap();
    let (remote_home, _) = connection.exec("echo $HOME", 4096).await.unwrap();
    drop(connection);
    // Only proceed if the server really uses the temp HOME, never the real one.
    assert_eq!(Path::new(remote_home.trim()), server.home);

    let extra = generate_key(
        &server.store,
        GenerateKeyInput {
            label: "second laptop".into(),
            algorithm: KeyAlgorithm::Ed25519,
        },
    )
    .await
    .unwrap();
    deploy_key(
        &server.store,
        &server.prompter(),
        &extra.id,
        &server.host_id,
    )
    .await
    .unwrap();
    deploy_key(
        &server.store,
        &server.prompter(),
        &extra.id,
        &server.host_id,
    )
    .await
    .unwrap();

    let file = std::fs::read_to_string(server.home.join(".ssh/authorized_keys")).unwrap();
    let lines: Vec<_> = file.trim().lines().collect();
    assert_eq!(lines, [authorized_keys_line(&extra.public_key).unwrap()]);
}

/// Every kind of key file people bring along, with and without a passphrase.
#[test]
fn reads_the_key_files_people_have() {
    let dir = tempfile::tempdir().unwrap();
    let make = |name: &str, args: &[&str], passphrase: &str| {
        let file = dir.path().join(name);
        let made = Command::new("ssh-keygen")
            .args(["-q", "-N", passphrase, "-f"])
            .arg(&file)
            .args(args)
            .status()
            .unwrap();
        assert!(made.success(), "ssh-keygen {name}");
        std::fs::read_to_string(file).unwrap()
    };

    for (name, args, kind) in [
        ("ed25519", vec!["-t", "ed25519"], "ssh-ed25519"),
        (
            "ecdsa",
            vec!["-t", "ecdsa", "-b", "256"],
            "ecdsa-sha2-nistp256",
        ),
        (
            "ecdsa384",
            vec!["-t", "ecdsa", "-b", "384"],
            "ecdsa-sha2-nistp384",
        ),
        ("rsa", vec!["-t", "rsa", "-b", "2048"], "ssh-rsa"),
        (
            "rsa-pem",
            vec!["-t", "rsa", "-b", "2048", "-m", "PEM"],
            "ssh-rsa",
        ),
        (
            "rsa-pkcs8",
            vec!["-t", "rsa", "-b", "2048", "-m", "PKCS8"],
            "ssh-rsa",
        ),
        (
            "ecdsa-pem",
            vec!["-t", "ecdsa", "-m", "PEM"],
            "ecdsa-sha2-nistp256",
        ),
    ] {
        let plain = make(name, &args, "");
        let key = parse_private_key(&plain, None).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(key.public_key().algorithm().as_str(), kind, "{name}");

        let locked = make(&format!("{name}-locked"), &args, "open sesame");
        let code = |passphrase| {
            parse_private_key(&locked, passphrase)
                .map(|_| ())
                .map_err(|e| e.code)
        };
        assert_eq!(code(None), Err("KEY_NEEDS_PASSPHRASE"), "{name}");
        assert_eq!(code(Some("wrong")), Err("KEY_BAD_PASSPHRASE"), "{name}");
        assert_eq!(code(Some("open sesame")), Ok(()), "{name}");
    }

    // What `openssl genrsa -aes256` and old tutorials leave behind.
    if Command::new("openssl").arg("version").output().is_ok() {
        let plain = dir.path().join("rsa-pem");
        for cipher in ["-aes256", "-des3"] {
            let out = dir.path().join(format!("openssl{cipher}"));
            let made = Command::new("openssl")
                .args([
                    "rsa",
                    "-traditional",
                    cipher,
                    "-passout",
                    "pass:open sesame",
                    "-in",
                ])
                .arg(&plain)
                .arg("-out")
                .arg(&out)
                .output()
                .unwrap();
            if !made.status.success() {
                continue; // this OpenSSL cannot write the old format
            }
            let locked = std::fs::read_to_string(out).unwrap();
            assert!(locked.contains("DEK-Info"), "{cipher}");
            assert!(
                parse_private_key(&locked, Some("open sesame")).is_ok(),
                "{cipher}"
            );
            assert_eq!(
                parse_private_key(&locked, Some("no")).unwrap_err().code,
                "KEY_BAD_PASSPHRASE"
            );
        }
    }

    assert_eq!(
        parse_private_key("not a key", None).unwrap_err().code,
        "INVALID"
    );
}
