//! The chat pane's pictures, taken on the host (261203-3DXC).
//!
//! `--hidden` launches the application's own window off-screen against the fake control
//! plane with the fixture session Fin on screen (a long user message mixing Chinese and
//! Latin, a reply with a failed tool group, a paragraph, code and a six-column table, more
//! paragraphs), prints the window's number, and `screencapture -l` captures that window at
//! the host's two sizes. It needs a graphics device: where an agent works there is none
//! (Metal reports none, and GPUI's renderer exits before any window opens), so the test
//! fails there with that reason and writes nothing. The reviewer or the host runs it:
//!
//!   cd ui && cargo test --locked --features ui-tests --test screenshots the_hidden_screenshots -- --ignored --nocapture
//!
//! It writes `screenshots/261203-3DXC/hidden-<W>x<H>.png` for each size below, with the
//! Copy controls drawn as `--copy-shown` draws them. The binary keeps its config in a
//! scratch directory under `target/`: the host's own is not touched.

#![cfg(feature = "ui-tests")]

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use sandbar_ui_core::fixtures::Fake;

/// The sizes of the host's two screenshots.
const SIZES: [(u32, u32); 2] = [(2433, 1723), (1440, 900)];

#[test]
#[ignore]
fn the_hidden_screenshots() {
    let fake = Fake::start();
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out_dir = manifest.join("screenshots/261203-3DXC");
    std::fs::create_dir_all(&out_dir).expect("the pictures' directory");
    let home = manifest.join("target/screenshot-home");
    std::fs::create_dir_all(&home).expect("the scratch home");
    for (w, h) in SIZES {
        let out = out_dir.join(format!("hidden-{w}x{h}.png"));
        let mut child = Command::new(env!("CARGO_BIN_EXE_sandbar-ui"))
            .args(["--api", &fake.api(), "--hidden", "--window-size", &format!("{w}x{h}"), "--copy-shown", "--project", "harbor", "--session", "s-fin"])
            .env("SANDBAR_HOME", &home)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("start sandbar-ui");
        let Some(number) = window_number(&mut child) else {
            let ended = child.try_wait().expect("the binary's state");
            let _ = child.kill();
            let _ = child.wait();
            panic!("sandbar-ui --hidden opened no window here (it {ended:?}): this host has no graphics device (Metal reports none), so the picture {out:?} is the host's to take");
        };
        // The load (projects, sessions, the transcript) and the frames after it.
        std::thread::sleep(Duration::from_secs(6));
        let captured = Command::new("screencapture").args(["-x", "-o", "-l", &number.to_string()]).arg(&out).status().expect("screencapture").success();
        let _ = child.kill();
        let _ = child.wait();
        assert!(captured && out.is_file(), "screencapture -l {number} wrote {out:?}");
        println!("{}: window {number}", out.display());
    }
}

/// The window's number, alone on the binary's first stdout line; `None` when the binary
/// ended (or stayed silent for a minute) without printing one.
fn window_number(child: &mut Child) -> Option<u32> {
    let mut stdout = child.stdout.take().expect("the binary's stdout");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(&mut stdout).read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = rx.recv_timeout(Duration::from_secs(60)).ok()?;
    line.trim().parse().ok()
}
