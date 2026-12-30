//! The build kind (`dev` or `release`) is fixed when the control crate is compiled. A release
//! cut sets SANDBAR_BUILD=release for its cargo invocation; every other build is a development
//! build. The value is embedded so a running binary cannot be mistaken for the other kind.
//!
//! A development build also embeds the repository it was built from, so `sandbar ui` can find
//! `ui/target/release/sandbar-ui` without knowing the checkout. A release build must not depend
//! on that directory (the binary is installed elsewhere), so it does not embed it.
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-env-changed=SANDBAR_BUILD");
    let build = match std::env::var("SANDBAR_BUILD").as_deref() {
        Ok("release") => "release",
        _ => "dev",
    };
    println!("cargo:rustc-env=SANDBAR_BUILD={build}");
    // `sandbar release cut --version X.Y.Z` passes the version it cuts; a release binary then says X.Y.Z
    // instead of the crate's package version. Empty for a development build.
    println!("cargo:rerun-if-env-changed=SANDBAR_RELEASE_VERSION");
    let release_version = std::env::var("SANDBAR_RELEASE_VERSION").unwrap_or_default();
    println!("cargo:rustc-env=SANDBAR_RELEASE_VERSION={release_version}");
    if build == "dev" {
        if let Some(repo) = std::env::var_os("CARGO_MANIFEST_DIR").and_then(|d| Path::new(&d).parent().map(Path::to_path_buf)) {
            println!("cargo:rustc-env=SANDBAR_REPOSITORY={}", repo.display());
        }
    }
}
