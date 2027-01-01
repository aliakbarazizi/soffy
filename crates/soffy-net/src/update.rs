//! Tells the person when a newer release exists, and fetches its installer.
//! The installers are not signed, so the app cannot replace itself: it
//! downloads the one for this system and hands it over to be opened, and the
//! person installs the new version by hand.
//!
//! The check is one anonymous request to GitHub. Nothing about the vault, the
//! hosts or the person is sent.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use regex::Regex;
use reqwest::header::ACCEPT;
use serde::Serialize;
use serde_json::Value;
use soffy_core::error::invalid;
use soffy_core::{AppError, Result};
use tokio::io::AsyncWriteExt;
use tokio::task::JoinHandle;

use crate::http;

/// Where a person gets the newest installer.
pub const RELEASES_PAGE: &str = "https://github.com/aliakbarazizi/soffy/releases/latest";
pub const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/aliakbarazizi/soffy/releases/latest";
const FIRST_CHECK: Duration = Duration::from_secs(8);
const INTERVAL: Duration = Duration::from_secs(12 * 60 * 60);
const TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);

pub type Version = [u32; 3];

static VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^v?([0-9]{1,6})\.([0-9]{1,6})\.([0-9]{1,6})$").expect("a valid pattern")
});

/// "v1.2.3" or "1.2.3". Anything else, pre-releases included, is not a version here.
pub fn parse_version(text: &str) -> Option<Version> {
    let found = VERSION.captures(text.trim())?;
    Some([
        found[1].parse().ok()?,
        found[2].parse().ok()?,
        found[3].parse().ok()?,
    ])
}

/// The candidate as "1.2.3" when it is a later version than the current one.
pub fn newer_version(candidate: &str, current: &str) -> Option<String> {
    let next = parse_version(candidate)?;
    let now = parse_version(current)?;
    (next > now).then(|| format!("{}.{}.{}", next[0], next[1], next[2]))
}

// ─── The asset-matching rule ────────────────────────────────────────────────
// The one place that decides which file of a release is "the installer for
// this system". Adjust it when the bundle names change.

/// The installer's file name for an OS and CPU, as `std::env::consts::OS` and
/// `ARCH` spell them. `None`: no installer is published for that system.
pub fn asset_name(os: &str, arch: &str) -> Option<String> {
    let arm = arch == "aarch64";
    match os {
        "macos" => Some(format!(
            "Soffy-mac-{}.dmg",
            if arm { "arm64" } else { "x64" }
        )),
        "windows" => Some(format!(
            "Soffy-win-{}.exe",
            if arm { "arm64" } else { "x64" }
        )),
        "linux" => Some(format!(
            "Soffy-linux-{}.AppImage",
            if arm { "arm64" } else { "x86_64" }
        )),
        // One APK holds the code for every processor a phone may have.
        "android" => Some("Soffy-android.apk".to_owned()),
        _ => None,
    }
}

// ────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

/// Bytes fetched while downloading an update's installer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct UpdateProgress {
    pub received: u64,
    pub total: u64,
}

// Nothing in the UI tells these apart: they go out under the catch-all code.
fn failed(message: impl Into<String>) -> AppError {
    AppError::new("ERROR", message)
}

fn incomplete() -> AppError {
    failed("The downloaded file is incomplete. Please try again.")
}

fn unsaved(err: std::io::Error) -> AppError {
    failed(format!("Could not save the download: {err}"))
}

/// The latest release as GitHub describes it. `None`: GitHub answered, but
/// with no release (404: nothing has been released yet; 403: its rate limit).
async fn latest_release(api: &str) -> Result<Option<Value>> {
    let unreachable = |_| failed("Cannot reach GitHub. Check the internet connection.");
    // No redirect is followed: the answer has to come from the address asked.
    let response = http::client(false, TIMEOUT)
        .get(api)
        .header(ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(unreachable)?;
    if !response.status().is_success() {
        return Ok(None);
    }
    let text = response.text().await.map_err(unreachable)?;
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|_| failed("GitHub answered with something that is not a release."))
}

/// The installer asset for this system in the latest release, if there is one.
pub async fn find_asset(os: &str, arch: &str, api: &str) -> Result<Option<ReleaseAsset>> {
    let Some(name) = asset_name(os, arch) else {
        return Ok(None);
    };
    let Some(release) = latest_release(api).await? else {
        return Ok(None);
    };
    let named = |asset: &&Value| asset.get("name").and_then(Value::as_str) == Some(name.as_str());
    let Some(asset) = release
        .get("assets")
        .and_then(Value::as_array)
        .and_then(|assets| assets.iter().find(named))
    else {
        return Ok(None);
    };
    let url = asset.get("browser_download_url").and_then(Value::as_str);
    let size = asset.get("size").and_then(Value::as_u64);
    Ok(match (url, size) {
        (Some(url), Some(size)) if size > 0 => Some(ReleaseAsset {
            url: url.to_owned(),
            name,
            size,
        }),
        _ => None,
    })
}

/// Downloads `asset` into `dest_dir`, reporting progress, and returns the file
/// path. The byte count is checked against the size the release reports, so a
/// truncated download is rejected rather than opened.
pub async fn download_asset(
    asset: &ReleaseAsset,
    dest_dir: &Path,
    mut on_progress: impl FnMut(UpdateProgress) + Send,
) -> Result<PathBuf> {
    // Only ever a plain file name: the download stays inside `dest_dir`.
    let name = Path::new(&asset.name)
        .file_name()
        .filter(|_| asset.size > 0)
        .ok_or_else(incomplete)?;
    let dest = dest_dir.join(name);

    let response = http::client(true, DOWNLOAD_TIMEOUT)
        .get(&asset.url)
        .send()
        .await
        .map_err(|_| failed("Cannot reach the download. Check the internet connection."))?;
    if !response.status().is_success() {
        return Err(failed(format!(
            "Download failed ({}).",
            response.status().as_u16()
        )));
    }

    if let Err(err) = save_body(response, &dest, asset.size, &mut on_progress).await {
        let _ = tokio::fs::remove_file(&dest).await;
        return Err(err);
    }
    on_progress(UpdateProgress {
        received: asset.size,
        total: asset.size,
    });
    Ok(dest)
}

