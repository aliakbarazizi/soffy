//! The folders of this device, as the file manager shows them next to a
//! server's. Only listing: transfers go through `ssh::sftp`.

use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::error::{AppError, Result, invalid};
use crate::types::{LocalEntry, LocalListing};

/// The path without `.`, `..` and doubled separators, the way a shell's `cd`
/// reads it. Links are not resolved: a folder keeps the name it was opened by.
pub fn clean(path: &Path) -> PathBuf {
    let mut cleaned = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            // Nothing is above the top.
            Component::ParentDir => {
                if matches!(cleaned.components().next_back(), Some(Component::Normal(_))) {
                    cleaned.pop();
                }
            }
            other => cleaned.push(other),
        }
    }
    cleaned
}

fn local_error(err: &std::io::Error, dir: &Path) -> AppError {
    let detail = match err.kind() {
        ErrorKind::NotFound => "no such folder.".to_owned(),
        ErrorKind::PermissionDenied => "permission denied.".to_owned(),
        ErrorKind::NotADirectory => "not a folder.".to_owned(),
        _ => err.to_string(),
    };
    AppError::new("LOCAL", format!("{}: {detail}", dir.display()))
}

/// What is in a folder of this device: folders first, then by name.
pub async fn list(dir: &Path) -> Result<LocalListing> {
    if !dir.is_absolute() {
        return Err(invalid("Enter the full path of a folder on this device."));
    }
    let dir = clean(dir);
    // One trip to the blocking pool, not one per file: folders can be large.
    tokio::task::spawn_blocking(move || read(&dir))
        .await
        .map_err(|err| AppError::new("ERROR", err.to_string()))?
}

fn read(dir: &Path) -> Result<LocalListing> {
    let failed = |err: std::io::Error| local_error(&err, dir);
    let mut entries = Vec::new();
    for child in std::fs::read_dir(dir).map_err(failed)? {
        let child = child.map_err(failed)?;
        let path = child.path();
        // A name that is not text could not be handed back by the page.
        let (Ok(name), Some(path_text)) = (child.file_name().into_string(), path.to_str()) else {
            continue;
        };
        let is_link = child.file_type().is_ok_and(|kind| kind.is_symlink());
        // Follow links so a link to a folder can be opened like one. A
        // broken link stays listed as a file.
        let Ok(stat) = std::fs::metadata(&path).or_else(|_| child.metadata()) else {
            continue;
        };
        let mtime = stat
            .modified()
            .ok()
            .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_millis() as u64);
        entries.push(LocalEntry {
            name,
            path: path_text.to_owned(),
            is_dir: stat.is_dir(),
            is_link,
            size: if stat.is_dir() { 0 } else { stat.len() },
            mtime,
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(LocalListing {
        path: dir.to_string_lossy().into_owned(),
        parent: dir
            .parent()
            .map(|parent| parent.to_string_lossy().into_owned()),
        entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_read_the_way_a_shell_reads_it() {
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        let at = |rest: &str| Path::new(root).join(rest);
        assert_eq!(clean(&at("home/me/./notes")), at("home/me/notes"));
        assert_eq!(clean(&at("home/me/../you")), at("home/you"));
        assert_eq!(clean(&at("home//me/")), at("home/me"));
        // Nothing is above the top.
        assert_eq!(clean(&at("../..")), Path::new(root));
        assert_eq!(clean(&at("home/../../etc")), at("etc"));
    }

    #[tokio::test]
    async fn a_folder_is_listed_with_its_folders_first() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("zebra")).unwrap();
        std::fs::create_dir(root.join("Alpha")).unwrap();
        std::fs::write(root.join("notes.txt"), "hello").unwrap();
        std::fs::write(root.join("Build.log"), "").unwrap();
        std::fs::write(root.join(".hidden"), "").unwrap();

        let listing = list(&root.join("zebra").join("..")).await.unwrap();
        assert_eq!(listing.path, root.to_string_lossy());
        assert_eq!(
            listing.parent.as_deref(),
            root.parent().map(|p| p.to_string_lossy()).as_deref()
        );
        let names: Vec<_> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            ["Alpha", "zebra", ".hidden", "Build.log", "notes.txt"]
        );

        let notes = listing.entries.last().unwrap();
        assert_eq!(notes.path, root.join("notes.txt").to_string_lossy());
        assert_eq!((notes.is_dir, notes.is_link, notes.size), (false, false, 5));
        assert!(notes.mtime > 0);
        let folder = &listing.entries[0];
        assert_eq!((folder.is_dir, folder.size), (true, 0));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_link_to_a_folder_opens_like_one_and_a_broken_link_stays_listed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("real")).unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("link")).unwrap();
        std::os::unix::fs::symlink(root.join("gone"), root.join("broken")).unwrap();

        let listing = list(root).await.unwrap();
        let entry = |name: &str| listing.entries.iter().find(|e| e.name == name).unwrap();
        assert_eq!((entry("link").is_dir, entry("link").is_link), (true, true));
        assert_eq!(
            (entry("broken").is_dir, entry("broken").is_link),
            (false, true)
        );
    }

    #[tokio::test]
    async fn a_folder_that_cannot_be_listed_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let missing = list(&dir.path().join("missing")).await.unwrap_err();
        assert_eq!(missing.code, "LOCAL");
        assert!(missing.message.ends_with("no such folder."), "{missing}");

        std::fs::write(dir.path().join("file"), "").unwrap();
        let file = list(&dir.path().join("file")).await.unwrap_err();
        assert_eq!(file.code, "LOCAL");

        assert_eq!(
            list(Path::new("some/folder")).await.unwrap_err().code,
            "INVALID"
        );
    }
}
