<div align="center">
  <img src="build/icon.png" width="120" alt="Soffy">
</div>

# Soffy

An SSH client whose hosts, keys and tunnels follow you from one device to the next.

Everything you save goes into a single encrypted vault. The vault is encrypted on your computer with a master passphrase and synced through a hidden folder in your own Google Drive, so setting up a second device means signing in and typing one passphrase.

![The host list with a host open for editing](docs/host-editor.png)

## What it does

- **Terminal.** One tab per session, with copy and paste shortcuts that match each operating system, clickable links, saved commands (snippets) and a per-host font size.
- **Files over SFTP.** Browse, upload and download files and whole folders, drag files in from the desktop, rename, delete, and watch a transfer queue with progress.
- **Port forwarding.** Local (`-L`), remote (`-R`) and dynamic SOCKS5 (`-D`) tunnels that you start and stop from a list, or have started automatically when the vault is unlocked.
- **Hosts with the options you would put in `~/.ssh/config`.** Groups, tags and colours, password, key or SSH-agent sign-in, jump hosts, a startup command, environment variables, keep-alive, connect timeout and agent forwarding. Existing entries can be imported from `~/.ssh/config`.
- **Each server's logo.** The first time you open a terminal on a host, Soffy asks it what it runs (one read-only command: `cat /etc/os-release; uname -s`) and shows the logo of that system on the host and its tab. It asks once per host and remembers the answer in the vault.
- **Keys.** Generate Ed25519, RSA or ECDSA keys, import the ones you already use, and install a public key on a server in one step (what `ssh-copy-id` does).
- **Server identity checks.** The first connection shows the server's key fingerprint for you to accept. If that key later changes, Soffy warns before it connects. Accepted keys sync with the rest of the vault.
- **Sync between devices.** Changes merge record by record, so editing different hosts on two devices loses nothing, and a delete on one is carried to the others.

![Port forwarding](docs/port-forwarding.png)

## How your data is protected

- The vault is encrypted before it leaves your computer. The key is derived from your master passphrase with scrypt (N = 2^17, r = 8, p = 1) and the data is sealed with AES-256-GCM, using a fresh nonce for every save.
- Google stores only that encrypted file. Soffy asks for a single permission, `drive.appdata`, which gives it a private app folder and no access to any of your other Drive files. The folder does not appear in the Drive file list.
- The copy on your disk, in the app's data folder, is encrypted the same way.
- The interface runs in the system's web view with no access of its own to files, the network or the keychain. It can only ask the core, through one narrow door. For the file manager the core lists the folders of this device and moves files between them and a server; it writes only into a folder that is open there. The host list it is given carries no passwords or private keys; those stay in the core, and the interface fetches one only when you press reveal or copy.
- "Stay unlocked on this device" is off unless you tick it. It keeps the vault key on that device, protected by the operating system's keychain, until you choose Lock. On Android it is sealed by the phone's key store and opens only while the phone is unlocked.
- Changing the master passphrase encrypts the vault under a new key, removes the safety copy on disk that the old passphrase could open, and replaces the file in Google Drive with a new one, so Drive keeps no earlier version either.
- Soffy connects to your servers, to Google if you turn sync on, and to GitHub to see whether a newer version exists. Nothing else, and nothing goes to the people who make Soffy. Details are in the [privacy policy](PRIVACY.md).

What this means in practice:

- **There is no passphrase recovery.** If you forget the master passphrase, the vault cannot be opened by anyone.
- **The passphrase is the whole defence** for a copy of the vault file, for example if your Google account is taken over. Use a long one. The minimum is 8 characters; several random words are much better. Changing it later does not help against a copy someone already took.
- With "Stay unlocked" on, whoever can use your account on that device can open Soffy.
- Soffy does not protect against malicious software running under your account while the vault is unlocked.
- The code has not had an independent security review.

## Install

### With one command

macOS and Linux, in a terminal:

```bash
curl -fsSL https://raw.githubusercontent.com/aliakbarazizi/soffy/main/install.sh | sh
```

Windows, in PowerShell:

```powershell
irm https://raw.githubusercontent.com/aliakbarazizi/soffy/main/install.ps1 | iex
```

Each downloads the newest release and installs it: into Applications on macOS, for your user account on Windows, and as `~/.local/bin/soffy` with a menu entry on Linux. Run it again to update. The scripts are [install.sh](install.sh) and [install.ps1](install.ps1) if you want to read them first.

Installed this way, macOS does not show the warning described below, because the download did not come through a browser.

### By hand

