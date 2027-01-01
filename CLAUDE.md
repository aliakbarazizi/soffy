# Soffy

A cross-platform SSH client — terminal, SFTP, port forwarding — whose hosts,
keys and snippets live in one passphrase-encrypted vault that syncs between
devices through a hidden Google Drive folder (`appDataFolder`).
One codebase on Tauri 2: a Rust core and a React UI, for macOS, Windows, Linux
and Android. The repo is **public**.

## Commands

pnpm 10.24 (see `packageManager`), Node 24+, stable Rust (rustup).

- `pnpm dev` — run the app in development (`tauri dev`: Vite plus the Rust shell).
- `pnpm build` — `tauri build`: typecheck, bundle the UI, compile, and write the
  installers to `target/release/bundle/`.
- `pnpm typecheck` — `tsc` for the UI.
- `pnpm test` — unit tests of the UI's own logic (vitest).
- `pnpm test:core` — `cargo test --workspace`: vault, SSH against a real `sshd`,
  sync and updater against stand-ins, and the contract with the UI.
- `pnpm test:app` — end-to-end: the real UI in a headless browser against the
  real Rust services (`e2e/run.mjs`).
- `pnpm android:dev` / `pnpm android:build` — the Android app (needs `ANDROID_HOME`,
  `NDK_HOME`, `JAVA_HOME`; see the README). `src-tauri/gen/android` is generated
  once and then edited by hand: never run `tauri android init` again.
- `cargo fmt --all` and `cargo clippy --workspace --all-targets` — keep both clean.

Run `pnpm typecheck && pnpm test && cargo test --workspace` before proposing any commit.

## Architecture

- **crates/soffy-core** — the app without a window or the internet.
  - `vault/` — the encrypted store: `crypto.rs` (scrypt → AES-256-GCM),
    `store.rs` (`VaultStore`: lock/unlock/mutate/persist), `merge.rs`
    (record-level last-writer-wins with tombstones), `records.rs` (host/key/
    snippet/forward edits), `sshconfig.rs` (import `~/.ssh/config`).
  - `ssh/` — `connect.rs`, `terminal.rs`, `sftp.rs`, `forward.rs`, `deploy.rs`,
    `os.rs`, `keys.rs`, built on `russh`.
  - `local.rs` — lists folders of this device for the file manager's second pane.
  - `types.rs` (domain types, mirrored by `src/shared/types.ts`), `events.rs`
    (what sessions announce), `error.rs` (`AppError { code, message }`).
- **crates/soffy-net** — everything that talks to the internet.
  - `sync/` — Google Drive sync: `backend.rs` (`SyncBackend`; `FolderBackend`
    for tests), `google.rs` (`DriveBackend`, which takes its tokens from an
    `AccessTokens`, + OAuth loopback/PKCE), `system.rs` (`SystemSignIn`: a
    sign-in the system does itself, as on Android; `SystemAuth` stores no
    token, only a marker that this device is signed in), `service.rs`
    (`sync_once` + scheduling), `client.rs` (`ClientSettings`: the Google
    client a build carries and the one a person enters, which takes its place).
  - `update.rs` — checks GitHub for a newer release and downloads the matching
    installer for the person to open. **No silent auto-update.**
