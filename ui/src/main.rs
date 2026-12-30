//! `sandbar-ui`: the native front-end. With no arguments it opens a window against the
//! control plane it discovers; with `--scenario` it runs a scripted scenario headlessly
//! through the same state code and prints a transcript.

// The views, the platform-independent logic and the scenario runner come from the library
// (`src/lib.rs`), so the same window can be opened by the real-event tests.
use sandbar_ui::{api, headless, model, panic_log, sidebar, state, ui};

fn main() {
    panic_log::install(api::data_dir().join("log/ui.log"));
    let mut args = std::env::args().skip(1);
    let mut api: Option<String> = None;
    let mut scenario: Option<String> = None;
    let mut wants = state::Wants { project: None, session: None, task: None, rail: None, say: None, draft: None, file: None, changed_only: false, menu: None, sheet: None, add_path: None, add_offer: None, rename: false, knowledge: None, paste: None, close: None };
    // Screenshot aids: stop the running turn after N seconds, or send TEXT then (a steer
    // while the turn still runs).
    let mut stop_after: Option<f64> = None;
    let mut steer: Option<String> = None;
    // Screenshot aid: start with every group of the task list unfolded.
    let mut unfold = false;
    // Screenshot aid: the rail's width for this launch.
    let mut rail_width_arg: Option<f32> = None;
    // Screenshot aid: the session sidebar's width for this launch.
    let mut sidebar_width_arg: Option<f32> = None;
    // A quiet launch for screenshots: no Dock icon, never activated, the window off-screen.
    let mut hidden = false;
    // Screenshot aid: the window's size for this launch (`2200x1300`), for a shot at another size.
    let mut window_size: Option<(f32, f32)> = None;
    let mut paste_arg: Option<String> = None;
    // Screenshot aid: the appearance for this launch (not saved).
    let mut appearance_arg: Option<model::Appearance> = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--api" => api = args.next(),
            "--scenario" => scenario = args.next(),
            "--say" => wants.say = args.next(),
            "--draft" => wants.draft = args.next(),
            "--stop-after" => stop_after = args.next().and_then(|s| s.parse().ok()),
            "--steer" => steer = args.next(),
            "--unfold" => unfold = true,
            "--copy-shown" => ui::chat::COPY_SHOWN.store(true, std::sync::atomic::Ordering::Relaxed),
            "--project" => wants.project = args.next(),
            "--session" => wants.session = args.next(),
            "--task" => wants.task = args.next(),
            "--file" => wants.file = args.next(),
            "--knowledge" => wants.knowledge = args.next(),
            // Screenshot aid: an image "pasted" once the session is on screen (no keystroke;
            // the same path as a real paste after the clipboard read).
            "--paste" => paste_arg = args.next(),
            "--rail-width" => rail_width_arg = args.next().and_then(|s| s.parse().ok()),
            "--sidebar-width" => sidebar_width_arg = args.next().and_then(|s| s.parse().ok()),
            "--hidden" => hidden = true,
            "--window-size" => {
                window_size = args.next().and_then(|s| {
                    let (w, h) = s.split_once('x')?;
                    Some((w.parse().ok()?, h.parse().ok()?))
                });
                if window_size.is_none() {
                    eprintln!("--window-size takes WIDTHxHEIGHT, as 2200x1300");
                    std::process::exit(2);
                }
            }
            // Screenshot aid: close an open tab at start through the close control's own message (no click).
            "--close-tab" => wants.close = args.next(),
            "--changed-only" => wants.changed_only = true,
            "--menu" => wants.menu = args.next(),
            "--appearance" => appearance_arg = args.next().and_then(|a| match a.as_str() {
                "light" => Some(model::Appearance::Light),
                "dark" => Some(model::Appearance::Dark),
                _ => None,
            }),
            "--sheet" => wants.sheet = args.next(),
            "--add-path" => wants.add_path = args.next(),
            "--add-offer" => wants.add_offer = args.next(),
            "--rename" => wants.rename = true,
            "--rail" => wants.rail = args.next().and_then(|r| match r.as_str() {
                "tasks" => Some(state::RailTab::Tasks),
                "files" => Some(state::RailTab::Files),
                "knowledge" => Some(state::RailTab::Knowledge),
                _ => None,
            }),
            other => {
                eprintln!("unknown argument {other:?}; usage: sandbar-ui [--scenario <name>] [--api <url>] [--project <id>] [--session <id>] [--task <id>] [--file repo:path] [--knowledge repo:path] [--changed-only] [--rail-width PX] [--sidebar-width PX] [--hidden] [--window-size WIDTHxHEIGHT] [--rail tasks|files|knowledge] [--copy-shown] [--unfold] [--stop-after SECS] [--steer TEXT] [--menu model|session] [--sheet settings|appearance|gateway|add|end] [--add-path FOLDER] [--add-offer FOLDER] [--rename] [--appearance light|dark]");
                std::process::exit(2);
            }
        }
    }
    let api = api.unwrap_or_else(api::discover_api);
    if let Some(name) = scenario {
        let code = headless::run(&name, &api);
        std::process::exit(code);
    }
    let cfg_path = api::data_dir().join("ui.json");
    let cfg = std::fs::read_to_string(&cfg_path).map(|t| model::UiConfig::parse(&t)).unwrap_or_default();
    let mut cfg = cfg;
    if unfold {
        cfg.unfold = true;
    }
    if let Some(w) = rail_width_arg {
        cfg.rail_width = w;
    }
    if let Some(w) = sidebar_width_arg {
        cfg.sidebar_width = sidebar::clamp_width(w, 1440.0);
    }
    if let Some(a) = appearance_arg {
        cfg.appearance_override = Some(a);
    }
    let paste = paste_arg.map(|p| std::fs::read(p).expect("--paste file"));
    ui::app::launch(api, cfg_path, cfg, wants, match (stop_after, steer) {
        (None, None) => None,
        (s, text) => Some((s.unwrap_or(6.0), text)),
    }, hidden, paste, window_size);
}
