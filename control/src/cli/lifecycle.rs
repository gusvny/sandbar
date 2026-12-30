#![allow(unreachable_pub)]
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, bail};
use serde_json::{Value, json};

use crate::cli::args::Args;
use crate::cli::client::Api;
use crate::cli::paths::{self, Paths};
use crate::cli::release::{self, Release};
use crate::cli::procs::{self, line};

/// Where the gateway's binary is, and the repository to build it from when it is missing.
fn gateway_binary() -> anyhow::Result<(PathBuf, Option<PathBuf>)> {
    if let Some(b) = std::env::var_os("SANDBAR_GATEWAY_BIN") {
        let b = PathBuf::from(b);
        if !b.is_file() {
            bail!("SANDBAR_GATEWAY_BIN={} is not a file", b.display());
        }
        return Ok((b, None));
    }
    let exe = std::env::current_exe().context("cannot find my own path")?;
    if let Some(dir) = exe.parent() {
        let sib = dir.join("sandbar-gateway");
        if sib.is_file() {
            return Ok((sib, None));
        }
    }
    // Development layout: the crate containing `target/` is `control` inside the sandbar
    // repository, and the gateway is the sibling checkout `../sandbar-gateway` of either.
    let repo = std::env::var_os("SANDBAR_GATEWAY_REPO").map(PathBuf::from).or_else(|| {
        let mut cur = exe.parent();
        while let Some(a) = cur {
            if a.join("Cargo.toml").is_file() {
                let up = a.parent().and_then(|p| p.parent()).map(|p| p.join("sandbar-gateway"));
                return a.parent().map(|p| p.join("sandbar-gateway")).into_iter().chain(up).find(|g| g.join("Cargo.toml").is_file());
            }
            cur = a.parent();
        }
        None
    });
    let Some(repo) = repo.filter(|r| r.join("Cargo.toml").is_file()) else {
        bail!("the gateway binary (sandbar-gateway) was not found: put it next to `sandbar`, or set SANDBAR_GATEWAY_BIN or SANDBAR_GATEWAY_REPO");
    };
    let bin = repo.join("target/release/sandbar-gateway");
    Ok((bin, Some(repo)))
}

fn build_gateway(repo: &Path) -> anyhow::Result<()> {
    let cargo = which_cargo()?;
    eprintln!("[up] gateway binary missing: building it from {} ({} build --release)", repo.display(), cargo.display());
    let st = std::process::Command::new(&cargo).args(["build", "--release"]).current_dir(repo).status().with_context(|| format!("cannot run {}", cargo.display()))?;
    if !st.success() {
        bail!("cargo build --release failed in {}", repo.display());
    }
    Ok(())
}

fn which_cargo() -> anyhow::Result<PathBuf> {
    for c in [PathBuf::from("cargo"), PathBuf::from(format!("{}/.cargo/bin/cargo", std::env::var("HOME").unwrap_or_default()))] {
        if std::process::Command::new(&c).arg("--version").output().is_ok() {
            return Ok(c);
        }
    }
    bail!("cargo not found (PATH or ~/.cargo/bin)")
}

fn temporal_binary() -> anyhow::Result<PathBuf> {
    if let Some(b) = std::env::var_os("TEMPORAL_BIN") {
        let b = PathBuf::from(b);
        if !b.is_file() {
            bail!("TEMPORAL_BIN={} is not a file", b.display());
        }
        return Ok(b);
    }
    if let Ok(p) = which("temporal") {
        return Ok(p);
    }
    let t = PathBuf::from(format!("{}/.temporalio/bin/temporal", std::env::var("HOME").unwrap_or_default()));
    if t.is_file() {
        return Ok(t);
    }
    bail!("the `temporal` binary was not found: set TEMPORAL_BIN or put it on PATH (a release bundles it at ~/.temporalio/bin/temporal)")
}

fn which(name: &str) -> anyhow::Result<PathBuf> {
    for d in std::env::var("PATH").unwrap_or_default().split(':') {
        let p = Path::new(d).join(name);
        if p.is_file() {
            return Ok(p);
        }
    }
    bail!("{name} not on PATH")
}

/// Nothing that carries the provider key by name is passed to a child.
pub fn clean_env(cmd: &mut std::process::Command) {
    for k in ["DEEPSEEK_API_KEY", "SANDBAR_DEEPSEEK_API_KEY"] {
        cmd.env_remove(k);
    }
}

enum Started {
    Started(u32),
    Already(u32),
}

impl Started {
    fn pid(&self) -> u32 {
        match self {
            Started::Started(p) | Started::Already(p) => *p,
        }
    }
    fn state(&self) -> &'static str {
        match self {
            Started::Started(_) => "started",
            Started::Already(_) => "already running",
        }
    }
}

/// Refuse to start a second process on a port somebody else holds.
fn port_not_held_by_others(p: &Paths, name: &str, port: u16) -> anyhow::Result<()> {
    port_free_of_strangers(name, port, OWN_LEAVING_WAIT, |pid| procs::is_ours_pid(pid, &p.home))
}

const OWN_LEAVING_WAIT: Duration = Duration::from_secs(15);

fn port_free_of_strangers(name: &str, port: u16, wait: Duration, is_ours: impl Fn(u32) -> bool) -> anyhow::Result<()> {
    const POLL: Duration = Duration::from_millis(200);
    let Some((mut ours, cmd)) = procs::listener_on(port) else { return Ok(()) };
    if !is_ours(ours) {
        return refuse_a_stranger_unless_it_left(name, port, ours, &cmd);
    }
    let began = std::time::Instant::now();
    eprintln!("[up] {name}: port {port} is still held by pid {ours} ({cmd}), a process of this data directory that has no record and is leaving; waiting up to {} s for it to leave", wait.as_secs());
    loop {
        std::thread::sleep(POLL);
        let Some((holder, cmd)) = procs::listener_on(port) else {
            eprintln!("[up] {name}: port {port} is free again, after {} s", began.elapsed().as_secs());
            return Ok(());
        };
        if holder != ours {
            if !is_ours(holder) {
                return refuse_a_stranger_unless_it_left(name, port, holder, &cmd);
            }
            ours = holder;
        }
        if began.elapsed() >= wait {
            bail!("{name}: port {port} is still held by pid {holder} ({cmd}) after waiting {} s for it to leave; it belongs to this data directory but has no record; run `sandbar down` first; not starting a second one", wait.as_secs());
        }
    }
}

