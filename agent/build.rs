use std::path::Path;

fn main() {
    println!("cargo:rerun-if-env-changed=SANDBAR_RELEASE_VERSION");
    println!("cargo:rerun-if-env-changed=SANDBAR_BUILD");
    let version = std::env::var("SANDBAR_RELEASE_VERSION")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| std::env::var("CARGO_PKG_VERSION").unwrap_or_default());
    let build = match std::env::var("SANDBAR_BUILD").as_deref() {
        Ok("release") => "release",
        _ => "dev",
    };
    println!("cargo:rustc-env=SANDBAR_BUILD={build}");
    println!("cargo:rustc-env=SANDBAR_GUIDE_STAMP={version} ({build})");
    if build == "dev" {
        if let Some(repo) = std::env::var_os("CARGO_MANIFEST_DIR").and_then(|d| Path::new(&d).parent().map(Path::to_path_buf)) {
            println!("cargo:rustc-env=SANDBAR_REPOSITORY={}", repo.display());
        }
    }
}
