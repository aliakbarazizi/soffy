use std::path::Path;

/// What a build may be given to carry: a Google OAuth client, so that nobody
/// using that build has to set one up. `lib.rs` reads them with `option_env!`.
const GIVEN: [&str; 2] = ["SOFFY_GOOGLE_CLIENT_ID", "SOFFY_GOOGLE_CLIENT_SECRET"];

fn main() {
    // They come from the environment, or from `.env` next to the workspace's
    // Cargo.toml. That file is not in git, so a secret in it stays here.
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.env");
    let saved = std::fs::read_to_string(&file).unwrap_or_default();
    // Only when it is there: a missing file counts as changed on every build.
    if file.exists() {
        println!("cargo:rerun-if-changed={}", file.display());
    }
    for name in GIVEN {
        println!("cargo:rerun-if-env-changed={name}");
        // The environment wins, and the compiler sees it by itself.
        if std::env::var(name).is_ok_and(|value| !value.trim().is_empty()) {
            continue;
        }
        if let Some(value) = from_file(&saved, name) {
            println!("cargo:rustc-env={name}={value}");
        }
    }
    tauri_build::build()
}

/// `NAME=value` on a line of its own, the value in quotes or not.
fn from_file<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines()
        .filter_map(|line| {
            line.trim()
                .strip_prefix(name)?
                .trim_start()
                .strip_prefix('=')
        })
        .map(|value| value.trim().trim_matches(['"', '\'']))
        .find(|value| !value.is_empty())
}
