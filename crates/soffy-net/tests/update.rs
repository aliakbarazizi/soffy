mod common;

use std::env::consts::{ARCH, OS};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use soffy_net::update::{
    LATEST_RELEASE_API, RELEASES_PAGE, ReleaseAsset, UpdateChecker, UpdateProgress, asset_name,
    download_asset, find_asset, find_newer_version, newer_version, parse_version,
};

use common::{Response, nowhere, serve};

/// A pretend GitHub that gives the same answer to everything.
async fn answering(status: u16, body: Value) -> String {
    serve(move |_| Response::json(status, body.clone())).await
}

/// A pretend GitHub whose answer the test changes as it goes.
async fn changing() -> (String, Arc<Mutex<Response>>) {
    let answer = Arc::new(Mutex::new(Response::empty(404)));
    let current = answer.clone();
    let address = serve(move |_| {
        let current = current.lock().unwrap();
        Response {
            status: current.status,
            headers: current.headers.clone(),
            body: current.body.clone(),
        }
    })
    .await;
    (address, answer)
}

fn asset(name: &str, url: String, size: usize) -> ReleaseAsset {
    ReleaseAsset {
        name: name.to_owned(),
        size: size as u64,
        url,
    }
}

fn ignore(_: UpdateProgress) {}

// ── Version numbers ─────────────────────────────────────────────────────────

#[test]
fn reads_plain_and_v_prefixed_versions_only() {
    assert_eq!(parse_version("v1.2.3"), Some([1, 2, 3]));
    assert_eq!(parse_version(" 0.10.0 "), Some([0, 10, 0]));
    let bad = [
        "1.2",
        "1.2.3-beta.1",
        "v1.2.3.4",
        "latest",
        "",
        "1.2.x",
        "1.2.3\n4",
        "1234567.0.0",
        "١.٢.٣",
    ];
    for text in bad {
        assert_eq!(parse_version(text), None, "{text:?}");
    }
}

#[test]
fn compares_number_by_number_not_as_text() {
    assert_eq!(newer_version("v0.10.0", "0.9.5").as_deref(), Some("0.10.0"));
    assert_eq!(newer_version("v1.0.0", "0.99.99").as_deref(), Some("1.0.0"));
    assert_eq!(newer_version("0.1.1", "0.1.0").as_deref(), Some("0.1.1"));
    assert_eq!(newer_version("v0.1.0", "0.1.0"), None);
    assert_eq!(newer_version("v0.0.9", "0.1.0"), None);
    assert_eq!(newer_version("v2.0.0-rc.1", "0.1.0"), None);
    assert_eq!(newer_version("v2.0.0", "not a version"), None);
}

// ── Looking for a newer release ─────────────────────────────────────────────

#[tokio::test]
async fn reports_a_later_release() {
    let api = answering(200, json!({ "tag_name": "v0.2.0" })).await;
    let newer = find_newer_version("0.1.0", &api).await;
    assert_eq!(newer.as_deref(), Some("0.2.0"));
}

#[tokio::test]
async fn asks_github_anonymously_and_follows_no_redirect() {
    assert_eq!(
        LATEST_RELEASE_API,
        "https://api.github.com/repos/aliakbarazizi/soffy/releases/latest"
    );
    assert_eq!(
        RELEASES_PAGE,
        "https://github.com/aliakbarazizi/soffy/releases/latest"
    );

    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    let address = serve(move |request| {
        let moved = request.path == "/moved";
        seen.lock().unwrap().push(request);
        if moved {
            Response::json(200, json!({ "tag_name": "v9.9.9" }))
        } else {
            Response::redirect("/moved")
        }
    })
    .await;

    assert_eq!(find_newer_version("0.1.0", &address).await, None);
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].method, "GET");
    assert_eq!(asked[0].headers["user-agent"], "soffy");
    assert_eq!(asked[0].headers["accept"], "application/vnd.github+json");
    assert!(!asked[0].headers.contains_key("authorization"));
    assert!(!asked[0].headers.contains_key("cookie"));
    assert_eq!(asked[0].body, "");
}

#[tokio::test]
async fn stays_quiet_when_there_is_nothing_newer_or_nothing_usable() {
    let quiet = [
        answering(200, json!({ "tag_name": "v0.1.0" })).await,
        answering(200, json!({ "tag_name": "v0.0.1" })).await,
        answering(404, json!({ "message": "Not Found" })).await,
        answering(403, json!({ "message": "rate limit" })).await,
        serve(|_| Response::text("<html>a sign-in page</html>")).await,
        answering(200, Value::Null).await,
        answering(200, json!({ "tag_name": 42 })).await,
        nowhere().await, // offline
    ];
    for api in quiet {
        assert_eq!(find_newer_version("0.1.0", &api).await, None);
    }
}

