//! What the app needs from the system it runs on: a window to talk to, file
//! dialogs, the clipboard, the browser. The real one is the Tauri window
//! (`shell.rs`); tests put a stand-in here.

use std::path::{Path, PathBuf};

use serde_json::Value;
use soffy_core::ssh::connect::BoxFuture;

/// Something for the page.
pub enum Outgoing {
    Event {
        channel: &'static str,
        payload: Value,
    },
    /// Terminal output travels as bytes, not JSON: there is a lot of it.
    Terminal { session_id: String, data: Vec<u8> },
}

/// Terminal output as the page reads it: the length of the session id, the
/// session id, then the bytes.
pub fn terminal_frame(session_id: &str, data: &[u8]) -> Vec<u8> {
    let id = &session_id.as_bytes()[..session_id.len().min(usize::from(u8::MAX))];
    let mut frame = Vec::with_capacity(1 + id.len() + data.len());
    frame.push(id.len() as u8);
    frame.extend_from_slice(id);
    frame.extend_from_slice(data);
    frame
}

/// A question only the person can answer in a system dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    KeyFile,
    UploadFiles,
    UploadFolders,
    DownloadFolder,
}

pub trait Platform: Send + Sync {
    fn send(&self, message: Outgoing);

    /// Whether anyone is there to answer a question.
    fn has_window(&self) -> bool;

    /// Empty when the dialog was cancelled.
    fn pick(&self, what: Pick) -> BoxFuture<'_, Vec<PathBuf>>;

    fn open_url(&self, url: &str) -> Result<(), String>;
    /// Opens a downloaded installer with whatever the system installs it with.
    fn open_path(&self, path: &Path) -> Result<(), String>;

    fn clipboard_read(&self) -> Result<String, String>;
    fn clipboard_write(&self, text: &str) -> Result<(), String>;

    fn home_dir(&self) -> Option<PathBuf>;
    /// Where a download of the app's own is saved.
    fn download_dir(&self) -> Option<PathBuf>;

    /// Ends the app shortly, once the reply to the page is out.
    fn quit_soon(&self);

    // What Soffy's own window buttons do, where the page draws the title bar.
    fn window_minimize(&self);
    /// Fills the screen, or goes back to the size it had before.
    fn window_toggle_maximize(&self);
    /// As the system's close button: the app ends with its one window.
    fn window_close(&self);
}

/// `process.platform` as the page knows it.
pub fn platform_name() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}
