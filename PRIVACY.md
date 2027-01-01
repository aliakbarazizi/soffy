# Soffy privacy policy

Last updated: 2 January 2027

Soffy is an SSH client. It runs on your own computer or phone. There is no Soffy server, no account with us, no analytics and no advertising. The people who make Soffy never receive your hosts, passwords, keys, files or your Google account details.

## What Soffy stores, and where

Everything you save in Soffy (hosts, user names, passwords, SSH keys, port forwards, snippets and the keys of servers you have accepted) is kept in one vault file on your computer. The file is encrypted with your master passphrase. The passphrase is never stored and never leaves your computer.

The vault and Soffy's settings live in Soffy's data folder:

| System | Folder |
| --- | --- |
| macOS | `~/Library/Application Support/Soffy` |
| Windows | `%APPDATA%\Soffy` |
| Linux | `~/.local/share/Soffy` |
| Android | the app's private storage |

If you tick "Stay unlocked on this device", the key that opens the vault is also kept on that device, protected by the operating system's keychain. On an Android phone it is sealed by a key of the phone's own key store, which never leaves it and works only while the phone is unlocked; the sealed key is kept in the app's private storage and is left out of backups.

## Google Drive sync (optional)

Sync is off until you sign in to Google in Soffy. When it is on:

- **What Soffy asks Google for.** One permission, `drive.appdata`: access to Soffy's own hidden folder in your Google Drive. Soffy cannot see, list, read or change any other file in your Drive.
- **What Soffy puts in Google Drive.** One file: the encrypted vault. Google stores it but cannot read it, because it is encrypted on your computer before it is uploaded and the passphrase is never sent.
- **What Soffy reads from Google.** That same file, to bring your other computers up to date, and the e-mail address of the Google account you signed in with. The address is shown in Settings so you can tell which account is connected. It is stored only on your computer.
- **The sign-in itself.** You sign in on Google's own page in your browser. Soffy never sees your Google password. Google gives Soffy a token that lets it reach its hidden folder; the token is stored on your computer, protected by the operating system's keychain. On an Android phone you sign in on the account sheet of Google Play services instead, with a Google account that is on the phone. Soffy stores no Google token there: it asks Google Play services for a short-lived one each time it syncs, and keeps only a note that the phone is signed in.
- **Who else gets this data.** Nobody. Soffy does not send data from Google, or anything else, to its makers or to any third party. It is not used for advertising, is not sold, and is not read by any person.

Soffy's use of information received from Google APIs adheres to the [Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy), including the Limited Use requirements.

On a computer, sign-in goes through a Google client ID. A released installer has one built in, which belongs to the Google Cloud project of whoever built it: for the releases on GitHub, Soffy's maintainer. You can enter one of your own in Settings instead; it is kept in Soffy's data folder on that computer and is not part of the vault. On Android no client ID is entered: Google recognises the app by its package name and the certificate that signed it, and sign-in goes through the Google Cloud project where that certificate is registered. For a released APK that is the project of its release, and your own if you built or signed the app yourself. Whichever project it is, the vault goes to your own Google Drive. The owner of a project sees usage figures from Google, such as the number of requests, and nothing of your vault.

## Other connections Soffy makes

- **Your servers.** Soffy connects to the SSH servers you tell it to, and sends them what is needed to sign in and to do what you ask. The first time you open a terminal on a host it also runs one read-only command there (`cat /etc/os-release; uname -s`) to learn which system the server runs, so it can show that system's logo. The answer is kept in your vault and goes nowhere else.
- **New versions.** Soffy asks GitHub, at start and about twice a day, whether a newer release exists. The request is anonymous and says nothing about you or your vault. GitHub sees your IP address, as any website you visit does.
- **Links.** A link you click in Soffy opens in your browser.

Soffy makes no other connections.

## Deleting your data

- **The copy in Google Drive.** In Soffy: Settings, then "Delete the copy in Drive…". This removes the vault from Google Drive and signs that computer out. You can also delete it from Google's side: Google Drive settings, "Manage apps", Soffy, "Delete hidden app data".
- **Soffy's access to your Google account.** Signing out in Soffy's Settings makes that one computer forget the sign-in. To withdraw Soffy's access altogether, on every computer at once, remove Soffy under "Third-party apps and services" in your Google Account.
- **The data on a computer.** Delete Soffy's data folder (see the table above), then uninstall Soffy.

## Children

Soffy is a tool for administering servers and is not directed at children.

## Changes to this policy

Changes are made in this file. Its history is public: <https://github.com/aliakbarazizi/soffy/commits/main/PRIVACY.md>.

## Questions

Open an issue at <https://github.com/aliakbarazizi/soffy/issues>.
