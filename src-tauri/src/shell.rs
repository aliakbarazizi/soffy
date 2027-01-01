//! The Tauri side of `Platform`: the one window, its dialogs, the clipboard
//! and the browser.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde_json::json;
use soffy_core::ssh::connect::BoxFuture;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Manager, WebviewWindow};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::{DialogExt, FilePath};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::oneshot;

use crate::platform::{Outgoing, Pick, Platform, terminal_frame};

pub const WINDOW: &str = "main";

pub struct Shell {
    app: AppHandle,
    /// Where the page listens. Replaced when the page loads again.
    stream: Mutex<Option<Channel<InvokeResponseBody>>>,
}

fn paths(picked: Vec<FilePath>) -> Vec<PathBuf> {
    picked
        .into_iter()
        .filter_map(|file| file.into_path().ok())
        .collect()
}

impl Shell {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            stream: Mutex::new(None),
        }
    }

    pub fn listen(&self, stream: Channel<InvokeResponseBody>) {
        *self
            .stream
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(stream);
    }

    pub fn window(&self) -> Option<WebviewWindow> {
        self.app.get_webview_window(WINDOW)
    }
}

impl Platform for Shell {
    fn send(&self, message: Outgoing) {
        let stream = self
            .stream
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let Some(stream) = stream else { return };
        let body = match message {
            Outgoing::Event { channel, payload } => InvokeResponseBody::Json(
                json!({ "channel": channel, "payload": payload }).to_string(),
            ),
            Outgoing::Terminal { session_id, data } => {
                InvokeResponseBody::Raw(terminal_frame(&session_id, &data))
            }
        };
        let _ = stream.send(body);
    }

    fn has_window(&self) -> bool {
        self.window().is_some()
    }

    fn pick(&self, what: Pick) -> BoxFuture<'_, Vec<PathBuf>> {
        Box::pin(async move {
            let mut dialog = self.app.dialog().file();
            #[cfg(desktop)]
            if let Some(window) = self.window() {
                dialog = dialog.set_parent(&window);
            }
            let (answer, answered) = oneshot::channel();
            match what {
                Pick::KeyFile => {
                    if let Some(home) = self.home_dir() {
                        dialog = dialog.set_directory(home.join(".ssh"));
                    }
                    dialog
                        .set_title("Choose a private key")
                        .pick_file(move |file| {
                            let _ = answer.send(paths(file.into_iter().collect()));
                        });
                }
                Pick::UploadFiles => {
                    dialog
                        .set_title("Choose files to upload")
                        .pick_files(move |files| {
                            let _ = answer.send(paths(files.unwrap_or_default()));
                        });
                }
                #[cfg(desktop)]
                Pick::UploadFolders => {
                    dialog
                        .set_title("Choose folders to upload")
                        .pick_folders(move |folders| {
                            let _ = answer.send(paths(folders.unwrap_or_default()));
                        });
                }
                #[cfg(desktop)]
                Pick::DownloadFolder => {
                    if let Some(downloads) = self.download_dir() {
                        dialog = dialog.set_directory(downloads);
                    }
                    dialog
                        .set_title("Download to")
                        .set_can_create_directories(true)
                        .pick_folder(move |folder| {
                            let _ = answer.send(paths(folder.into_iter().collect()));
                        });
                }
                // Phones have no folder dialog.
                #[cfg(mobile)]
                Pick::UploadFolders | Pick::DownloadFolder => drop(answer),
            }
            answered.await.unwrap_or_default()
        })
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        self.app
            .opener()
            .open_url(url, None::<&str>)
            .map_err(|err| err.to_string())
    }

    // On a phone the one file Soffy opens is a newer release of itself, and
    // that goes to Android's installer.
    #[cfg(target_os = "android")]
    fn open_path(&self, path: &Path) -> Result<(), String> {
        self.app
            .state::<std::sync::Arc<crate::installer::Installer>>()
            .open(path)
    }

    #[cfg(not(target_os = "android"))]
    fn open_path(&self, path: &Path) -> Result<(), String> {
        self.app
            .opener()
            .open_path(path.to_string_lossy(), None::<&str>)
            .map_err(|err| err.to_string())
    }

    fn clipboard_read(&self) -> Result<String, String> {
        // An empty clipboard, or one holding a picture, is no text: not an error.
        Ok(self.app.clipboard().read_text().unwrap_or_default())
    }

    fn clipboard_write(&self, text: &str) -> Result<(), String> {
        self.app
            .clipboard()
            .write_text(text)
            .map_err(|err| err.to_string())
    }

    fn home_dir(&self) -> Option<PathBuf> {
        self.app.path().home_dir().ok()
    }

    // A phone's Downloads folder is not the app's to write in. What Soffy
    // downloads there is its own installer, which Android's installer reads
    // from the app's cache: the file provider shares that folder.
    #[cfg(target_os = "android")]
    fn download_dir(&self) -> Option<PathBuf> {
        self.app.path().app_cache_dir().ok()
    }

    #[cfg(not(target_os = "android"))]
    fn download_dir(&self) -> Option<PathBuf> {
        self.app.path().download_dir().ok()
    }

    fn quit_soon(&self) {
        let app = self.app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1200)).await;
            app.exit(0);
        });
    }

    fn window_minimize(&self) {
        #[cfg(desktop)]
        if let Some(window) = self.window() {
            let _ = window.minimize();
        }
    }

    fn window_toggle_maximize(&self) {
        #[cfg(desktop)]
        if let Some(window) = self.window() {
            let _ = if window.is_maximized().unwrap_or(false) {
                window.unmaximize()
            } else {
                window.maximize()
            };
        }
    }

    fn window_close(&self) {
        if let Some(window) = self.window() {
            let _ = window.close();
        }
    }
}