#[tokio::test]
async fn announces_each_newer_version_once() {
    let (api, answer) = changing().await;
    let says = |status: u16, body: Value| *answer.lock().unwrap() = Response::json(status, body);
    let found = Arc::new(Mutex::new(Vec::new()));
    let heard = found.clone();
    let checker = UpdateChecker::new("0.1.0", move |version: &str| {
        heard.lock().unwrap().push(version.to_owned())
    })
    .with_api(api);
    assert_eq!(checker.newer(), None);

    says(200, json!({ "tag_name": "v0.2.0" }));
    checker.check().await;
    checker.check().await;
    says(403, json!({ "message": "rate limit" })); // a failed check forgets nothing
    checker.check().await;
    assert_eq!(checker.newer().as_deref(), Some("0.2.0"));

    says(200, json!({ "tag_name": "v0.3.0" }));
    checker.check().await;
    assert_eq!(*found.lock().unwrap(), ["0.2.0", "0.3.0"]);
    assert_eq!(checker.newer().as_deref(), Some("0.3.0"));
}

// ── Downloading an update ───────────────────────────────────────────────────

#[test]
fn names_the_installer_for_each_system() {
    let name = |os, arch| asset_name(os, arch);
    assert_eq!(
        name("macos", "aarch64").as_deref(),
        Some("Soffy-mac-arm64.dmg")
    );
    assert_eq!(
        name("macos", "x86_64").as_deref(),
        Some("Soffy-mac-x64.dmg")
    );
    assert_eq!(
        name("windows", "x86_64").as_deref(),
        Some("Soffy-win-x64.exe")
    );
    assert_eq!(
        name("windows", "aarch64").as_deref(),
        Some("Soffy-win-arm64.exe")
    );
    assert_eq!(
        name("linux", "x86_64").as_deref(),
        Some("Soffy-linux-x86_64.AppImage")
    );
    assert_eq!(
        name("linux", "aarch64").as_deref(),
        Some("Soffy-linux-arm64.AppImage")
    );
    // One APK for every Android phone, whatever its processor.
    assert_eq!(
        name("android", "aarch64").as_deref(),
        Some("Soffy-android.apk")
    );
    assert_eq!(
        name("android", "x86_64").as_deref(),
        Some("Soffy-android.apk")
    );
    // Other systems get none.
    assert_eq!(name("ios", "aarch64"), None);
    assert_eq!(name("solaris", "x86_64"), None);
}

#[tokio::test]
async fn picks_the_asset_for_this_os_and_arch_from_the_release() {
    let release = json!({
        "assets": [
            { "name": "Soffy-mac-x64.dmg", "browser_download_url": "u-x64", "size": 10 },
            { "name": "Soffy-mac-arm64.dmg", "browser_download_url": "u-arm", "size": 20 }
        ]
    });
    let api = answering(200, release).await;
    assert_eq!(
        find_asset("macos", "aarch64", &api).await.unwrap(),
        Some(asset("Soffy-mac-arm64.dmg", "u-arm".into(), 20))
    );
    // Nothing for this platform, or a failed request, yields nothing.
    assert_eq!(find_asset("windows", "x86_64", &api).await.unwrap(), None);
    let limited = answering(403, json!({})).await;
    assert_eq!(
        find_asset("macos", "aarch64", &limited).await.unwrap(),
        None
    );

    // An asset that says nothing usable about itself is no installer.
    let vague = json!({ "assets": [{ "name": "Soffy-mac-arm64.dmg", "size": 0 }] });
    let vague = answering(200, vague).await;
    assert_eq!(find_asset("macos", "aarch64", &vague).await.unwrap(), None);

    // Not reaching GitHub at all is said, not passed off as "no installer".
    let offline = find_asset("macos", "aarch64", &nowhere().await).await;
    assert_eq!(offline.unwrap_err().code, "ERROR");
}

#[tokio::test]
async fn writes_the_file_reports_progress_and_checks_the_byte_count() {
    let dir = tempfile::tempdir().unwrap();
    let data = "a pretend installer payload";
    let address = serve(move |_| Response::text(data)).await;
    let asset = asset(
        "Soffy-mac-arm64.dmg",
        format!("{address}/a.dmg"),
        data.len(),
    );

    let mut seen = Vec::new();
    let file = download_asset(&asset, dir.path(), |progress| seen.push(progress))
        .await
        .unwrap();
    assert_eq!(file, dir.path().join(&asset.name));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), data);
    let whole = UpdateProgress {
        received: asset.size,
        total: asset.size,
    };
    assert_eq!(seen.last(), Some(&whole));
    assert!(seen.is_sorted_by_key(|progress| progress.received));
    assert_eq!(
        serde_json::to_value(whole).unwrap(),
        json!({ "received": data.len(), "total": data.len() })
    );
}

#[tokio::test]
async fn follows_github_to_where_the_file_really_is() {
    let dir = tempfile::tempdir().unwrap();
    let data = "kept on another server";
    let address = serve(move |request| match request.path.as_str() {
        "/download/Soffy-mac-arm64.dmg" => Response::redirect("/storage/abc"),
        "/storage/abc" => Response::text(data),
        _ => Response::empty(404),
    })
    .await;
    let url = format!("{address}/download/Soffy-mac-arm64.dmg");
    let asset = asset("Soffy-mac-arm64.dmg", url, data.len());

    let file = download_asset(&asset, dir.path(), ignore).await.unwrap();
    assert_eq!(std::fs::read_to_string(file).unwrap(), data);
}

