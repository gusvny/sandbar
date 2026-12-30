//! The front-end follows the same build kind as the control plane: a release cut builds both
//! with SANDBAR_BUILD=release, so the release front-end reads the plain data directory while a
//! development front-end reads the -dev one.
fn main() {
    println!("cargo:rerun-if-env-changed=SANDBAR_BUILD");
    let build = match std::env::var("SANDBAR_BUILD").as_deref() {
        Ok("release") => "release",
        _ => "dev",
    };
    println!("cargo:rustc-env=SANDBAR_BUILD={build}");
}