- **src-tauri** — the shell.
  - `ipc.rs` — `Services`: builds everything, relays events, and answers every
    request of the page in `handle` (one `match` arm per channel). Its
    `GoogleSignIn` says how this device signs in: `Browser` (desktop, with the
    client built in or the one the person entered) or `System` (Android).
  - `platform.rs` — `Platform`: what the app needs from the system (window,
    dialogs, clipboard, browser, and what the page's own minimize, maximize
    and close buttons do on Windows, where the tab bar is the title bar).
    `shell.rs` is the Tauri one; tests and the end-to-end bridge put a
    stand-in there.
  - `prompts.rs` (questions raised while connecting), `keychain.rs` (OS
    keychain), `menu.rs` (the menu of macOS; Windows and Linux have none),
    `lib.rs` (the window and the two Tauri commands).
  - `build.rs` — gives the compiler the Google client a build carries:
    `SOFFY_GOOGLE_CLIENT_ID` and `SOFFY_GOOGLE_CLIENT_SECRET`, from the
    environment or the git-ignored `.env` (the environment wins). `lib.rs`
    reads them with `option_env!`; with neither, the build carries no client.
  - `gen/android/app/src/main/java/app/soffy/` — the Android side, by hand:
    `MainActivity.kt` (system bars, Back, permissions, and `soffyShell`: what
    the page tells the shell), `KeepAlive.kt` (the foreground service that
    keeps open sessions and tunnels connected while the app is in the
    background; Android cuts the network of an app that is not in front),
    `KeystorePlugin.kt` with `keystore.rs` ("stay unlocked" on a phone: the
    vault key sealed by the Android Keystore), `GoogleSignInPlugin.kt`
    with `google.rs` (Google sign-in on the system's account sheet: Play
    services hand out the access tokens for Drive, so there is no browser,
    no client ID and no stored token) and `InstallerPlugin.kt` with
    `installer.rs` ("Download & install" on a phone: the downloaded APK goes
    to Android's installer, which asks the person).
- **src** — the React UI. `api.ts` is the only seam to the core: typed
  `call()` / `on()`. `store.ts` (zustand) is the single place that subscribes to
  events. `pages/`, `sessions/`, `screens/Gate.tsx` (lock / create / restore),
  `components/`, `ui.tsx`, `styles.css`.
  - `shared/ipc.ts` (`InvokeMap`, `EventMap`) and `shared/types.ts` are the
    contract with the Rust side; `shared/shortcuts.ts` the terminal shortcuts.
  - `phone.ts` — `usePhone()` (a screen too narrow for the desktop layout) and
    `useBack()` (what Android's Back closes). On a phone the app is a phone
    app, not the desktop squeezed: a bottom dock instead of the sidebar and
    tab bar, rows with a "⋮" that opens a bottom sheet, dialogs as sheets,
    editors full-screen. Its styles are the last section of `styles.css`.

The page reaches the core through exactly two Tauri commands: `call(channel,
args)`, answered as `IpcResult`, and `listen(stream)`, one channel that carries
every event in order (JSON, and terminal output as raw bytes). The page is
granted no other Tauri API except dragging the window.

### Adding an IPC channel

1. Add the signature to `InvokeMap` (request/response) or `EventMap` in
   `src/shared/ipc.ts`.
2. Handle it in `Services::handle` (`src-tauri/src/ipc.rs`); announce events
   with `self.event(…)`, or through `soffy_core::events::Event` from a session.
3. Consume it in the UI: `call('…')`, and for events subscribe in `store.ts`
   with `on('…')`.
4. Pin its JSON in `src-tauri/tests/ipc.rs`.

## Conventions

- Rust: `cargo fmt`, clippy clean, errors are `AppError` with a code; the UI
  reacts to the codes `CANCELLED`, `WRONG_PASSPHRASE` and `SFTP_CLOSED`.
  Errors reach the page as data (`IpcResult`), never as a rejected command.
- TypeScript: strict; Prettier style (no semicolons, single quotes, 2-space indent).
- Comments explain *why*, briefly — match the terse, reasoned house style.
- The vault file format (`soffy-vault` v1) and the JSON of its records are
  fixed: `crates/soffy-core/tests/fixtures/vault-v1.json` must keep opening.
- **Secrets stay local.** Never log or print passphrases, passwords, private
  keys, or the Google client secret.
- The released desktop installers carry the maintainer's Google client (ID and
  secret), so people sign in without a Cloud project of their own. It is given
  at build time only (`.env`, the environment, or the repository secrets
  `GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET` in `release.yml`): never
  commit it, and never log or print it. A build without it must keep working
  with a client the person enters, which also takes the place of a built-in
  one. Android has neither client ID nor secret: Google knows a build by its
  package name and signing certificate, registered as an OAuth client of type
  Android in the same Cloud project as the desktop client (the hidden Drive
  folder belongs to the project).
- The repo is public: keep personal data and real host data out of code, tests,
  fixtures and screenshots.
- `SOFFY_DATA_DIR=<folder>` keeps a trial run away from the real vault.

## Releasing (semantic versioning)

The version lives in the root `Cargo.toml` (`[workspace.package] version`). A
release is cut by pushing a git tag `vX.Y.Z`; `.github/workflows/release.yml`
then builds the installers and attaches them to a **draft** GitHub release for
a human to publish. The tag must equal that version.

Choose the bump from what changed since the last release:

- **patch** (`0.1.0` → `0.1.1`) — bug fixes only; no new features, no breaking changes.
- **minor** (`0.1.0` → `0.2.0`) — new, backward-compatible features.
- **major** (`0.1.0` → `1.0.0`) — breaking changes to the vault format, the sync
  protocol, or other cross-version compatibility.

Steps (only after the owner confirms — see below):

1. Bump `version` in the root `Cargo.toml` (and let `cargo` update `Cargo.lock`).
2. Commit: `chore(release): vX.Y.Z`.
3. Tag: `git tag vX.Y.Z`.
4. Push: `git push && git push origin vX.Y.Z`.
5. CI drafts the release; try an installer, then publish the draft.

The in-app "Download & install" only appears once the latest **published**
release is a higher version than the running one.

## Do not

- **Commit, push, tag or release without the owner's explicit "confirm."** Ask
  first, every time.
- Re-propose decisions already made against: a CLI instead of the GUI,
  per-device keys, git-based sync, a visible Drive folder, or a second
  codebase per platform.
