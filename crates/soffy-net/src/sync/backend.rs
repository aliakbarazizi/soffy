use std::path::PathBuf;

use sha2::{Digest, Sha256};
use soffy_core::{AppError, Result};

use crate::BoxFuture;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteFile {
    pub content: String,
    /// Opaque marker of this exact version of the file.
    pub revision: String,
}

/// Somewhere the encrypted vault file is kept so other devices can reach it.
pub trait SyncBackend: Send + Sync {
    fn read(&self) -> BoxFuture<'_, Result<Option<RemoteFile>>>;

    /// Replaces the remote file, but only if it is still at `expected`
    /// (None: it must not exist yet). Fails with CONFLICT otherwise.
    /// Resolves with the new revision.
    ///
    /// `fresh`: store the content as a new file and delete the old one, so
    /// that no earlier version of it is kept anywhere. Used after a passphrase
    /// change, when earlier versions are the ones the old passphrase opens.
    fn write<'a>(
        &'a self,
        content: &'a str,
        expected: Option<&'a str>,
        fresh: bool,
    ) -> BoxFuture<'a, Result<String>>;

    /// Removes the remote copy, if there is one.
    fn remove(&self) -> BoxFuture<'_, Result<()>>;
}

pub fn conflict() -> AppError {
    AppError::new(
        "CONFLICT",
        "The vault changed on another device while syncing.",
    )
}

pub fn is_conflict(err: &AppError) -> bool {
    err.code == "CONFLICT"
}

/// Keeps the vault file in a plain folder. Used by tests.
pub struct FolderBackend {
    dir: PathBuf,
}

impl FolderBackend {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn file(&self) -> PathBuf {
        self.dir.join("vault.json")
    }

    async fn current(&self) -> Option<RemoteFile> {
        let content = tokio::fs::read_to_string(self.file()).await.ok()?;
        let revision = revision_of(&content);
        Some(RemoteFile { content, revision })
    }
}

fn io(err: std::io::Error) -> AppError {
    AppError::new("IO", format!("Could not write the synced copy: {err}"))
}

impl SyncBackend for FolderBackend {
    fn read(&self) -> BoxFuture<'_, Result<Option<RemoteFile>>> {
        Box::pin(async move { Ok(self.current().await) })
    }

    fn write<'a>(
        &'a self,
        content: &'a str,
        expected: Option<&'a str>,
        _fresh: bool,
    ) -> BoxFuture<'a, Result<String>> {
        Box::pin(async move {
            let current = self.current().await;
            if current.as_ref().map(|file| file.revision.as_str()) != expected {
                return Err(conflict());
            }
            tokio::fs::create_dir_all(&self.dir).await.map_err(io)?;
            tokio::fs::write(self.file(), content).await.map_err(io)?;
            Ok(revision_of(content))
        })
    }

    fn remove(&self) -> BoxFuture<'_, Result<()>> {
        Box::pin(async move {
            match tokio::fs::remove_file(self.file()).await {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(io(err)),
                _ => Ok(()),
            }
        })
    }
}

fn revision_of(content: &str) -> String {
    Sha256::digest(content.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