fn refuse_a_stranger_unless_it_left(name: &str, port: u16, pid: u32, cmd: &str) -> anyhow::Result<()> {
    match procs::listener_on(port) {
        None => {
            eprintln!("[up] {name}: port {port} is free again; pid {pid} ({cmd}) let it go while it was being read");
            Ok(())
        }
        Some((holder, held)) if holder == pid => Err(held_by_a_stranger(name, port, pid, &held)),
        Some((holder, held)) => Err(anyhow::anyhow!("{name}: port {port} is held by pid {holder} ({held}); pid {pid} ({cmd}) let it go while it was being read; not starting a second one")),
    }
}

fn held_by_a_stranger(name: &str, port: u16, pid: u32, cmd: &str) -> anyhow::Error {
    anyhow::anyhow!("{name}: port {port} is held by pid {pid} ({cmd}); not started by sandbar; not starting a second one")
}

fn record_or_alive(p: &Paths, name: &str) -> Option<Started> {
    let (pid, _) = procs::recorded(&p.record(name))?;
    procs::alive(pid).then(|| Started::Already(pid))
}

pub async fn up(_a: Args) -> anyhow::Result<()> {
    let p = Paths::new()?;
    Paths::refuse_shared_legacy(&p.home)?;
    if !p.gateway_config().is_file() {
        bail!("no gateway configuration at {}: run `sandbar setup` first", p.gateway_config().display());
    }
    let ports = p.try_ports()?;
    p.sync_gateway_ports(&ports)?;
    let proxy = format!("127.0.0.1:{}", ports.gateway_proxy_port);
    let admin = format!("127.0.0.1:{}", ports.gateway_admin_port);
    if let Some(warning) = low_disk_warning(&p) {
        eprintln!("{warning}");
    }
    let release = release::selected(&p)?;
    if let Some(r) = &release {
        r.verify_binary("sandbar")?;
        r.verify_binary("sandbar-gateway")?;
    }
    let api_port = ports.api_port;
    let t_port = ports.temporal_port;
    let t_ui = ports.temporal_ui_port;
    let admin_port = ports.gateway_admin_port;

    // Every port a component will need is checked BEFORE anything starts (08-fault E3: the
    // serve port was checked only after the gateway and Temporal were already up, so a
    // refusal left them running). Components already running keep their port.
    let gw_running = record_or_alive(&p, "gateway").is_some();
    let temporal_running = record_or_alive(&p, "temporal").is_some();
    let serve_running = record_or_alive(&p, "serve").is_some();
    if !gw_running {
        port_not_held_by_others(&p, "gateway", admin_port)?;
    }
    if !temporal_running {
        port_not_held_by_others(&p, "temporal", t_port)?;
        port_not_held_by_others(&p, "temporal ui", t_ui)?;
    }
    if !serve_running {
        port_not_held_by_others(&p, "serve", api_port)?;
    }

    // 1. gateway
    let gw = match record_or_alive(&p, "gateway") {
        Some(s) => s,
        None => {
            port_not_held_by_others(&p, "gateway", admin_port)?;
            let (bin, repo) = match &release {
                Some(r) => (r.verify_binary("sandbar-gateway")?, None),
                None => gateway_binary()?,
            };
            if !bin.is_file() {
                let repo = repo.as_ref().context("the gateway binary is missing")?;
                build_gateway(repo)?;
            }
            let mut cmd = std::process::Command::new(&bin);
            cmd.env("SANDBAR_HOME", &p.home).arg("serve").arg("--state-dir").arg(p.gateway_state()).arg("--config").arg(p.gateway_config());
            clean_env(&mut cmd);
            let pid = procs::spawn_detached(cmd, &p.log().join("gateway.log"), Some(&p.home))?;
            if !procs::wait_port(admin_port, true, Duration::from_secs(15)) {
                bail!("the gateway did not open {admin} within 15 s (see {})", p.log().join("gateway.log").display());
            }
            paths::write_record(&p.record("gateway"), &paths::record_for(pid, &bin.to_string_lossy(), admin_port, json!({
                "proxy": proxy,
                "identity": {"pid": pid, "state_dir": p.gateway_state()},
            })))?;
            Started::Started(pid)
        }
    };
    println!("{}", line("gateway", gw.state(), gw.pid(), json!({"proxy": format!("http://{proxy}"), "admin": format!("http://{admin}")})));

    // 2. temporal
    let temporal = match record_or_alive(&p, "temporal") {
        Some(s) => s,
        None => {
            port_not_held_by_others(&p, "temporal", t_port)?;
            let bin = match &release {
                Some(r) => {
                    let b = r.binary("temporal");
                    if !b.is_file() {
                        bail!("release-file-missing: {} (release {})", b.display(), r.version);
                    }
                    b
                }
                None => temporal_binary()?,
            };
            let mut cmd = std::process::Command::new(&bin);
            cmd.env("SANDBAR_HOME", &p.home).args(["server", "start-dev", "--ip", "127.0.0.1", "--port", &t_port.to_string(), "--ui-port", &t_ui.to_string(), "--db-filename"]).arg(p.temporal_db()).args(["--log-level", "warn"]);
            clean_env(&mut cmd);
            let pid = procs::spawn_detached(cmd, &p.log().join("temporal.log"), Some(&p.home))?;
            if !procs::wait_port(t_port, true, Duration::from_secs(40)) {
                bail!("Temporal did not open 127.0.0.1:{t_port} within 40 s (see {})", p.log().join("temporal.log").display());
            }
            paths::write_record(&p.record("temporal"), &paths::record_for(pid, &bin.to_string_lossy(), t_port, json!({"ui_port": t_ui, "db": p.temporal_db()})))?;
            Started::Started(pid)
        }
    };
    println!("{}", line("temporal", temporal.state(), temporal.pid(), json!({"address": format!("http://127.0.0.1:{t_port}"), "ui": format!("http://127.0.0.1:{t_ui}")})));

    // 3. serve (the control plane: API + Temporal worker)
    let serve = match record_or_alive(&p, "serve") {
        Some(s) => s,
        None => {
            port_not_held_by_others(&p, "serve", api_port)?;
            let program = serve_program(release.as_ref())?;
            let exe = program.exe.clone();
            let cmd = serve_command(&program, &p, t_port, api_port, &admin);
            let pid = procs::spawn_detached(cmd.take(), &p.log().join("serve.log"), Some(&p.home))?;
            let api = Api::new(api_port)?;
            let t0 = std::time::Instant::now();
            let mut ok = false;
            while t0.elapsed() < Duration::from_secs(30) {
                if let Some(s) = api.status_or_none().await {
                    if s.get("sandbar").and_then(Value::as_str).is_some() {
                        ok = true;
                        break;
                    }
                }
                if !procs::alive(pid) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            if !ok {
                let _ = procs::stop(pid, Duration::from_secs(3));
                bail!("`sandbar serve` did not answer GET /v1/status with 200 within 30 s (see {})", p.log().join("serve.log").display());
            }
            paths::write_record(&p.record("serve"), &paths::record_for(pid, &exe.to_string_lossy(), api_port, json!({
                "api_port": api_port, "temporal_address": format!("http://127.0.0.1:{t_port}"), "gateway_admin": format!("http://{admin}"),
                "release": program.release, "release_dir": program.release_dir,
            })))?;
            Started::Started(pid)
        }
    };
    println!("{}", line("serve", serve.state(), serve.pid(), json!({"api": format!("http://127.0.0.1:{api_port}/v1")})));
    prune_run_dirs(&p, RUN_DIR_KEEP)?;
    Ok(())
}

/// The program `up` starts for the control plane: the selected release's `bin/sandbar`, or
/// the executable running this command when no release is selected.
struct ServeProgram {
    exe: PathBuf,
    release: Option<String>,
    release_dir: Option<PathBuf>,
}

fn serve_program(release: Option<&Release>) -> anyhow::Result<ServeProgram> {
    match release {
        Some(r) => Ok(ServeProgram {
            exe: r.verify_binary("sandbar")?,
            release: Some(r.version.clone()),
            release_dir: Some(r.dir.clone()),
        }),
        None => Ok(ServeProgram { exe: std::env::current_exe().context("cannot find my own path")?, release: None, release_dir: None }),
    }
}

/// The command for the control plane. Kept separate so a test can run exactly what `up`
/// would run, with a fake release whose `bin/sandbar` is a script.
struct ServeCommand(std::process::Command);

impl ServeCommand {
    fn take(self) -> std::process::Command {
        self.0
    }
}

fn serve_command(program: &ServeProgram, p: &Paths, t_port: u16, api_port: u16, admin: &str) -> ServeCommand {
    let mut cmd = std::process::Command::new(&program.exe);
    cmd.arg("serve")
        .env("SANDBAR_HOME", &p.home)
        .env("TEMPORAL_ADDRESS", format!("http://127.0.0.1:{t_port}"))
        .env("SANDBAR_API_PORT", api_port.to_string())
        .env("SANDBAR_GATEWAY_ADMIN", format!("http://{admin}"))
        .env_remove("SANDBAR_RUNNER_IMAGE");
    clean_env(&mut cmd);
    ServeCommand(cmd)
}

/// How long a task's run directory is kept for diagnosis after close. The build output under
/// its worktrees is not part of that: it goes at close (see `perform_close`) and, for a task
/// that never closed, at the next prune.
pub const RUN_DIR_KEEP: Duration = Duration::from_secs(7 * 24 * 3600);

pub use crate::disk::human_bytes;

/// Remove, in every registered project's workspace, the build output under the task
/// directories of tasks that are no longer running (their row is closed, or there is no row:
/// a directory left by a run whose database is gone), whatever its age; then the task run
/// directories under `.sandbar/runs/` whose last modification is older than `keep`. Prints
/// what went and how much that was. Errors on one directory never stop the others.
pub fn prune_run_dirs(p: &Paths, keep: Duration) -> anyhow::Result<()> {
    let store = crate::store::Store::open_read_only(&p.home)?;
    // A task is running while its row is open: its worktree's `target/` is its build cache
    // and is not ours to delete. A closed task, or a directory whose task has no row at all
    // (a run whose database is gone), is not running.
    let running: std::collections::HashSet<String> = store.open_tasks()?.into_iter().map(|t| t.id).collect();
    let mut removed = 0usize;
    let mut bytes = 0u64;
    let mut targets = crate::disk::Removed::nothing();
    let mut problems = Vec::new();
    for pr in store.projects()? {
        let runs = Path::new(&pr.workspace).join(".sandbar/runs");
        if let Ok(rd) = std::fs::read_dir(&runs) {
            for e in rd.flatten() {
                let d = e.path();
                if !d.is_dir() {
                    continue;
                }
                let old = e.metadata().and_then(|m| m.modified()).map(|t| t.elapsed().unwrap_or_default() > keep).unwrap_or(false);
                let task_id = e.file_name().to_string_lossy().into_owned();
                // Build output is never kept for the seven-day window, and never for a task
                // that is only kept because it crashed: it is not diagnosis, it is 17 GB.
                if !running.contains(&task_id) {
                    let r = crate::disk::remove_target_dirs(&d);
                    targets.dirs += r.dirs;
                    targets.bytes += r.bytes;
                    targets.problems.extend(r.problems);
                }
                if !old {
                    continue;
                }
                let b = crate::disk::dir_bytes(&d);
                // A run directory older than the keep window may still hold a registered
                // worktree (a killed run). Remove it through the same per-repository lock as
                // close and open, before deleting the directory.
                if let Ok(children) = std::fs::read_dir(&d) {
                    for c in children.flatten() {
                        let wt = c.path();
                        if wt.is_dir() && wt.join(".git").is_file() {
                            if let Some(repo) = crate::activities::main_checkout_of(&wt) {
                                let _ = crate::worktrees::remove(&repo, &wt);
                            }
                        }
                    }
                }
                match std::fs::remove_dir_all(&d) {
                    Ok(_) => { removed += 1; bytes += b; }
                    Err(e2) => problems.push(format!("{}: {e2}", d.display())),
                }
            }
        }
        // Prune entries left by worktree directories that are already gone, under the same
        // lock an open or close on the repository takes.
        if let Ok(children) = std::fs::read_dir(&pr.workspace) {
            for e in children.flatten() {
                let repo = e.path();
                if repo.is_dir() && repo.join(".git").exists() {
                    let _ = crate::worktrees::prune(&repo);
                }
            }
        }
    }
    println!("run dirs     pruned {removed} older than {} days ({}); {} left", keep.as_secs() / 86400, human_bytes(bytes), problems.len());
    println!(
        "build output {}",
        if targets.dirs == 0 && targets.problems.is_empty() {
            "none under tasks that are not running".to_owned()
        } else {
            format!("removed: {}; {} left", targets.line(), targets.problems.len())
        }
    );
    for pr in problems {
        eprintln!("[up] run dir not removed: {pr}");
    }
    for pr in targets.problems {
        eprintln!("[up] build output not removed: {pr}");
    }
    Ok(())
}

pub const STOP_ORDER: [&str; 3] = ["serve", "gateway", "temporal"];

fn stop_port(ports: &paths::Ports, name: &str) -> u16 {
    match name {
        "gateway" => ports.gateway_admin_port,
        "temporal" => ports.temporal_port,
        _ => ports.api_port,
    }
}

async fn stop_stack(p: &Paths, ports: &paths::Ports, problems: &mut Vec<String>) -> Vec<String> {
    let mut stopped = Vec::new();
    for name in STOP_ORDER {
        if stop_one(p, name, stop_port(ports, name), problems).await > 0 {
            stopped.push(name.to_owned());
        }
    }
    stopped
}

/// Stop one recorded process; a port held by a process of ours without a record is stopped too.
async fn stop_one(p: &Paths, name: &str, port: u16, problems: &mut Vec<String>) -> usize {
    let mut pids: Vec<(u32, String)> = Vec::new();
    if let Some((pid, r)) = procs::recorded(&p.record(name)) {
        pids.push((pid, r.get("command").and_then(Value::as_str).unwrap_or("").to_owned()));
    }
    if let Some((pid, cmd)) = procs::listener_on(port) {
        if !pids.iter().any(|(x, _)| *x == pid) && procs::is_ours_pid(pid, &p.home) {
            pids.push((pid, cmd));
        }
    }
    let mut stopped = 0;
    for (pid, cmd) in &pids {
        if !procs::stop(*pid, Duration::from_secs(10)) {
            problems.push(format!("{name}: pid {pid} is still alive after SIGKILL"));
        } else {
            stopped += 1;
            println!("{name:<9} stopped         pid {pid}  {}", cut_cmd(cmd));
        }
    }
    if pids.is_empty() {
        println!("{name:<9} not running");
    }
    if let Some((pid, cmd)) = procs::listener_on(port) {
        if !procs::is_ours_pid(pid, &p.home) {
            problems.push(format!("{name}: port {port} is held by pid {pid} ({}) which sandbar did not start; left alone", cut_cmd(&cmd)));
        }
    }
    let _ = std::fs::remove_file(p.record(name));
    stopped
}

pub async fn down(_a: Args) -> anyhow::Result<()> {
    let p = Paths::new()?;
    let ports = p.try_ports()?;
    let api_port = ports.api_port;
    let admin_port = ports.gateway_admin_port;
    let t_port = ports.temporal_port;
    let mut problems: Vec<String> = Vec::new();

    stop_stack(&p, &ports, &mut problems).await;

    if let Err(e) = prune_run_dirs(&p, RUN_DIR_KEEP) {
        eprintln!("[down] run directories not pruned: {e}");
    }

    // Ports free.
    let t0 = std::time::Instant::now();
    loop {
        let busy = [(api_port, "serve"), (admin_port, "gateway"), (t_port, "temporal")].iter().filter(|(port, _)| procs::listener_on(*port).is_some()).map(|(port, n)| format!("{n}:{port}")).collect::<Vec<_>>();
        if busy.is_empty() {
            break;
        }
        if t0.elapsed() > Duration::from_secs(10) {
            problems.push(format!("ports still in use: {}", busy.join(", ")));
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    if problems.is_empty() {
        println!("ports free                  {api_port} {admin_port} {t_port}");
        println!("down: clean");
        Ok(())
    } else {
        println!("down: NOT clean");
        for pr in &problems {
            println!("  - {pr}");
        }
        bail!("sandbar down: {} problem(s); see above", problems.len())
    }
}

/// The warning lines `status` prints for registered projects: one for every repository whose
/// main checkout is not exactly its branch tip. Best effort and read-only; a project whose
/// workspace or git data cannot be read is skipped (the rest of status still reports).
fn main_checkout_warnings(p: &Paths) -> Vec<String> {
    let Ok(store) = crate::store::Store::open_read_only(&p.home) else { return Vec::new() };
    let Ok(projects) = store.projects() else { return Vec::new() };
    let mut out = Vec::new();
    for project in projects {
        let Ok(loaded) = crate::project::load_workspace(Path::new(&project.workspace)) else { continue };
        let ws = Path::new(&loaded.workspace);
        for repo in &loaded.project.repositories {
            let dir = ws.join(&repo.id);
            let Ok(head) = crate::project::git(&dir, &["rev-parse", "HEAD"]) else { continue };
            let Ok(tip) = crate::project::git(&dir, &["rev-parse", &format!("refs/heads/{}", repo.branch)]) else { continue };
            let status = crate::project::git(&dir, &["status", "--porcelain", "--untracked-files=no"]).unwrap_or_default();
            let behind = crate::activities::landings_behind(&dir, &repo.branch, &tip);
            if let Some(warning) = crate::activities::checkout_warning(&project.id, &repo.id, &dir, &repo.branch, &head, &tip, &status, behind) {
                out.push(warning);
            }
        }
    }
    out
}

fn declaration_warnings(p: &Paths, version: &str) -> Vec<String> {
    let Ok(store) = crate::store::Store::open_read_only(&p.home) else { return Vec::new() };
    let Ok(projects) = store.projects() else { return Vec::new() };
    let mut out = Vec::new();
    for project in projects {
        let Ok(loaded) = crate::project::load_workspace(Path::new(&project.workspace)) else { continue };
        for warning in loaded.project.unknown_warnings(version) {
            out.push(format!("warning: project {}: {warning}", project.id));
        }
    }
    out
}

/// The `sandbar status` line for the gateway's configuration file. The gateway words its
/// own state (`reloaded 12 s ago`, or `stale: <error>` while the file on disk does not load
/// and the configuration read earlier still serves); a gateway that cannot be asked says so
/// instead of pretending the configuration is current. This is information, not part of the
/// green/DOWN verdict: a stale file still leaves a working gateway, it serves the last
/// configuration that loaded.
fn gateway_config_line(state: Option<&str>) -> String {
    match state.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => format!("gateway config {s}"),
        None => "gateway config unknown (the gateway did not report it)".to_owned(),
    }
}

pub async fn status(_a: Args) -> anyhow::Result<()> {
    let p = Paths::new()?;
    let ports = p.try_ports()?;
    let api_port = ports.api_port;
    let proxy = format!("127.0.0.1:{}", ports.gateway_proxy_port);
    let admin = format!("127.0.0.1:{}", ports.gateway_admin_port);
    let mut green = true;
    let api = Api::new(api_port)?;
    let st = api.status_or_none().await;
    let (version, temporal_ok, temporal_addr, gateway_ok) = match &st {
        Some(s) => (s.get("version").or_else(|| s.get("sandbar")).and_then(Value::as_str).unwrap_or("?").to_owned(), s.pointer("/temporal/reachable").and_then(Value::as_bool).unwrap_or(false), s.pointer("/temporal/address").and_then(Value::as_str).unwrap_or("").to_owned(), s.pointer("/gateway/reachable").and_then(Value::as_bool).unwrap_or(false)),
        None => (crate::version().to_owned(), false, format!("http://127.0.0.1:{}", p.temporal_port()), false),
    };
    let serve_record = procs::recorded(&p.record("serve")).filter(|(pid, _)| procs::alive(*pid));
    let pid = |name: &str| procs::recorded(&p.record(name)).filter(|(pid, _)| procs::alive(*pid)).map(|(pid, _)| pid);
    let selected_release = release::read_current(&p)?;
    let running_release = serve_record.as_ref().and_then(|(_, r)| r.get("release").and_then(Value::as_str)).map(str::to_owned);
    println!("control plane  {}  api http://127.0.0.1:{api_port}/v1  pid {}", if st.is_some() { "up" } else { "DOWN" }, pid("serve").map(|p| p.to_string()).unwrap_or_else(|| "-".into()));
    println!("temporal       {}  {temporal_addr}  pid {}", yes(temporal_ok), pid("temporal").map(|p| p.to_string()).unwrap_or_else(|| "-".into()));
    println!("gateway        {}  proxy http://{proxy}  admin http://{admin}  pid {}", yes(gateway_ok), pid("gateway").map(|p| p.to_string()).unwrap_or_else(|| "-".into()));
    // The gateway re-reads its configuration file itself; this is its verdict, not a guess
    // made here from the file's mtime.
    let gateway_config = crate::gateway::Gateway::new(&format!("http://{admin}")).identity().await.ok().and_then(|i| i.config);
    println!("{}", gateway_config_line(gateway_config.as_deref()));
    if let Some(ui_pid) = pid("ui") {
        let command = procs::recorded(&p.record("ui")).and_then(|(_, r)| r.get("command").and_then(Value::as_str).map(str::to_owned)).unwrap_or_default();
        println!("{}", procs::line("front-end", "running", ui_pid, json!({"command": command})));
    }
    let running_release_version = running_release.clone().unwrap_or_else(|| version.clone());
    println!("release        selected {}  running {}", selected_release.as_deref().unwrap_or("none"), running_release_version);
    let differs = match (&selected_release, &running_release) {
        (Some(s), Some(r)) => s != r,
        (Some(_), None) | (None, Some(_)) => true,
        (None, None) => false,
    };
    if differs {
        let selected = selected_release.as_deref().unwrap_or("none");
        println!("release {selected} is selected but {running_release_version} is running; run sandbar down and then sandbar up to switch");
    }
    println!("sandbar        {version}");
    println!("build          {}", paths::BUILD);
    println!("data directory {}", p.home.display());
    // The disk sandbar's tasks fill: the room left on the volume that holds the registered
    // projects' `.sandbar/runs` (their worktrees and their build output), and how much the
    // runs take today. Below the floor the status line says so (see `disk::status_line`).
    let free = crate::disk::free_bytes(&data_disk(&p));
    println!("disk           {}", crate::disk::disk_line(free, runs_bytes(&p)));
    // The load average and the hottest process that belongs to a task's directories: a
    // leftover `yes` from a closed task is visible here in one line (261205).
    let task_scopes = crate::store::Store::open_read_only(&p.home).ok().map(|s| procs::task_scopes_for(&s)).unwrap_or_default();
    let top = procs::top_process_of(&task_scopes);
    println!("{}", procs::load_line(procs::load_average(), top.as_ref()));
    if let Some(memory) = st.as_ref().and_then(|s| s.get("memory")).filter(|m| m.is_object()) {
        println!("{}", crate::memory::line(memory));
    }
    println!(
        "ports          api_port {}  gateway_proxy_port {}  gateway_admin_port {}  temporal_port {}  temporal_ui_port {}",
        ports.api_port, ports.gateway_proxy_port, ports.gateway_admin_port, ports.temporal_port, ports.temporal_ui_port
    );
    // A checkout left behind by a landing is a warning, not (yet) a red status: the person
    // reads it here and repairs it with the command the warning prints.
    for warning in main_checkout_warnings(&p) {
        println!("{warning}");
    }
    for warning in declaration_warnings(&p, &version) {
        println!("{warning}");
    }
    green &= st.is_some() && temporal_ok && gateway_ok;
    // A low data disk is said in the status line; it does not turn a green plane red (the
    // plane is working), and the sentence is on the line a person reads anyway.
    println!("{}", crate::disk::status_line(green, free));
    if !green {
        std::process::exit(1);
    }
    Ok(())
}

/// The warning printed before an agent round starts while the data disk is below the floor,
/// or `None` while there is room. `up` (which resumes the tasks that were running) and
/// `task new` (which starts one) print it; nothing is refused, the person may free the disk
/// in another window.
pub fn low_disk_warning(p: &Paths) -> Option<String> {
    crate::disk::free_bytes(&data_disk(p))
        .and_then(crate::disk::low_space_note)
        .map(|note| format!("warning: {note}; an agent round's build output may not fit"))
}

/// The volume sandbar's tasks fill: the first registered project's workspace, whose
/// `.sandbar/runs` holds the worktrees and their build output; the data directory when no
/// project is registered or the database cannot be read.
pub fn data_disk(p: &Paths) -> PathBuf {
    let workspace = crate::store::Store::open_read_only(&p.home).ok().and_then(|s| s.projects().ok()).and_then(|ps| ps.first().map(|pr| PathBuf::from(&pr.workspace)));
    workspace.unwrap_or_else(|| p.home.clone())
}

/// The bytes the registered projects' `.sandbar/runs` hold; `None` when the database or a
/// workspace cannot be read.
fn runs_bytes(p: &Paths) -> Option<u64> {
    let store = crate::store::Store::open_read_only(&p.home).ok()?;
    let projects = store.projects().ok()?;
    Some(projects.iter().map(|pr| crate::disk::dir_bytes(&Path::new(&pr.workspace).join(".sandbar/runs"))).sum())
}

fn yes(b: bool) -> &'static str {
    if b {
        "reachable"
    } else {
        "DOWN     "
    }
}

pub fn cut_cmd(cmd: &str) -> String {
    let s: String = cmd.chars().take(90).collect();
    if cmd.chars().count() > 90 {
        format!("{s}…")
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::test_listener::{
        a_data_dir, a_process_holding, a_process_working_in, lsof_names_the_holder_of_a_port_a_child_holds, signals_reach_a_child, this_host_names_where_a_process_works, unmeasured,
    };
    use super::*;
    use serde_json::json;

    fn a_recorded_process(p: &Paths, name: &str, script: &str) -> u32 {
        let mut child = std::process::Command::new("sh").args(["-c", script]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
        let pid = child.id();
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        paths::write_record(&p.record(name), &paths::record_for(pid, &format!("/bin/sh-{name}"), 1, json!({}))).unwrap();
        pid
    }

    fn test_ports() -> paths::Ports {
        paths::Ports { api_port: 1, gateway_proxy_port: 2, gateway_admin_port: 3, temporal_port: 4, temporal_ui_port: 5 }
    }

    #[tokio::test]
    async fn the_stop_takes_the_worker_before_the_gateway_and_the_temporal_server() {
        if !signals_reach_a_child() {
            eprintln!("this environment refuses to signal a process (it runs under a sandbox); skipping the stop order test");
            return;
        }
        let p = a_data_dir("down-stop-order");
        let kids: Vec<(&str, u32)> = STOP_ORDER.iter().map(|name| (*name, a_recorded_process(&p, name, "sleep 60"))).collect();
        let mut problems = Vec::new();
        let stopped = stop_stack(&p, &test_ports(), &mut problems).await;
        assert_eq!(stopped, vec!["serve", "gateway", "temporal"], "the worker first: it is what owns the rounds");
        assert!(problems.is_empty(), "{problems:?}");
        for (name, pid) in kids {
            assert!(!procs::alive(pid), "{name} (pid {pid}) was not signalled");
            assert!(!p.record(name).exists(), "{name} keeps its record, so the next up cannot start");
        }
    }

    #[tokio::test]
    async fn the_worker_gets_the_gentle_signal_so_its_own_shutdown_runs() {
        if !signals_reach_a_child() {
            eprintln!("this environment refuses to signal a process (it runs under a sandbox); skipping the gentle shutdown test");
            return;
        }
        let p = a_data_dir("down-sigterm");
        let saw = p.home.join("sigterm");
        let ready = p.home.join("trap-installed");
        let script = format!("trap 'echo term > {}; exit 0' TERM; echo ok > {}; while :; do sleep 0.05; done", saw.display(), ready.display());
        let pid = a_recorded_process(&p, "serve", &script);
        let t0 = std::time::Instant::now();
        while !ready.is_file() {
            assert!(t0.elapsed() < Duration::from_secs(10), "the test's shell never installed its TERM trap");
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut problems = Vec::new();
        assert_eq!(stop_stack(&p, &test_ports(), &mut problems).await, vec!["serve"]);
        assert!(saw.is_file(), "down sent SIGTERM, so serve's own stop (its turns aborted) ran before it went");
        assert!(!procs::alive(pid), "the worker is gone");
    }

    #[tokio::test]
    async fn down_stops_an_unrecorded_listener_that_is_ours_by_where_it_works_alone() {
        const TEST: &str = "cli::lifecycle::tests::down_stops_an_unrecorded_listener_that_is_ours_by_where_it_works_alone";
        if !lsof_names_the_holder_of_a_port_a_child_holds() {
            unmeasured(TEST, "this host's lsof names no holder of a port a child holds, so whom down would stop cannot be measured here");
            return;
        }
        if !this_host_names_where_a_process_works() {
            unmeasured(TEST, "this host names no working directory of a process, the one sign this listener carries");
            return;
        }
        let p = a_data_dir("down-unrecorded");
        let ours = a_process_working_in(&p.home);
        let port = ours.port;
        let stranger = a_process_holding(None);
        let other_port = stranger.port;
        assert!(procs::is_ours_pid(ours.pid, &p.home), "where it works is the one sign the listener carries");
        let mut problems = Vec::new();
        let stopped = stop_one(&p, "serve", port, &mut problems).await;
        if signals_reach_a_child() {
            assert_eq!(stopped, 1, "the listener with no record is stopped as this data directory's own: {problems:?}");
            assert!(problems.is_empty(), "{problems:?}");
            assert!(!procs::alive(ours.pid), "the listener is gone");
        } else {
            assert_eq!(stopped, 0);
            assert_eq!(
                problems,
                vec![format!("serve: pid {} is still alive after SIGKILL", ours.pid)],
                "down chose the listener for a stop, which this host refuses to deliver; it did not leave the port alone as a stranger's"
            );
        }
        assert!(!p.record("serve").exists(), "nothing is left for the next up to read");
        let mut problems = Vec::new();
        assert_eq!(stop_one(&p, "serve", other_port, &mut problems).await, 0, "a stranger is not stopped: {problems:?}");
        let said = format!("serve: port {other_port} is held by pid {} (", stranger.pid());
        assert!(problems.len() == 1 && problems[0].starts_with(&said) && problems[0].ends_with("which sandbar did not start; left alone"), "{problems:?}");
        assert!(procs::listener_on(other_port).is_some(), "the stranger keeps its port");
        drop((ours, stranger));
        let _ = std::fs::remove_dir_all(p.home.parent().unwrap());
    }

    #[tokio::test]
    async fn a_stack_that_is_not_running_stops_nothing_and_says_so() {
        let p = a_data_dir("down-idle");
        let mut problems = Vec::new();
        assert!(stop_stack(&p, &test_ports(), &mut problems).await.is_empty());
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn the_gateway_config_state_is_shown_as_the_gateway_words_it() {
        assert_eq!(gateway_config_line(Some("reloaded 12 s ago")), "gateway config reloaded 12 s ago");
        assert_eq!(
            gateway_config_line(Some("stale: cannot parse gateway.toml: expected `]`")),
            "gateway config stale: cannot parse gateway.toml: expected `]`"
        );
        assert_eq!(gateway_config_line(Some("  ")), "gateway config unknown (the gateway did not report it)");
        assert_eq!(gateway_config_line(None), "gateway config unknown (the gateway did not report it)");
    }

    #[test]
    fn old_run_dirs_go_and_fresh_ones_stay() {
        let d = crate::test_dir("prune-test");
        let ws = d.join("ws");
        let runs = ws.join(".sandbar/runs");
        std::fs::create_dir_all(runs.join("old-task/run")).unwrap();
        std::fs::create_dir_all(runs.join("old-task/app")).unwrap();
        std::fs::create_dir_all(runs.join("fresh-task/run")).unwrap();
        std::fs::write(runs.join("old-task/run/x.log"), "x".repeat(3000)).unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(8 * 24 * 3600);
        for p in [runs.join("old-task"), runs.join("old-task/run"), runs.join("old-task/run/x.log"), runs.join("old-task/app")] {
            let f = std::fs::File::options().write(true).open(&p).or_else(|_| std::fs::File::open(&p)).unwrap();
            f.set_times(std::fs::FileTimes::new().set_modified(old)).unwrap();
        }
        let home = d.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let store = crate::store::Store::open(&home).unwrap();
        store.upsert_project("p", &ws.to_string_lossy()).unwrap();
        prune_run_dirs(&Paths { home }, Duration::from_secs(7 * 24 * 3600)).unwrap();
        assert!(!runs.join("old-task").exists(), "the old run dir is gone");
        assert!(runs.join("fresh-task/run").is_dir(), "a fresh run dir stays");
        assert_eq!(human_bytes(3000), "2.9 KiB");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_target_under_a_task_that_is_not_running_goes_at_any_age() {
        let d = crate::test_dir("prune-targets");
        let ws = d.join("ws");
        let runs = ws.join(".sandbar/runs");
        // A closed task, fresh (well inside the keep window): its run directory stays, its
        // build output does not.
        std::fs::create_dir_all(runs.join("261203-clsd/261203-clsd-app/target/debug")).unwrap();
        std::fs::write(runs.join("261203-clsd/261203-clsd-app/target/debug/x"), "x".repeat(4000)).unwrap();
        std::fs::create_dir_all(runs.join("261203-clsd/261203-clsd-app/ui/target")).unwrap();
        std::fs::write(runs.join("261203-clsd/261203-clsd-app/ui/Cargo.toml"), "[package]\n").unwrap();
        std::fs::write(runs.join("261203-clsd/261203-clsd-app/ui/target/y"), "y".repeat(1000)).unwrap();
        std::fs::write(runs.join("261203-clsd/261203-clsd-app/src.rs"), "src").unwrap();
        // A task that is still running keeps its build cache.
        std::fs::create_dir_all(runs.join("261203-opnn/261203-opnn-app/target")).unwrap();
        std::fs::write(runs.join("261203-opnn/261203-opnn-app/target/x"), "x".repeat(2000)).unwrap();
        // A directory whose task has no row at all is not running either.
        std::fs::create_dir_all(runs.join("261203-gone/261203-gone-app/target")).unwrap();
        std::fs::write(runs.join("261203-gone/261203-gone-app/target/x"), "x".repeat(500)).unwrap();
        let home = d.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let store = crate::store::Store::open(&home).unwrap();
        store.upsert_project("p", &ws.to_string_lossy()).unwrap();
        let task = |id: &str, close: Option<&str>| crate::store::TaskRow {
            id: id.into(), project: "p".into(), created_by: "host".into(), owner: None, created_at: crate::store::now(),
            tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
            workflow: "quickdev".into(), workflow_id: None, worktrees: json!([]), rounds: 0,
            close_state: close.map(str::to_owned), modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        };
        store.insert_task(&task("261203-clsd", Some("completed"))).unwrap();
        store.insert_task(&task("261203-opnn", None)).unwrap();
        prune_run_dirs(&Paths { home }, Duration::from_secs(7 * 24 * 3600)).unwrap();
        assert!(!runs.join("261203-clsd/261203-clsd-app/target").exists(), "a closed task's build output goes at once, whatever its age");
        assert!(!runs.join("261203-clsd/261203-clsd-app/ui/target").exists(), "a member's nested target goes too");
        assert!(runs.join("261203-clsd/261203-clsd-app/src.rs").is_file(), "the checkout stays: only the build output goes");
        assert!(runs.join("261203-clsd").is_dir(), "the run directory stays for diagnosis");
        assert!(runs.join("261203-opnn/261203-opnn-app/target/x").is_file(), "a running task keeps its build cache");
        assert!(!runs.join("261203-gone/261203-gone-app/target").exists(), "a directory with no task row is not running");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn up_picks_the_selected_releases_sandbar_binary() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = crate::test_dir("release-up-test");
        let p = Paths { home: d.join("home") };
        let rel = release::release_dir(&p, "1.2.3");
        std::fs::create_dir_all(rel.join("bin")).unwrap();
        let marker = d.join("marker");
        let script = format!("#!/bin/sh\nprintf picked > '{}'\n", marker.display());
        let bin = rel.join("bin/sandbar");
        std::fs::write(&bin, script).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut manifest = release::Manifest::new("1.2.3", "sandbar-commit", "gateway-commit", "now");
        manifest.hash_files(&rel).unwrap();
        release::write_manifest(&rel, &manifest).unwrap();
        release::write_current(&p, "1.2.3").unwrap();

        let selected = release::selected(&p).unwrap().expect("a release is selected");
        let program = serve_program(Some(&selected)).unwrap();
        assert_eq!(program.exe, bin, "up uses the release's bin/sandbar");
        let mut cmd = serve_command(&program, &p, 7234, 8790, "127.0.0.1:8794").take();
        let runner_image_of = |cmd: &std::process::Command| cmd.get_envs().find(|(k, _)| *k == "SANDBAR_RUNNER_IMAGE").map(|(_, v)| v.is_some());
        assert_eq!(runner_image_of(&cmd), Some(false), "a release whose manifest names no image: serve is started with SANDBAR_RUNNER_IMAGE removed, never set");
        let status = cmd.status().unwrap();
        assert!(status.success());
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "picked");

        let mut carried = serde_json::to_value(&manifest).unwrap();
        carried["runner_image_tag"] = serde_json::json!("sandbar-runner:old");
        std::fs::write(rel.join(release::MANIFEST), serde_json::to_vec_pretty(&carried).unwrap()).unwrap();
        let selected = release::selected(&p).unwrap().expect("a release is selected");
        assert_eq!(selected.manifest.runner_image_tag.as_deref(), Some("sandbar-runner:old"), "a release that still names its image keeps it");
        let program = serve_program(Some(&selected)).unwrap();
        assert_eq!(program.exe, bin, "up uses the older release's bin/sandbar as it is");
        let cmd = serve_command(&program, &p, 7234, 8790, "127.0.0.1:8794").take();
        assert_eq!(runner_image_of(&cmd), Some(false), "a release that still names its image: serve is started with SANDBAR_RUNNER_IMAGE removed all the same; there is no container step to hand it to");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn up_starts_serve_with_the_stack_s_ports_and_no_runner_image() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = crate::test_dir("up-serve-env");
        std::fs::create_dir_all(&d).unwrap();
        let marker = d.join("marker");
        let exe = d.join("sandbar");
        std::fs::write(&exe, format!("#!/bin/sh\nprintf '%s|%s|%s|%s|%s' \"$SANDBAR_HOME\" \"$TEMPORAL_ADDRESS\" \"$SANDBAR_API_PORT\" \"$SANDBAR_GATEWAY_ADMIN\" \"${{SANDBAR_RUNNER_IMAGE:-none}}\" > '{}'\n", marker.display())).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let p = Paths { home: d.join("home") };
        let program = ServeProgram { exe, release: None, release_dir: None };
        let status = serve_command(&program, &p, 7234, 8790, "127.0.0.1:8794").take().status().unwrap();
        assert!(status.success(), "the control plane's command runs");
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), format!("{}|http://127.0.0.1:7234|8790|http://127.0.0.1:8794|none", p.home.display()), "serve gets the data directory and the stack's ports, and names no runner image");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn status_warns_when_a_project_file_names_a_built_in_this_control_plane_does_not_know() {
        let d = crate::test_dir("status-declaration");
        let p = Paths { home: d.join("home") };
        let ws = d.join("ws");
        let repo = ws.join("app");
        std::fs::create_dir_all(repo.join("roles")).unwrap();
        let g = |a: &[&str]| crate::project::git(&repo, a).unwrap();
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("sandbar.project"), "version = 1\nname = \"demo\"\n[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[workflows.quickdev]\ndefinition = \"builtin.release-check\"\n[[verifications]]\nid = \"x-check\"\ntool = \"builtin.not-there\"\nrepo = \"*\"\n").unwrap();
        std::fs::write(repo.join("roles/developer.md"), "prompt\n").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]);
        std::os::unix::fs::symlink("app/sandbar.project", ws.join("sandbar.project")).unwrap();
        let store = crate::store::Store::open(&p.home).unwrap();
        store.upsert_project("demo", &ws.to_string_lossy()).unwrap();
        assert_eq!(declaration_warnings(&p, "0.3.17"), vec![
            "warning: project demo: workflow quickdev: not known to this control plane (0.3.17); needs a newer release".to_owned(),
            "warning: project demo: verification x-check: not known to this control plane (0.3.17); needs a newer release".to_owned(),
        ]);
        let _ = std::fs::remove_dir_all(d);
    }
}

#[cfg(test)]
mod test_listener;

#[cfg(test)]
mod wait_tests;
