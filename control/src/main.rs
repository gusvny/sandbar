//! `sandbar`: one program. `sandbar serve` is the control plane in one process (started by
//! `sandbar up`; see the `cli` modules for the other commands).
//!
//!   HTTP API on the build's data-directory port (default 8790), `/v1`
//!   Temporal worker on the queue `sandbar` (workflows `quickdev` and `land-only` + activities)
//!   reconciliation at start and every 30 seconds
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context as _;
#[allow(unused_imports)]
use anyhow::Context as _;
use async_trait::async_trait;
use sandbar_ctl::activities::Acts;
use sandbar_ctl::api::{self, ApiState};
use sandbar_ctl::events::EventLog;
use sandbar_ctl::gateway::Gateway;
use sandbar_ctl::store::Store;
use sandbar_ctl::{LandOnly, Merge, QUEUE, Quickdev};
use temporalio_client::{Client, ClientOptions, Connection, ConnectionOptions};
use temporalio_common::worker::WorkerDeploymentOptions;
use temporalio_sdk::{Runtime, Worker, WorkerOptions};
use url::Url;

fn addr() -> String {
    std::env::var("TEMPORAL_ADDRESS").unwrap_or_else(|_| "http://127.0.0.1:7234".into())
}

fn home() -> PathBuf {
    sandbar_ctl::cli::paths::Paths::detect()
}

async fn connect() -> anyhow::Result<Client> {
    let conn = Connection::connect(ConnectionOptions::new(Url::parse(&addr())?).build()).await?;
    let namespace = std::env::var("TEMPORAL_NAMESPACE").unwrap_or_else(|_| "default".into());
    Ok(Client::new(conn, ClientOptions::new(namespace).build())?)
}

/// Revoke every gateway token whose task is not open in our database. The gateway's
/// database can outlive ours (08-fault D2: after the control-plane database was deleted,
/// an old token stayed valid until its TTL); this runs at serve start and in the 30-second
/// reconciliation.
async fn revoke_orphan_tokens(gw: &Gateway, store: &Store, last_foreign: &mut Option<std::collections::BTreeSet<String>>) {
    match gw.revoke_unknown_tokens(store).await {
        Ok(s) => {
            if !s.revoked.is_empty() {
                eprintln!("[reconcile] revoked {} gateway token(s) whose task is not open or expired: {}", s.revoked.len(), s.revoked.join(", "));
            }
            if !s.refused.is_empty() {
                eprintln!("[reconcile] the gateway refused {} expired token(s) that belong to another control plane", s.refused.len());
            }
            let foreign: std::collections::BTreeSet<String> = s.foreign.iter().cloned().collect();
            if last_foreign.as_ref() != Some(&foreign) {
                if foreign.is_empty() {
                    eprintln!("[reconcile] no gateway token is left alone that this control plane did not issue");
                } else {
                    eprintln!("[reconcile] left {} gateway token(s) alone that this control plane did not issue: {}", foreign.len(), foreign.iter().cloned().collect::<Vec<_>>().join(", "));
                }
            }
            *last_foreign = Some(foreign);
        }
        Err(e) => eprintln!("[reconcile] token reconciliation: {e}"),
    }
}

/// Stop every process that belongs to a task which is closed or no longer running, and put
/// what was stopped in the reconcile log. Runs at serve start and hourly: the close sweep
/// handles the task being closed, this reaches a task whose close already happened, or a
/// process whose task row and workflow are both gone.
async fn process_reconcile(c2: &sandbar_ctl::activities::Ctx) {
    let stopped = sandbar_ctl::cli::procs::stop_stale_task_processes(&c2.store, Duration::from_secs(2));
    if stopped.is_empty() {
        return;
    }
    eprintln!("[reconcile] stopped {} process(es) left by closed or gone tasks", stopped.len());
    for rec in stopped {
        eprintln!(
            "[reconcile] stopped pid {} {} (task {}, via {} at {})",
            rec["pid"].as_u64().unwrap_or(0),
            rec["command"].as_str().unwrap_or(""),
            rec["task"].as_str().unwrap_or(""),
            rec["via"].as_str().unwrap_or(""),
            rec["matched"].as_str().unwrap_or("")
        );
    }
}