#[tokio::test]
async fn rejects_and_deletes_a_truncated_download() {
    let dir = tempfile::tempdir().unwrap();
    let address = serve(|_| Response::text("short")).await;
    let asset = asset("Soffy-mac-arm64.dmg", format!("{address}/a.dmg"), 5 + 99);

    let err = download_asset(&asset, dir.path(), ignore)
        .await
        .unwrap_err();
    assert!(err.message.contains("incomplete"), "{}", err.message);
    assert_eq!(err.code, "ERROR");
    assert!(!dir.path().join(&asset.name).exists());

    // Nor one that is more than the release said it would be.
    let asset = ReleaseAsset { size: 2, ..asset };
    let err = download_asset(&asset, dir.path(), ignore)
        .await
        .unwrap_err();
    assert!(err.message.contains("incomplete"), "{}", err.message);
    assert!(!dir.path().join(&asset.name).exists());
}

#[tokio::test]
async fn says_so_when_the_download_is_refused_and_stays_inside_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    let inside = dir.path().join("downloads");
    std::fs::create_dir(&inside).unwrap();
    let address = serve(|request| match request.path.as_str() {
        "/gone" => Response::empty(404),
        _ => Response::text("x"),
    })
    .await;

    let gone = asset("Soffy-mac-arm64.dmg", format!("{address}/gone"), 1);
    let err = download_asset(&gone, &inside, ignore).await.unwrap_err();
    assert_eq!(err.message, "Download failed (404).");
    assert!(!inside.join(&gone.name).exists());

    // A name that points elsewhere is only ever used as a file name.
    let sly = asset("../escaped.dmg", format!("{address}/a.dmg"), 1);
    let file = download_asset(&sly, &inside, ignore).await.unwrap();
    assert_eq!(file, inside.join("escaped.dmg"));
    assert!(!dir.path().join("escaped.dmg").exists());
}

#[tokio::test]
async fn downloads_the_installer_for_this_system_and_hands_it_over_to_be_opened() {
    // Where there is no installer for the system the tests run on, there is
    // nothing to hand over.
    let Some(name) = asset_name(OS, ARCH) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let data = "a pretend installer payload";
    let with_installer = Arc::new(Mutex::new(false));
    let attached = with_installer.clone();
    let wanted = name.clone();
    let address = serve(move |request| {
        if request.path != "/latest" {
            return Response::text(data);
        }
        let host = &request.headers["host"];
        let mut release = json!({ "tag_name": "v0.2.0", "assets": [] });
        if *attached.lock().unwrap() {
            release["assets"] = json!([{
                "name": wanted,
                "browser_download_url": format!("http://{host}/files/installer"),
                "size": data.len()
            }]);
        }
        Response::json(200, release)
    })
    .await;
    let checker = UpdateChecker::new("0.1.0", |_: &str| {}).with_api(format!("{address}/latest"));
    let opened = Mutex::new(Vec::<PathBuf>::new());
    let open = |file: &std::path::Path| {
        opened.lock().unwrap().push(file.to_owned());
        Ok(())
    };

    // Nothing newer is known yet.
    let early = checker.download_and_open(dir.path(), ignore, open).await;
    let early = early.unwrap_err();
    assert_eq!(early.code, "INVALID");
    assert_eq!(early.message, "There is no newer version to download.");
    let early = checker.download(OS, ARCH, dir.path(), ignore).await;
    assert_eq!(early.unwrap_err().code, "ERROR");

    // A newer release, but without an installer for this system.
    checker.check().await;
    assert_eq!(checker.newer().as_deref(), Some("0.2.0"));
    let missing = checker.download_and_open(dir.path(), ignore, open).await;
    assert_eq!(
        missing.unwrap_err().message,
        "No installer for this system is attached to the latest release."
    );

    // With one: pressing the button twice downloads once.
    *with_installer.lock().unwrap() = true;
    let (once, twice) = tokio::join!(
        checker.download_and_open(dir.path(), ignore, open),
        checker.download_and_open(dir.path(), ignore, open),
    );
    let file = dir.path().join(&name);
    assert_eq!(once.unwrap(), Some(file.clone()));
    assert_eq!(twice.unwrap(), None);
    assert_eq!(opened.lock().unwrap().as_slice(), [file.as_path()]);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), data);

    // An installer that will not open is reported, and the button works again.
    let stuck = |_: &std::path::Path| Err("no program opens this".to_owned());
    let failed = checker.download_and_open(dir.path(), ignore, stuck).await;
    assert_eq!(
        failed.unwrap_err().message,
        "Could not open the installer: no program opens this"
    );
    let again = checker.download_and_open(dir.path(), ignore, open).await;
    assert_eq!(again.unwrap(), Some(file));
}
