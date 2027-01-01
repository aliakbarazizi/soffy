//! Soffy's window. The app itself lives in `ipc.rs` and the two core crates;
//! this file starts it, opens the one window and passes its events on.

#[cfg(target_os = "android")]
mod google;
#[cfg(target_os = "android")]
mod installer;
pub mod ipc;
#[cfg(desktop)]
mod keychain;
#[cfg(target_os = "android")]
mod keystore;
#[cfg(target_os = "macos")]
mod menu;
pub mod platform;
pub mod prompts;
mod shell;

use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::webview::NewWindowResponse;
use tauri::{
    AppHandle, DragDropEvent, Manager, RunEvent, State, Url, WebviewWindowBuilder, WindowEvent,
};
use tokio::sync::watch;

use crate::ipc::{GoogleSignIn, Services, Setup};
#[cfg(desktop)]
use crate::keychain::Keychain;
use crate::platform::Platform;
use crate::shell::{Shell, WINDOW};

/// The Google client this build was given when it was made (`build.rs` says
/// where from), so that nobody using it has to set up a Google project
/// first. A build made without one has none: each person enters their own.
#[cfg(desktop)]
fn built_in_client() -> Option<soffy_net::sync::GoogleClient> {
    soffy_net::sync::check_client(
        option_env!("SOFFY_GOOGLE_CLIENT_ID")?,
        option_env!("SOFFY_GOOGLE_CLIENT_SECRET")?,
    )
    .ok()
}

/// The app behind the window, once it has started. Starting reads the
/// keychain, and the system may stop there to ask the person: the window
/// opens meanwhile, and what the page asks waits for the answer.
struct Starting(watch::Receiver<Option<Arc<Services>>>);

impl Starting {
    async fn services(&self) -> Result<Arc<Services>, ()> {
        let mut started = self.0.clone();
        let services = started.wait_for(Option::is_some).await.map_err(drop)?;
        services.clone().ok_or(())
    }
}

/// Every request of the page: a channel name and its arguments.
#[tauri::command]
async fn call(
    starting: State<'_, Starting>,
    channel: String,
    args: Vec<Value>,
) -> Result<Value, ()> {
    let services = starting.services().await?;
    // For a developer watching what the page asks. Never the arguments: they carry secrets.
    if cfg!(debug_assertions) && std::env::var_os("SOFFY_TRACE").is_some() {
        eprintln!("call {channel}");
    }
    Ok(services.call(&channel, args).await)
}

/// The page is ready to hear events.
#[tauri::command]
fn listen(shell: State<'_, Arc<Shell>>, stream: Channel<InvokeResponseBody>) {
    shell.listen(stream);
}

/// The folder of a trial run, when `SOFFY_DATA_DIR` names one.
fn trial_dir() -> Option<PathBuf> {
    std::env::var_os("SOFFY_DATA_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
}

/// Where the vault and the settings live. On a computer that is a folder
/// named after the app, next to those of other apps; `SOFFY_DATA_DIR` names
/// another one, which keeps a trial run away from the real vault.
fn data_dir(app: &AppHandle) -> tauri::Result<PathBuf> {
    if let Some(dir) = trial_dir() {
        return Ok(dir);
    }
    if cfg!(desktop) {
        Ok(app.path().data_dir()?.join("Soffy"))
    } else {
        app.path().app_data_dir()
    }
}

/// The window only ever shows the bundled page.
fn is_app_page(app: &AppHandle, url: &Url) -> bool {
    let dev = app.config().build.dev_url.as_ref();
    let same_origin = |other: &Url| {
        other.scheme() == url.scheme()
            && other.host_str() == url.host_str()
            && other.port_or_known_default() == url.port_or_known_default()
    };
    match url.scheme() {
        "tauri" => true,
        "http" | "https" if url.host_str() == Some("tauri.localhost") => true,
        _ => cfg!(dev) && dev.is_some_and(same_origin),
    }
}

fn open_window(app: &AppHandle) -> Result<(), Box<dyn Error>> {
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == WINDOW)
        .ok_or("tauri.conf.json describes no main window")?;
    let guard = app.clone();
    let links = app.clone();
    let window = WebviewWindowBuilder::from_config(app, config)?
        .on_navigation(move |url| is_app_page(&guard, url))
        // Links open in the browser, never in a second window.
        .on_new_window(move |url, _features| {
            if url.scheme() == "https" {
                let _ = links.state::<Arc<Shell>>().open_url(url.as_str());
            }
            NewWindowResponse::Deny
        });
    // Windows would put a title bar of its own above the tab bar. There the
    // tab bar is the title bar, and the page draws the window's buttons.
    #[cfg(windows)]
    let window = window.decorations(false);
    window.build()?;
    Ok(())
}