Download the installer for your system from the [Releases page](https://github.com/aliakbarazizi/soffy/releases). If there is no release yet, [build from source](#build-from-source).

Soffy is not signed with a paid developer certificate, so macOS and Windows show a warning the first time. The steps below include how to get past it.

#### macOS

1. Download `Soffy-mac-arm64.dmg` for an Apple Silicon Mac, or `Soffy-mac-x64.dmg` for an Intel Mac.
2. Open the file and drag Soffy into Applications.
3. Open Soffy. macOS says it could not verify the app: choose **Done**.
4. Open **System Settings > Privacy & Security**, scroll down to the message about Soffy and choose **Open Anyway**.

macOS asks only once. Instead of steps 3 and 4 you can run this in Terminal:

```bash
xattr -dr com.apple.quarantine /Applications/Soffy.app
```

#### Windows

1. Download `Soffy-win-x64.exe` and run it.
2. Windows shows "Windows protected your PC". Choose **More info**, then **Run anyway**.

#### Linux

1. Download `Soffy-linux-x86_64.AppImage`.
2. Make it executable and run it:

   ```bash
   chmod +x Soffy-linux-x86_64.AppImage
   ./Soffy-linux-x86_64.AppImage
   ```

If it does not start: AppImages need FUSE 2. On Debian and Ubuntu that is the package `libfuse2` (`libfuse2t64` from Ubuntu 24.04).

### New versions

Soffy looks for a newer release when it starts and about twice a day, and shows "Version … is out" in the sidebar when there is one (on a phone: in Settings). Choose it, and Soffy says what will happen, downloads the installer for this device and opens it:

- **macOS**: the disk image opens and Soffy quits. Drag Soffy onto Applications and choose Replace.
- **Windows**: the installer starts and Soffy quits. It puts the new version in place of the old one.
- **Android**: Android asks before it installs. The first time it also asks whether Soffy may install apps.
- **Linux**: the new AppImage lands in your Downloads folder. Put it in place of the old one, or run the one-line install again.

Nothing is installed behind your back, and the vault is not touched.

Google Drive sync works in a released installer as it comes: sign in with Google in Settings. What that sign-in goes through, and how to use a Google Cloud project of your own instead, is under [Turning on Google Drive sync](#turning-on-google-drive-sync).

## Build from source

You need [Node.js](https://nodejs.org) 24, [pnpm](https://pnpm.io) 10, [Rust](https://rustup.rs) (stable) and the system packages Tauri lists under [prerequisites](https://tauri.app/start/prerequisites/) for your system.

```bash
git clone https://github.com/aliakbarazizi/soffy.git
cd soffy
pnpm install
pnpm dev
```

| Command | What it does |
| --- | --- |
| `pnpm dev` | Runs the app with live reload. |
| `pnpm build` | Builds the app and an installer for the system you are on, into `target/release/bundle/`. |
| `pnpm typecheck` | Type-checks the interface. |
| `pnpm test` | Runs the tests of the interface's own logic. |
| `pnpm test:core` | Runs the tests of the core (`cargo test --workspace`). |
| `pnpm test:app` | Runs the interface against the core, end to end. |

Without further setup the app works as a local SSH client with an encrypted vault. A build of your own carries no Google client, so sync is off until you enter one in Settings or build one in: set `SOFFY_GOOGLE_CLIENT_ID` and `SOFFY_GOOGLE_CLIENT_SECRET` in the environment of the build, or in a `.env` file in the repository's root, which git ignores ([.env.example](.env.example) is the template; the environment wins). Where the two values come from is under [Turning on Google Drive sync](#turning-on-google-drive-sync). To try a build without touching your real vault, start it with `SOFFY_DATA_DIR` set to an empty folder; what such a run keeps in the system keychain goes under a name of its own ("Soffy trial run").

### Android

The same code builds an Android app. Besides the above it needs a JDK 17, the Android SDK with its NDK, and the Rust targets for Android:

```bash
export ANDROID_HOME=/path/to/android-sdk
export NDK_HOME=$ANDROID_HOME/ndk/<version>
export JAVA_HOME=/path/to/jdk-17
rustup target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
pnpm android:dev     # on a connected phone or an emulator, with live reload
pnpm android:build   # an APK, under src-tauri/gen/android/app/build/outputs/apk/
```

On a phone Soffy manages hosts, keys, snippets and tunnels, opens terminals with a row of extra keys above the keyboard (Esc, Tab, Ctrl, Alt, arrows), and browses a server's files. Not there yet: uploads and downloads, and importing a key file or `~/.ssh/config`. Android cuts the network of an app that is not in front, so while a session or a tunnel is open Soffy runs a foreground service that keeps it connected, with a notification that says so; Android asks once for permission to show it. Sync signs in on Google's own account sheet, through Google Play services, and needs an OAuth client for the build you install: see [Android](#3-android) under sync. Soffy keeps no Google token on a phone, and the app opts out of Android's backups. Android 17 asks once for permission to reach devices on the local network. A release carries `Soffy-android.apk` when it was built with a signing key (see [Making a release](#making-a-release)).

## Turning on Google Drive sync

A released installer needs no setup: open **Settings** and choose **Sign in with Google** under **Sync between devices**. It was built with a Google OAuth client of its maintainer's Google Cloud project, and the APK of the same release is signed with a key that project knows. What that means:

- You sign in through that project. The vault still goes to your own Google Drive, encrypted. The project's owner sees usage figures from Google, such as the number of requests, and nothing of your vault.
- The client's secret can be read out of an installer. Google does not treat the secret of a desktop client as confidential: sign-in is protected with PKCE, and nobody reaches an account whose owner did not sign in and agree.
- Computers and phones sync only within one Cloud project, because the hidden Drive folder belongs to the project. The installers and the APK of a release share one.
- You can use a project of your own instead. On a computer, enter its client in Settings, where it takes the place of the built-in one. On Android that takes an APK signed with your own key (see [Android](#3-android)).

### A Google Cloud project of your own

The rest of this section sets one up, for free. It is for people who want their devices to sign in through their own project, for a build from source (which carries no client unless it is [given one](#build-from-source)), and for a maintainer preparing the project that releases are built with. Computers share one OAuth client of type **Desktop app**, whose ID and secret you paste into Soffy or build into it. An Android build gets a client of type **Android**, and there nothing is typed: Google recognises the app by its package name and the certificate that signed it.

### 1. A Google Cloud project, once

1. Open the [Google Cloud console](https://console.cloud.google.com/) and create a project. Any Google account will do.
2. Enable the **Google Drive API** for that project (**APIs & Services > Library**).
3. Set up the OAuth consent screen (**Google Auth Platform**) with user type **External**. On its **Branding** page fill in the app name, your e-mail address, and links to a home page and a privacy policy; this repository and its [PRIVACY.md](PRIVACY.md) will do. Do not upload a logo: that starts Google's verification, which Soffy does not need.
4. On the **Data access** page add the scope `https://www.googleapis.com/auth/drive.appdata`. It is the only one Soffy asks for, and Google classes it as non-sensitive.
5. On the **Audience** page, choose **Publish app** (status **In production**). You can also leave the status at **Testing** and add your own Google account under **Test users**, but then only listed test users can sign in, Google shows a warning first, and every device is signed out 7 days after it signed in. A project that releases are built with has to be published: the people who install them are not its test users.

### 2. Computers (macOS, Windows, Linux)

1. In the project, open **Clients**, choose **Create client** and the type **Desktop app**. Copy its client ID and client secret.
2. In Soffy, open **Settings**, enter both values under **Sync between devices** and save. A client you enter takes the place of a built-in one, and removing it brings the built-in one back. A second computer takes the same two on its first screen, under **I already use Soffy on another device**.
3. Choose **Sign in with Google**. Your browser opens for the sign-in and hands control back to the app.

To build the two values into the app instead, so that nobody using that build has to enter them, see [Build from source](#build-from-source).

### 3. Android

A phone needs Google Play services, and an OAuth client that matches the APK you install. No client ID or secret is entered on it.

1. Find the SHA-1 fingerprint of the certificate that signed the APK:

   ```bash
   # a debug build (pnpm android:dev, tauri android build --debug): the debug key of the computer that built it
   keytool -list -v -keystore ~/.android/debug.keystore -alias androiddebugkey -storepass android -keypass android

   # a release build: the keystore you signed it with
   keytool -list -v -keystore /path/to/your.keystore -alias <alias>

   # any APK file (apksigner is in the Android SDK's build-tools)
   apksigner verify --print-certs Soffy.apk
   ```

   It is the line that starts with `SHA1:` (apksigner: `certificate SHA-1 digest`). Soffy can also tell you: when Google turns the build down, the sign-in error names the package and the fingerprint of the app that is running.
2. In the **same project** as the desktop client, open **Clients**, choose **Create client** and the type **Android**. Enter the package name `app.soffy` and the SHA-1 fingerprint. The project matters because the hidden Drive folder belongs to it: a client in another project opens another, empty folder.
3. On the phone, choose **Sign in with Google**, in **Settings** under **Sync between devices** or on the first screen under **I already use Soffy on another device**. Google's account sheet opens over the app; pick the account you use on your other devices.

Each signing certificate needs a client of its own. A debug build from another computer, a release build, and an APK somebody else built and signed all carry different certificates. Google also accepts a pair of package name and fingerprint in one Cloud project only, so nobody can reuse another person's client: an APK signs in through the project of whoever registered its certificate. To sync through your own project, install an APK signed with your own key. Build it yourself, or sign a downloaded one again (`apksigner sign --ks /path/to/your.keystore Soffy.apk`; Android installs it only after the copy signed with the other key is removed).

### What to expect at sign-in

- Google asks for one permission: the app's own configuration data in your Google Drive. That is the hidden folder; Soffy sees nothing else in your Drive.
- With the status at **Testing**, Google first warns that it has not verified the app ("Google hasn't verified this app"). It is your own project: choose **Continue**. An account that is not a listed test user is refused there.
- With the status at **Testing**, Google withdraws the sign-in 7 days after you gave it, on computers and phones alike. Soffy then says "Google access has expired. Sign in again." Publishing the app ends that.
- On Android the sheet lists the Google accounts on the phone. Once you have chosen, Soffy is in front again and syncs.

### When it does not work

- **"Google does not know this build of Soffy" (Android).** No Android client matches the installed APK: the fingerprint is another certificate's (debug instead of release, a build from another computer), it was mistyped, or the package name is not `app.soffy`. The message shows the exact two values to register. Google says a new client can take from five minutes to a few hours to start working.
- **Signed in, but "There is no Soffy vault in this Google account yet".** The devices sign in through different Cloud projects (an Android client created in another project than the desktop client, or a built-in client on one device and your own on another), or you chose a different Google account. Each project has a hidden folder of its own in each account.
- **Google refuses the account** (in the browser: "Access blocked"). The status is **Testing** and the account is not under **Test users**. Add it, or publish the app.
- **"Sync on Android needs Google Play services".** The device has none, as some phones and emulator images do not. Sync is not available there; the rest of Soffy is. If Soffy asks for a newer version of them instead, update Google Play services and sign in again.
- **"Google Drive answered 403"** with a text about the Drive API. The Google Drive API is not enabled in the project.
- **"Cannot reach Google Drive" on a phone.** Android cuts the network of an app that is not in front, so Soffy syncs while it is open. A round that fell into the background fails, and the next one makes up for it.
- **"Google does not accept this client ID and secret" (computer).** One of the two was mistyped, or the client is not of type **Desktop app**.
- **Asked to sign in again every week.** The status is **Testing**; see step 5 of the project setup.

### Things to know

- **Keep everything in one Cloud project.** The hidden Drive folder belongs to the project its client was created in. A client from a different project cannot see a vault uploaded through the first one. Every device still has its own local copy.
- Entering another client on a computer, or removing the one you entered, signs it out of Google. The vault on it is not touched.
- For a desktop client, Google does not treat the client secret as confidential. Sign-in is protected with PKCE. A client entered in the app is kept in `google-client.json` in the app's data folder on that computer; it is not part of the vault and does not sync.
- On Android Soffy keeps no Google token. It asks Google Play services for a short-lived one each time it syncs, and remembers only that the phone is signed in.
- Soffy syncs when the vault is unlocked, when you return to the window, a few seconds after each change, and every five minutes while the window is open (the timer pauses while the window is minimized).
- **Sign out** affects that device only. Your other devices stay signed in.
- **Delete the copy in Drive** (in Settings) removes the vault from Google Drive and signs that device out. The vault on it stays. Sign out on your other devices first: one that is still signed in uploads its copy again.
- If a device is lost, remove Soffy under "Third-party apps and services" in your Google Account. That signs every device out at once. Then sign in again on the ones you still have and change the master passphrase.

### Setting up another device

1. Install Soffy there.
2. On the first screen choose **I already use Soffy on another device**.
3. With released installers on all of them there is nothing to enter. If your first device uses a client of your own, a computer needs the same client ID and secret before you sign in. A phone takes neither; it needs its Android client instead (see [Android](#3-android)).
4. Sign in with the same Google account and enter your master passphrase.

If you change the master passphrase on one device, the others ask for the new one the next time they sync.

## Copy and paste in the terminal

| | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Paste | `Ctrl+V`, `Ctrl+Shift+V`, `Shift+Insert`, right-click | `Ctrl+Shift+V`, `Shift+Insert` | `Cmd+V` |
| Copy the selection | `Ctrl+C`, `Ctrl+Shift+C`, `Ctrl+Insert`, right-click | `Ctrl+Shift+C`, `Ctrl+Insert` | `Cmd+C` |
| Interrupt the running program | `Ctrl+C` with nothing selected | `Ctrl+C` | `Ctrl+C` |
| Close the tab | `Ctrl+Shift+W` | `Ctrl+Shift+W` | `Cmd+W` |

- Pasted text with Windows line endings is sent with single line breaks, so lines are not doubled.
- Programs that ask for bracketed paste (most current shells and editors) get it, so a pasted multi-line block is not run line by line.
- On Windows, a full-screen program that uses the mouse keeps the right-click for itself. Hold `Shift` while right-clicking to copy or paste anyway.

## Project layout

```
crates/
  soffy-core/  the app without a window: the vault and SSH (Rust)
    vault/     encryption, storage on disk, merging, ~/.ssh/config import
    ssh/       connecting, terminal, SFTP, port forwarding, keys
  soffy-net/   everything that talks to the internet (Rust)
    sync/      Google sign-in, Drive storage, sync scheduling
    update.rs  the check for a newer version
src-tauri/     the window around it: requests from the interface, dialogs, keychain, menu
  gen/android/ the Android project around the same code
src/           the interface (React)
  shared/      types and the message contract with the core
tests/         tests of the interface's own logic
e2e/           runs the interface against the core and drives it
build/         the app icon
install.sh     the one-line install for macOS and Linux
install.ps1    the one-line install for Windows
```

Built with [Tauri](https://tauri.app), Rust, [russh](https://github.com/Eugeny/russh), TypeScript, React and [xterm.js](https://xtermjs.org).

## Tests

```bash
pnpm test        # the interface's own logic
pnpm test:core   # the core, without a window
pnpm test:app    # the interface against the core, end to end
```

`pnpm test:core` covers the vault encryption (including a vault file written by the first release, which must keep opening), merging of two diverged vaults, sync between two simulated devices, Google sign-in and the Drive calls against a stand-in for Google, the sign-in a phone's system does against a stand-in for that, the Google client setting, the check for a newer version, every request the interface can make, and SSH itself: it starts a throwaway `sshd` on a local port and checks the terminal, jump hosts, SFTP, all three kinds of tunnel, key installation and the key file formats against it. The SSH tests are skipped when `/usr/sbin/sshd` is not present.

`pnpm test` covers the terminal shortcuts per operating system.

`pnpm test:app` runs the real interface in a headless browser against the real core and a throwaway SSH server, with no window: it creates and unlocks a vault, adds a host, opens a terminal, types and pastes, browses, uploads and downloads files, and locks again. It needs Chrome, Chromium, Edge or Brave (`CHROME_PATH` names another one) and a built interface: `pnpm build:ui && pnpm test:app`.

## Making a release

The version lives in the root `Cargo.toml`. Pushing a tag `vX.Y.Z` that equals it starts `.github/workflows/release.yml`: the tests run, the installers are built (`Soffy-mac-arm64.dmg`, `Soffy-mac-x64.dmg`, `Soffy-win-x64.exe`, `Soffy-linux-x86_64.AppImage`), each one is installed and started once, and all are attached to a **draft** release for a person to try and publish. Nothing is published automatically.

Signing is optional and comes from repository secrets: `MAC_CERTIFICATE` and `MAC_CERTIFICATE_PASSWORD` sign the macOS builds with a Developer ID (without them they are signed ad hoc, and macOS asks before the first start); `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD` and `APPLE_TEAM_ID` notarize them as well. `ANDROID_KEYSTORE` and `ANDROID_KEYSTORE_PASSWORD` add a signed `Soffy-android.apk`. Sync in that APK signs in through the Cloud project that has an Android client for that keystore's certificate (see [Android](#3-android)).

`GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET`, also repository secrets, build a Google client of type **Desktop app** into the desktop installers, so the people who install them sign in without a project of their own. Without the two the installers carry none, and each person enters their own. The values are in no file of the repository. For a release whose devices sync with each other, the Android client for the APK's certificate belongs in the same Cloud project, and that project has to be published (**In production**): otherwise only its test users can sign in.

## License and privacy

[MIT](LICENSE). What Soffy stores and sends is described in the [privacy policy](PRIVACY.md).
