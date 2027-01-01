use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, MutexGuard};

use regex::Regex;
use serde::{Deserialize, Serialize};
use soffy_core::error::invalid;
use soffy_core::{AppError, Result};

/// The Google OAuth client ("Desktop app" type) that sign-in goes through.
///
/// A build may carry one, so that nobody using it has to set up a Google
/// project first; a person can still enter their own, in Settings or on the
/// first screen, and that one is then used instead.
///
/// The entered one is kept in a plain file. Google does not treat the secret
/// of a desktop client as confidential, and sign-in is protected by PKCE
/// instead.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoogleClient {
    pub client_id: String,
    pub client_secret: String,
}

// Hand-written so a stray `{:?}` can never print the secret.
impl std::fmt::Debug for GoogleClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoogleClient")
            .field("client_id", &self.client_id)
            .finish_non_exhaustive()
    }
}

/// Where the Google client ID comes from: the build, the person using it,
/// the system (a phone names the app to Google itself, so there is none to
/// enter), or nowhere yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GoogleClientSource {
    None,
    Builtin,
    Custom,
    System,
}

static CLIENT_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[0-9]+-[0-9a-z_]+\.apps\.googleusercontent\.com$").expect("a valid pattern")
});

/// Cleans up what was typed or pasted; fails when it cannot be a client.
pub fn check_client(client_id: &str, client_secret: &str) -> Result<GoogleClient> {
    let id = client_id.trim();
    let secret = client_secret.trim();
    if id.is_empty() {
        return Err(invalid("Enter the client ID."));
    }
    if !CLIENT_ID.is_match(id) {
        return Err(invalid(
            "That is not a Google client ID. It ends in .apps.googleusercontent.com.",
        ));
    }
    if secret.is_empty() {
        return Err(invalid("Enter the client secret."));
    }
    if secret.contains(char::is_whitespace) || secret.chars().count() > 200 {
        return Err(invalid("That is not a client secret."));
    }
    Ok(GoogleClient {
        client_id: id.to_owned(),
        client_secret: secret.to_owned(),
    })
}

fn io(err: std::io::Error) -> AppError {
    AppError::new("IO", format!("Could not save the Google client: {err}"))
}

pub struct ClientSettings {
    file: PathBuf,
    built_in: Option<GoogleClient>,
    custom: Mutex<Option<GoogleClient>>,
}

impl ClientSettings {
    pub fn new(file: impl Into<PathBuf>) -> Self {
        Self {
            file: file.into(),
            built_in: None,
            custom: Mutex::new(None),
        }
    }

    /// The client this build carries. It is used until the person enters
    /// their own, and again once they remove theirs.
    pub fn with_built_in(mut self, client: Option<GoogleClient>) -> Self {
        self.built_in = client;
        self
    }

    fn custom(&self) -> MutexGuard<'_, Option<GoogleClient>> {
        self.custom
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub async fn load(&self) {
        // Nothing saved, or the file is damaged: no client of the person's.
        let saved = tokio::fs::read_to_string(&self.file)
            .await
            .ok()
            .and_then(|text| serde_json::from_str::<GoogleClient>(&text).ok())
            .and_then(|saved| check_client(&saved.client_id, &saved.client_secret).ok());
        *self.custom() = saved;
    }

    pub fn current(&self) -> Option<GoogleClient> {
        self.custom().clone().or_else(|| self.built_in.clone())
    }

    pub fn source(&self) -> GoogleClientSource {
        if self.custom().is_some() {
            GoogleClientSource::Custom
        } else if self.built_in.is_some() {
            GoogleClientSource::Builtin
        } else {
            GoogleClientSource::None
        }
    }

    pub fn is_current(&self, client: &GoogleClient) -> bool {
        self.current().as_ref() == Some(client)
    }

    pub async fn set(&self, client: GoogleClient) -> Result<()> {
        let text = serde_json::to_string(&client).expect("a client always serializes");
        write_private(&self.file, text).await.map_err(io)?;
        *self.custom() = Some(client);
        Ok(())
    }

    /// Forget the entered client. What the build carries is used again; with
    /// none, sync is off until a new one is entered.
    pub async fn clear(&self) -> Result<()> {
        match tokio::fs::remove_file(&self.file).await {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(io(err)),
            _ => {}
        }
        *self.custom() = None;
        Ok(())
    }
}

/// Writes a small settings file only this account can read.
pub(crate) async fn write_private(file: &std::path::Path, text: String) -> std::io::Result<()> {
    let file = file.to_owned();
    tokio::task::spawn_blocking(move || {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(&file)?.write_all(text.as_bytes())
    })
    .await
    .map_err(std::io::Error::other)?
}
