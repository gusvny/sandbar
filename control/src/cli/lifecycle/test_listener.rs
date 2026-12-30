use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::time::Duration;

use crate::cli::paths::Paths;
use crate::cli::procs;

pub(super) fn a_data_dir(tag: &str) -> Paths {
    let d = crate::test_dir(tag);
    let p = Paths { home: d.join("home") };
    std::fs::create_dir_all(p.run()).unwrap();
    p
}

pub(super) fn signals_reach_a_child() -> bool {
    procs::sweep_checks::signals_reach_a_child()
}

pub(super) fn unmeasured(test: &str, why: &str) {
    eprintln!("unmeasured on this host: {test}: {why}");
}

#[test]
fn listener_child() {
    let Some(port) = std::env::var_os("SANDBAR_LISTENER_CHILD") else { return };
    procs::sweep_checks::close_inherited_files();
    let port = port.to_string_lossy().parse::<u16>().expect("the parent names a port, or 0 for any");
    let listener = std::net::TcpListener::bind(("127.0.0.1", port)).expect("the child holds its port");
    let bound = listener.local_addr().expect("the address the child bound").port();
    let _ = std::io::stdout().write_all(format!("{bound}\n").as_bytes());
    let mut said = String::new();
    let _ = std::io::stdin().read_line(&mut said);
    drop(listener);
}

type Said = BufReader<std::process::ChildStdout>;

type Stdin = std::sync::Mutex<Option<std::process::ChildStdin>>;

fn a_listener_on(port: u16, works_in: Option<&Path>, names_home: Option<&Path>) -> (std::process::Child, Option<std::process::ChildStdin>, Said, u16) {
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", "cli::lifecycle::test_listener::listener_child"])
        .env("SANDBAR_LISTENER_CHILD", port.to_string())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    if let Some(dir) = works_in {
        cmd.current_dir(dir);
    }
    match names_home {
        Some(home) => {
            cmd.env("SANDBAR_HOME", home);
        }
        None => {
            cmd.env_remove("SANDBAR_HOME");
        }
    }
    let mut child = cmd.spawn().expect("the listener child starts");
    let stdin = child.stdin.take();
    let mut said = Said::new(child.stdout.take().expect("the child's stdout is piped"));
    let mut line = String::new();
    let mut held = None;
    while said.read_line(&mut line).unwrap_or(0) > 0 {
        if let Ok(port) = line.trim().parse::<u16>() {
            held = Some(port);
            break;
        }
        line.clear();
    }
    let held = held.unwrap_or_else(|| panic!("the listener child named no port it holds: {line:?}"));
    (child, stdin, said, held)
}

pub(super) struct Held {
    pub(super) child: std::process::Child,
    pub(super) stdin: Option<std::process::ChildStdin>,
    _stdout: Said,
    pub(super) port: u16,
}

impl Held {
    pub(super) fn pid(&self) -> u32 {
        self.child.id()
    }

    pub(super) fn release(&mut self) {
        let_go(&mut self.stdin);
    }

    pub(super) fn releaser(&mut self) -> Stdin {
        std::sync::Mutex::new(self.stdin.take())
    }

    pub(super) fn release_after(&mut self, later: Duration) {
        let mut stdin = self.stdin.take();
        std::thread::spawn(move || {
            std::thread::sleep(later);
            let_go(&mut stdin);
        });
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.release();
        if self.child.try_wait().ok().flatten().is_none() && signals_reach_a_child() {
            let _ = procs::stop(self.child.id(), Duration::from_secs(3));
        }
        let _ = self.child.wait();
    }
}

pub(super) struct ReapedListener {
    stdin: Option<std::process::ChildStdin>,
    _stdout: Said,
    pub(super) pid: u32,
    pub(super) port: u16,
}

impl ReapedListener {
    fn start(port: u16, works_in: Option<&Path>, names_home: Option<&Path>) -> Self {
        let (mut child, stdin, said, port) = a_listener_on(port, works_in, names_home);
        let pid = child.id();
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Self { stdin, _stdout: said, pid, port }
    }
}

impl Drop for ReapedListener {
    fn drop(&mut self) {
        let_go(&mut self.stdin);
    }
}

pub(super) fn release(stdin: &Stdin) {
    let_go(&mut stdin.lock().unwrap());
}

fn let_go(stdin: &mut Option<std::process::ChildStdin>) {
    if let Some(mut pipe) = stdin.take() {
        let _ = pipe.write_all(b"\n");
    }
}

pub(super) fn a_process_holding(dir: Option<&Path>) -> Held {
    let (child, stdin, said, port) = a_listener_on(0, dir, dir);
    Held { child, stdin, _stdout: said, port }
}

pub(super) fn a_process_on(port: u16, dir: Option<&Path>) -> Held {
    let (child, stdin, said, port) = a_listener_on(port, dir, dir);
    Held { child, stdin, _stdout: said, port }
}

pub(super) fn a_process_working_in(home: &Path) -> ReapedListener {
    ReapedListener::start(0, Some(home), None)
}

pub(super) fn lsof_names_the_holder_of_a_port_a_child_holds() -> bool {
    let child = a_process_holding(None);
    procs::listener_on(child.port).is_some()
}

pub(super) fn this_host_names_where_a_process_works() -> bool {
    let d = crate::test_dir("up-where-it-works");
    std::fs::create_dir_all(&d).unwrap();
    let child = a_process_holding(Some(&d));
    let named = procs::process_cwd(child.pid());
    let real = d.canonicalize().ok();
    drop(child);
    let _ = std::fs::remove_dir_all(&d);
    named.is_some_and(|cwd| Some(cwd) == real)
}