#[tokio::main]
async fn main() {
    sandbar_ctl::limits::raise_open_files_limit();
    sandbar_ctl::memory::mark_start();
    if let Err(e) = run().await {
        eprintln!("sandbar: {e:#}");
        std::process::exit(1);
    }
}

async fn run() -> anyhow::Result<()> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let (cmd, rest) = match argv.first().map(String::as_str) {
        Some(c) => (c.to_owned(), &argv[1..]),
        None => anyhow::bail!("no command\n\n{}", sandbar_ctl::cli::args::USAGE),
    };
    match cmd.as_str() {
        "serve" => serve().await,
        "setup" => sandbar_ctl::cli::setup::run(sandbar_ctl::cli::args::Args::parse(rest)?).await,
        "up" => sandbar_ctl::cli::lifecycle::up(sandbar_ctl::cli::args::Args::parse(rest)?).await,
        "down" => sandbar_ctl::cli::lifecycle::down(sandbar_ctl::cli::args::Args::parse(rest)?).await,
        "status" => sandbar_ctl::cli::lifecycle::status(sandbar_ctl::cli::args::Args::parse(rest)?).await,
        "doctor" => sandbar_ctl::cli::doctor::run(sandbar_ctl::cli::args::Args::parse(rest)?).await,
        "check" => sandbar_ctl::cli::check::run(sandbar_ctl::cli::args::Args::parse(rest)?).await,
        "ui" => sandbar_ctl::cli::ui::run(rest),
        "migrate-dev" => sandbar_ctl::cli::migrate::run(sandbar_ctl::cli::args::Args::parse(rest)?),
        "history" => match rest.first().map(String::as_str) {
            Some("backfill") => sandbar_ctl::cli::history::backfill(sandbar_ctl::cli::args::Args::parse(&rest[1..])?),
            _ => anyhow::bail!("usage: sandbar history backfill <project> [--dry-run]"),
        },
        "project" => {
            let api = sandbar_ctl::cli::client::Api::new(sandbar_ctl::cli::paths::Paths::new()?.api_port())?;
            match rest.first().map(String::as_str) {
                Some("add") => sandbar_ctl::cli::project::add(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("list") => sandbar_ctl::cli::project::list(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("show") => sandbar_ctl::cli::project::show(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("remove") => sandbar_ctl::cli::project::remove(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                _ => anyhow::bail!("usage: sandbar project add <workspace> | list | show <id> | remove <id> [--force]"),
            }
        }
        "task" => {
            let api = sandbar_ctl::cli::client::Api::new(sandbar_ctl::cli::paths::Paths::new()?.api_port())?;
            match rest.first().map(String::as_str) {
                Some("new") => sandbar_ctl::cli::task::new(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("list") => sandbar_ctl::cli::task::list(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("show") => sandbar_ctl::cli::task::show(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("stop") => sandbar_ctl::cli::task::stop(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("cancel") => sandbar_ctl::cli::task::cancel(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("approve") => sandbar_ctl::cli::task::approve(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("continue") => sandbar_ctl::cli::task::continue_task(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("reject") => sandbar_ctl::cli::task::reject(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("note") => sandbar_ctl::cli::task::note(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("reopen") => sandbar_ctl::cli::task::reopen(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("front") => sandbar_ctl::cli::task::front(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("assign") => sandbar_ctl::cli::task::assign(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("set-jira") => sandbar_ctl::cli::task::set_jira(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("diff") => sandbar_ctl::cli::task::diff(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("keep") => sandbar_ctl::cli::task::keep(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("wait") => sandbar_ctl::cli::task::wait(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                _ => anyhow::bail!("usage: sandbar task new|list|show|approve|continue|reject|reopen|front|assign|diff|stop|cancel|keep|wait|note|set-jira"),
            }
        }
        "bot" => {
            let api = sandbar_ctl::cli::client::Api::new(sandbar_ctl::cli::paths::Paths::new()?.api_port())?;
            match rest.first().map(String::as_str) {
                Some("new") => sandbar_ctl::cli::bot::new(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("list") => sandbar_ctl::cli::bot::list(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("show") => sandbar_ctl::cli::bot::show(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("goal") => sandbar_ctl::cli::bot::goal(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("set-delivery") => sandbar_ctl::cli::bot::set_delivery(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                _ => anyhow::bail!("usage: sandbar bot new --project <id> [--role <role>] [--model <id>] --name <name> [--goal \"…\"] [--watch <name>] | list [--project <id>] | show <name> [--project <id>] | goal <name> [--project <id>] [--by <actor>] \"<text>\" | --clear | set-delivery <name> <off|task-pr|merge-pr>"),
            }
        }
        "merge" => {
            let api = sandbar_ctl::cli::client::Api::new(sandbar_ctl::cli::paths::Paths::new()?.api_port())?;
            match rest.first().map(String::as_str) {
                Some("new") => sandbar_ctl::cli::merge::new(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("list") => sandbar_ctl::cli::merge::list(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("show") => sandbar_ctl::cli::merge::show(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                _ => anyhow::bail!("usage: sandbar merge new --project <id> --owner <bot> [--title <t>] [--jira <key>] [--as <actor>] | list [--project <id>] | show <id>"),
            }
        }
        "session" => {
            let api = sandbar_ctl::cli::client::Api::new(sandbar_ctl::cli::paths::Paths::new()?.api_port())?;
            match rest.first().map(String::as_str) {
                Some("new") => sandbar_ctl::cli::session::new(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("say") => sandbar_ctl::cli::session::say(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("model") => sandbar_ctl::cli::session::model(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("rename") => sandbar_ctl::cli::session::rename(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("stop") => sandbar_ctl::cli::session::stop(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("list") => sandbar_ctl::cli::session::list(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("show") => sandbar_ctl::cli::session::show(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                Some("end") => sandbar_ctl::cli::session::end(sandbar_ctl::cli::args::Args::parse(&rest[1..])?, &api).await,
                _ => anyhow::bail!("usage: sandbar session new --project <id> --role <role> [--model <id>] [--title <name>] | say <id> \"<text>\" | model <id> [<new-model>] | rename <id> \"<title>\" | stop <id> | list [--project <id>] | show <id> | end <id>"),
            }
        }
        "guide" => sandbar_ctl::cli::guide::run(rest),
        "request" => sandbar_ctl::cli::request::run(sandbar_ctl::cli::args::Args::parse(rest)?).await,
        "events" => {
            let api = sandbar_ctl::cli::client::Api::new(sandbar_ctl::cli::paths::Paths::new()?.api_port())?;
            sandbar_ctl::cli::events::run(sandbar_ctl::cli::args::Args::parse(rest)?, &api).await
        }
        "release" => match rest.first().map(String::as_str) {
            Some("cut") => sandbar_ctl::cli::release::cut(&sandbar_ctl::cli::args::Args::parse(&rest[1..])?),
            Some("install") => sandbar_ctl::cli::release::install(&sandbar_ctl::cli::args::Args::parse(&rest[1..])?),
            Some("use") => sandbar_ctl::cli::release::use_release(&sandbar_ctl::cli::args::Args::parse(&rest[1..])?),
            Some("list") => sandbar_ctl::cli::release::list(&sandbar_ctl::cli::args::Args::parse(&rest[1..])?),
            Some("notes") => sandbar_ctl::cli::release::notes(&sandbar_ctl::cli::args::Args::parse(&rest[1..])?),
            Some("shortcut") => sandbar_ctl::cli::release::shortcut(&sandbar_ctl::cli::args::Args::parse(&rest[1..])?),
            Some("sign-identity") => sandbar_ctl::cli::release::sign_identity(&sandbar_ctl::cli::args::Args::parse(&rest[1..])?),
            _ => anyhow::bail!("usage: sandbar release cut --version X.Y.Z [--gateway-repo <dir>] [--gate] | install <dir> | use <version> | list | notes <version> | shortcut [--open] | sign-identity"),
        },
        "shortcut" => sandbar_ctl::cli::release::shortcut(&sandbar_ctl::cli::args::Args::parse(rest)?),
        "help" | "--help" | "-h" => {
            print!("{}", sandbar_ctl::cli::args::USAGE);
            Ok(())
        }
        "--version" | "version" => {
            println!("sandbar {}", sandbar_ctl::version());
            Ok(())
        }
        other => anyhow::bail!("unknown command {other:?}\n\n{}", sandbar_ctl::cli::args::USAGE),
    }
}

/// The control plane process (what `sandbar up` starts).
async fn serve() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() > 1 {
        anyhow::bail!("usage: sandbar serve   (environment: SANDBAR_HOME, TEMPORAL_ADDRESS, SANDBAR_API_PORT, SANDBAR_GATEWAY_ADMIN, SANDBAR_GATEWAY_PROXY)");
    }
    // When this process started. An activity row that began before it belongs to a serve
    // process that is gone (see `reconcile_interrupted_rounds`).
    let started_at = sandbar_ctl::store::now();
    // Panics inside activities surface as a bare "Activity task failed"; print where they happen.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        eprintln!("[panic] {info}");
        default_hook(info);
    }));
    let home = home();
    let paths = sandbar_ctl::cli::paths::Paths { home: home.clone() };
    let ports = paths.try_ports()?;
    let store = Store::open(&home)?;
    match sandbar_ctl::sessions::migrate_legacy_sessions(&store, &home).await {
        Ok(0) => {}
        Ok(n) => eprintln!("[serve] migrated {n} old chat session(s) into transcript files"),
        Err(e) => eprintln!("[serve] old session migration: {e:#}"),
    }
    // A transcript writer (and its lock) belongs to the serve process. After a crash or an
    // ordinary restart, every lock sidecar under sessions is a leftover: clear them before
    // any turn or task round opens a transcript.
    let stale_locks = sandbar_ctl::sessions::clear_transcript_locks(&home);
    if stale_locks > 0 {
        eprintln!("[serve] removed {stale_locks} stale transcript lock file(s) from a previous process");
    }
    // A steer the previous process never delivered (it was killed mid-turn) is an ordinary
    // queued message now: the turn that would have written that cannot end any more, so this
    // pass writes it. Without it the session view keeps saying "Steering…" for ever.
    let leftover_steers = sandbar_ctl::sessions::queue_leftover_steers(&home).await;
    if leftover_steers > 0 {
        eprintln!("[serve] queued {leftover_steers} steered message(s) a killed turn never delivered");
    }
    // A job the previous process watched outlives it only as its table row and its output
    // file: a row whose process is gone is finished and its exit queued for the session's
    // next turn; a process that survived the restart is watched until it ends.
    let jobs = sandbar_ctl::sessions::recover_jobs(&home).await;
    if jobs.finished > 0 || jobs.watching > 0 {
        eprintln!("[serve] settled {} job row(s) a restart found ({} still running, watched)", jobs.finished, jobs.watching);
    }
    let events = EventLog::new();
    let gateway_admin = std::env::var("SANDBAR_GATEWAY_ADMIN").unwrap_or_else(|_| format!("http://127.0.0.1:{}", ports.gateway_admin_port));
    // The control plane calls the gateway's proxy on this host (for the model catalogue);
    let gateway = Gateway::with_proxy(&gateway_admin, &format!("http://127.0.0.1:{}", ports.gateway_proxy_port)).with_owner(&home);
    // The gateway on this admin port must be this data directory's own. Ask it who it is;
    // a gateway started with another state directory would revoke and issue the wrong
    // instance's tokens (the stray second control plane of 261202). An unreachable gateway
    // is reported and left to the usual health check: serve can still start without it.
    match gateway.identity().await {
        Ok(identity) => sandbar_ctl::gateway::ensure_own_gateway(&identity, &home, ports.gateway_admin_port, sandbar_ctl::gateway::foreign_gateway_allowed())
            .with_context(|| format!("refusing to serve against the gateway at {gateway_admin}"))?,
        Err(e) => eprintln!("[serve] cannot read the gateway identity at {gateway_admin}: {e}"),
    }
    let gateway_proxy = std::env::var("SANDBAR_GATEWAY_PROXY").unwrap_or_default();
    let port: u16 = match std::env::var("SANDBAR_API_PORT") {
        Ok(v) => v.parse().context("SANDBAR_API_PORT must be a port")?,
        Err(_) => ports.api_port,
    };
    let build_id = std::env::var("SANDBAR_BUILD_ID").unwrap_or_else(|_| format!("sandbar-{}", sandbar_ctl::version()) );

    let c = connect().await.context("Temporal is not reachable; start it before `sandbar serve`")?;
    let gateway_ok = Arc::new(std::sync::atomic::AtomicBool::new(gateway.healthy().await));

    // Recovery point: an agent or review round the previous process left running was
    // interrupted by infrastructure. Its row says so and its token is revoked here; the
    // workflow resumes the round by itself (at most three times per task, then a person).
    // Before the worker starts, so no round of THIS process can be read as a leftover.
    let round_ctx = sandbar_ctl::activities::Ctx { store: store.reopen()?, events: events.clone(), gateway: gateway.clone(), gateway_proxy: String::new(), data_dir: home.clone() };
    match sandbar_ctl::activities::reconcile_interrupted_rounds(&round_ctx, &started_at).await {
        Ok(ended) if !ended.is_empty() => eprintln!("[serve] {} round(s) the previous process left running were interrupted: resumed by their workflows", ended.len()),
        Ok(_) => {}
        Err(e) => eprintln!("[serve] the rounds the previous process left running could not be reconciled: {e:#}"),
    }

    let runtime = Runtime::from_current_tokio(Default::default())?;
    let act_store = store.reopen()?;
    let acts = Acts { c: sandbar_ctl::activities::Ctx { store: act_store, events: events.clone(), gateway: gateway.clone(), gateway_proxy: gateway_proxy.clone(), data_dir: home.clone() } };
    let opts = WorkerOptions::new(QUEUE)
        .deployment_options(WorkerDeploymentOptions::from_build_id(build_id.clone()))
        .register_workflow::<Quickdev>()?
        .register_workflow::<LandOnly>()?
        .register_workflow::<Merge>()?
        .register_activities(acts)
        .build();
    let mut worker = Worker::new(&runtime, c.clone(), opts)?;

    let gw_flag = gateway_ok.clone();
    let gw = gateway.clone();
    let recon_store = store.reopen()?;
    let api_state = Arc::new(ApiState { store: store.reopen()?, events: events.clone(), temporal: c.clone(), gateway_ok: gateway_ok, version: sandbar_ctl::version(), build: sandbar_ctl::cli::paths::BUILD, gateway_proxy, decided: Default::default(), running: sandbar_ctl::sessions::running().clone(), gateway: gateway.clone(), data_dir: home.clone(), work_cache: Default::default(), guide: sandbar_ctl::guide::resolve() });
    let app = api::router(api_state.clone());
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.with_context(|| format!("cannot bind 127.0.0.1:{port}"))?;
    eprintln!("[serve] api on http://127.0.0.1:{port}/v1  temporal={} gateway={gateway_admin} build_id={build_id} home={}", addr(), home.display());

    // The subscription scheduler (261204-P9w9): recover what a restart finds, then wake
    // sessions on the clock. Between rounds there is no process: only subscription rows and
    // their next due times. The tick is the control plane's own timer; no new dependency.
    let sched_state = api_state.clone();
    tokio::spawn(async move {
        let sink = api::SessionSink { state: sched_state.clone() };
        match sandbar_ctl::subscriptions::backfill_default_task_subscriptions(&sched_state.store) {
            Ok(n) if n > 0 => eprintln!("[scheduler] ensured {n} default task subscription(s) on open bot sessions"),
            Ok(_) => {}
            Err(e) => eprintln!("[scheduler] default task subscription backfill failed: {e:#}"),
        }
        let configs = sandbar_ctl::subscriptions::configs_for(&sched_state.store);
        match sandbar_ctl::subscriptions::recover(&sched_state.store, chrono::Utc::now(), &configs, &sink).await {
            Ok(r) if r.fired + r.late + r.missed + r.expired + r.closed > 0 => eprintln!(
                "[scheduler] recovered {} late, {} missed, {} expired, {} closed subscription(s)",
                r.late, r.missed, r.expired, r.closed
            ),
            Ok(_) => {}
            Err(e) => eprintln!("[scheduler] recovery failed: {e:#}"),
        }
        let mut tick = tokio::time::interval(Duration::from_secs(30));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let configs = sandbar_ctl::subscriptions::configs_for(&sched_state.store);
            if let Err(e) = sandbar_ctl::subscriptions::tick(&sched_state.store, chrono::Utc::now(), &configs, &sink).await {
                eprintln!("[scheduler] tick failed: {e:#}");
            }
            match sandbar_ctl::owner_wake::tick(&sched_state.store, chrono::Utc::now(), &sink).await {
                Ok(r) if r.woken + r.failed > 0 => eprintln!("[scheduler] owner wake: {} waiting task(s) woke their owner, {} busy, {} without a live session, {} failed", r.woken, r.busy, r.no_session, r.failed),
                Ok(_) => {}
                Err(e) => eprintln!("[scheduler] owner wake failed: {e:#}"),
            }
        }
    });

    let recon_ctx = sandbar_ctl::activities::Ctx { store: store.reopen()?, events: events.clone(), gateway: gateway.clone(), gateway_proxy: String::new(), data_dir: home.clone() };
    let recon_client = c.clone();
    // At start: nothing the gateway still honours may belong to a task we do not have open.
    let mut foreign_tokens: Option<std::collections::BTreeSet<String>> = None;
    revoke_orphan_tokens(&gateway, &store, &mut foreign_tokens).await;
    let reconcile_loop = async move {
        // At start, then every 30 seconds (the architecture text still says 5 minutes; the
        // worker's heartbeat timeout is 60 s, so 5 minutes would leave a dead worker's tasks
        // open far longer than needed). The process sweep runs at start and then hourly: a
        // round can leave a `yes` or a test binary behind that no task will ever ask about
        // again, and at one full core each it must not survive the hour (261205).
        let mut last_process_sweep: Option<Instant> = None;
        let mut last_memory_log: Option<Instant> = None;
        loop {
            if let Err(e) = sandbar_ctl::reconcile::reconcile(&recon_ctx, &sandbar_ctl::reconcile::Asks { client: &recon_client }).await {
                eprintln!("[reconcile] error: {e}");
            }
            if last_memory_log.is_none_or(|last| last.elapsed() >= Duration::from_secs(600)) {
                let memory = sandbar_ctl::memory::status_json(sandbar_ctl::memory::resident(), recon_ctx.store.db_connections(), &recon_ctx.events, sandbar_ctl::memory::uptime().as_secs());
                eprintln!("[memory] {}", sandbar_ctl::memory::line(&memory));
                last_memory_log = Some(Instant::now());
            }
            let sweep_due = last_process_sweep.is_none_or(|last| last.elapsed() >= Duration::from_secs(3600));
            if sweep_due {
                process_reconcile(&recon_ctx).await;
                last_process_sweep = Some(Instant::now());
            }
            revoke_orphan_tokens(&gw, &recon_store, &mut foreign_tokens).await;
            let h = gw.healthy().await;
            {
                gw_flag.store(h, std::sync::atomic::Ordering::Relaxed);
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    };

    let sigterm = async {
        let mut s = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        s.recv().await;
        Ok::<(), anyhow::Error>(())
    };
    let outcome: anyhow::Result<()> = tokio::select! {
        r = worker.run() => r.map_err(anyhow::Error::from),
        r = axum::serve(listener, app) => r.map_err(anyhow::Error::from),
        _ = reconcile_loop => Ok(()),
        _ = tokio::signal::ctrl_c() => { eprintln!("[serve] SIGINT, stopping"); Ok(()) },
        _ = sigterm => { eprintln!("[serve] SIGTERM, stopping"); Ok(()) },
    };
    sandbar_ctl::sessions::stop_all(sandbar_ctl::sessions::running()).await;
    outcome
}