async fn save_body(
    mut response: reqwest::Response,
    dest: &Path,
    total: u64,
    on_progress: &mut (impl FnMut(UpdateProgress) + Send),
) -> Result<()> {
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    options.mode(0o644);
    let mut file = options.open(dest).await.map_err(unsaved)?;

    let mut received = 0u64;
    let mut last_percent = None;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| failed("The download was interrupted. Please try again."))?
    {
        received += chunk.len() as u64;
        // More than the release says there is: not the file it describes.
        if received > total {
            return Err(incomplete());
        }
        file.write_all(&chunk).await.map_err(unsaved)?;
        let percent = received * 100 / total;
        if last_percent != Some(percent) {
            last_percent = Some(percent);
            on_progress(UpdateProgress { received, total });
        }
    }
    file.flush().await.map_err(unsaved)?;
    if received != total {
        return Err(incomplete());
    }
    Ok(())
}

/// The newest published version if it is later than `current`. Never fails:
/// offline, or an answer that is not a release, is just "nothing newer".
pub async fn find_newer_version(current: &str, api: &str) -> Option<String> {
    let release = latest_release(api).await.ok()??;
    newer_version(release.get("tag_name")?.as_str()?, current)
}

/// Clears the "a download is running" mark however the download ends.
struct Downloading<'a>(&'a AtomicBool);

impl Drop for Downloading<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub struct UpdateChecker {
    current: String,
    api: String,
    found: Box<dyn Fn(&str) + Send + Sync>,
    newer: Mutex<Option<String>>,
    timer: Mutex<Option<JoinHandle<()>>>,
    downloading: AtomicBool,
}

impl UpdateChecker {
    /// `current` is the running version; `found` hears of each newer version once.
    pub fn new(current: impl Into<String>, found: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Self {
            current: current.into(),
            api: LATEST_RELEASE_API.to_owned(),
            found: Box::new(found),
            newer: Mutex::new(None),
            timer: Mutex::new(None),
            downloading: AtomicBool::new(false),
        }
    }

    /// Ask somewhere other than GitHub: for development builds and tests.
    pub fn with_api(mut self, api: impl Into<String>) -> Self {
        self.api = api.into();
        self
    }

    fn newer_slot(&self) -> MutexGuard<'_, Option<String>> {
        self.newer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn timer(&self) -> MutexGuard<'_, Option<JoinHandle<()>>> {
        self.timer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A later version than the running one, once a check has found it.
    pub fn newer(&self) -> Option<String> {
        self.newer_slot().clone()
    }

    /// Checks shortly after launch, then twice a day. Call it on the tokio runtime.
    pub fn start(self: &Arc<Self>) {
        let checker = Arc::downgrade(self);
        let timer = tokio::spawn(async move {
            let mut wait = FIRST_CHECK;
            loop {
                tokio::time::sleep(wait).await;
                let Some(checker) = checker.upgrade() else {
                    break;
                };
                checker.check().await;
                wait = INTERVAL;
            }
        });
        if let Some(previous) = self.timer().replace(timer) {
            previous.abort();
        }
    }

    pub fn dispose(&self) {
        if let Some(timer) = self.timer().take() {
            timer.abort();
        }
    }

    pub async fn check(&self) {
        let Some(version) = find_newer_version(&self.current, &self.api).await else {
            return;
        };
        {
            let mut newer = self.newer_slot();
            if newer.as_deref() == Some(version.as_str()) {
                return;
            }
            *newer = Some(version.clone());
        }
        (self.found)(&version);
    }

    /// Downloads the newer release's installer for an OS and CPU into
    /// `dest_dir` and returns the file path.
    pub async fn download(
        &self,
        os: &str,
        arch: &str,
        dest_dir: &Path,
        on_progress: impl FnMut(UpdateProgress) + Send,
    ) -> Result<PathBuf> {
        if self.newer().is_none() {
            return Err(failed("There is no newer version to download."));
        }
        let Some(asset) = find_asset(os, arch, &self.api).await? else {
            return Err(failed(
                "No installer for this system is attached to the latest release.",
            ));
        };
        download_asset(&asset, dest_dir, on_progress).await
    }

    /// The "Download & install" button: fetches the installer for the system
    /// this was built for and hands it to `open`. The caller then quits the
    /// app, so the person can replace the running copy. `None`: a download
    /// was already under way, and this call did nothing.
    pub async fn download_and_open(
        &self,
        dest_dir: &Path,
        on_progress: impl FnMut(UpdateProgress) + Send,
        open: impl FnOnce(&Path) -> std::result::Result<(), String> + Send,
    ) -> Result<Option<PathBuf>> {
        if self.downloading.swap(true, Ordering::AcqRel) {
            return Ok(None);
        }
        let _downloading = Downloading(&self.downloading);
        if self.newer().is_none() {
            return Err(invalid("There is no newer version to download."));
        }
        let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
        let file = self.download(os, arch, dest_dir, on_progress).await?;
        open(&file).map_err(|err| failed(format!("Could not open the installer: {err}")))?;
        Ok(Some(file))
    }
}

impl Drop for UpdateChecker {
    fn drop(&mut self) {
        self.dispose();
    }
}