fn setup(app: &AppHandle) -> Result<(), Box<dyn Error>> {
    let data_dir = data_dir(app)?;

    let shell = Arc::new(Shell::new(app.clone()));
    app.manage(shell.clone());

    // A build run from source can be pointed at a stand-in, to try the update notice out.
    let releases_api = cfg!(dev)
        .then(|| std::env::var("SOFFY_RELEASES_API").ok())
        .flatten();
    // A computer keeps the vault key and the Google sign-in in its keychain,
    // a trial run under a name of its own. A phone has the vault key sealed
    // by the Android Keystore, and Android signs in to Google itself.
    #[cfg(desktop)]
    let entry = if trial_dir().is_some() {
        Keychain::trial
    } else {
        Keychain::new
    };
    #[cfg(desktop)]
    let (key_cache, google) = (
        Arc::new(entry("vault-key")),
        GoogleSignIn::Browser {
            tokens: Arc::new(entry("google-sign-in")),
            built_in: built_in_client(),
        },
    );
    #[cfg(target_os = "android")]
    let (key_cache, google) = (
        app.state::<Arc<keystore::Keystore>>().inner().clone(),
        GoogleSignIn::System(app.state::<Arc<google::PlayServices>>().inner().clone()),
    );
    let start = Services::start(Setup {
        platform: shell,
        data_dir,
        version: app.package_info().version.to_string(),
        key_cache,
        google,
        releases_api,
    });
    let (started, starting) = watch::channel(None);
    app.manage(Starting(starting));
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let services = start.await;
        handle.manage(services.clone());
        let _ = started.send(Some(services));
    });

    // Only macOS has a menu bar to fill. In a window it would be a second
    // bar above the tabs, so Windows and Linux have none.
    #[cfg(target_os = "macos")]
    {
        let handle = app.clone();
        menu::install(app, move || {
            if let Some(services) = handle.try_state::<Arc<Services>>() {
                services.close_tab();
            }
        })?;
    }
    open_window(app)
}

fn window_event(window: &tauri::Window, event: &WindowEvent) {
    let Some(services) = window.try_state::<Arc<Services>>() else {
        return;
    };
    match event {
        // Sync the moment the window comes back; pause the periodic poll while
        // it is minimized, but not when it is merely covered by another window.
        WindowEvent::Focused(true) => services.window_focused(),
        WindowEvent::Focused(false) => {
            services.window_minimized(window.is_minimized().unwrap_or(false))
        }
        WindowEvent::Resized(_) => {
            services.window_minimized(window.is_minimized().unwrap_or(false));
            services.window_maximized(window.is_maximized().unwrap_or(false));
        }
        WindowEvent::DragDrop(DragDropEvent::Enter { .. }) => services.files_dragged(true),
        WindowEvent::DragDrop(DragDropEvent::Leave) => services.files_dragged(false),
        WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) => services.files_dropped(paths),
        _ => {}
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    // A second launch brings the running window forward instead.
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
        if let Some(window) = app.get_webview_window(WINDOW) {
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
    }));
    // Google's account sheet and the Keystore, which only Android has.
    #[cfg(target_os = "android")]
    let builder = builder
        .plugin(google::plugin())
        .plugin(keystore::plugin())
        .plugin(installer::plugin());
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        // The page asks through `app:openExternal`; it gets no link handler of its own.
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        .invoke_handler(tauri::generate_handler![call, listen])
        .setup(|app| setup(app.handle()))
        .on_window_event(window_event)
        .build(tauri::generate_context!())
        .expect("Soffy could not start")
        .run(|app, event| {
            // One window: closing it ends every session and the app.
            if let RunEvent::Exit = event
                && let Some(services) = app.try_state::<Arc<Services>>()
            {
                tauri::async_runtime::block_on(async { services.shutdown() });
            }
        });
}
