use super::*;

const REFRESH_EVERY: Duration = Duration::from_millis(live::REFRESH_EVERY_MS);

pub fn launch(api: String, cfg_path: PathBuf, cfg: UiConfig, mut wants: Wants, auto_stop: Option<(f64, Option<String>)>, hidden: bool, paste: Option<Vec<u8>>, window_size: Option<(f32, f32)>) {
    wants.paste = paste;
    crate::ui::assets::with_icons(Application::new()).run(move |cx: &mut gpui::App| {
        if hidden {
            crate::ui::assets::set_activation_policy_accessory();
        } else {
            crate::ui::assets::set_dock_icon();
        }
        bind_keys(cx);
        bind_field_keys(cx);
        let size = window_size.map(|(w, h)| size(px(w), px(h))).unwrap_or_else(|| size(px(1440.), px(900.)));
        let bounds = if hidden { Bounds::new(point(px(-6000.), px(-6000.)), size) } else { Bounds::centered(None, size, cx) };
        let stack = crate::ui::stack::cli_from_env();
        let discovered = api == crate::api::discover_api();
        let starting = crate::ui::stack::stack_is_down(stack.as_deref(), &api);
        let (window, view, rx) = open(cx, api, cfg_path, &cfg, wants, auto_stop, hidden, bounds, true);
        if hidden {
            if let Some(n) = window.update(cx, |_, w, _| crate::ui::assets::window_number(w)).ok().flatten() {
                println!("{n}");
            }
        } else {
            window
                .update(cx, |v, window, cx| {
                    window.focus(&v.chat_field.focus_handle(cx));
                    cx.activate(true);
                })
                .ok();
        }
        view.update(cx, |shell, cx| {
            shell.owns_stack(stack, cx);
            if starting {
                shell.start_stack(discovered, cx);
            }
        });
        bind_quit(cx, view.clone());
        wire(cx, view, rx, true);
    });
}

pub(crate) fn bind_quit(cx: &mut gpui::App, view: Entity<Shell>) {
    cx.on_action(move |_: &QuitApp, cx| {
        let view = view.clone();
        view.update(cx, |shell, cx| shell.quit_requested(cx));
    });
    cx.bind_keys([KeyBinding::new("cmd-q", QuitApp, None)]);
    cx.set_menus(menus());
}

pub fn menus() -> Vec<Menu> {
    vec![Menu {
        name: strings::t("app.name").into(),
        items: vec![MenuItem::action(strings::t("app.quit"), QuitApp)],
    }]
}

pub(crate) fn quit(cx: &mut gpui::App) {
    cx.quit();
}

#[allow(clippy::type_complexity)]
pub(crate) fn open(
    cx: &mut gpui::App,
    api: String,
    cfg_path: PathBuf,
    cfg: &UiConfig,
    wants: Wants,
    auto_stop: Option<(f64, Option<String>)>,
    hidden: bool,
    bounds: Bounds<Pixels>,
    watch_events: bool,
) -> (WindowHandle<Shell>, Entity<Shell>, futures::channel::mpsc::UnboundedReceiver<Msg>) {
    let theme = if dark_appearance(cfg.appearance_override.unwrap_or(cfg.appearance), matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark)) { Theme::dark() } else { Theme::light() };
    let (tx, rx) = futures::channel::mpsc::unbounded::<Msg>();
    cx.set_global(crate::ui::live::TipSink(tx.clone()));
    let window = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions { title: Some(strings::t("app.name").into()), ..Default::default() }),
                window_min_size: Some(size(px(1100.), px(700.))),
                focus: !hidden,
                kind: if hidden { WindowKind::PopUp } else { WindowKind::Normal },
                ..Default::default()
            },
            |_, cx| {
                let cfg = cfg.clone();
                cx.new(move |cx| build_shell(cx, &cfg, wants, api, cfg_path, tx, theme, auto_stop, watch_events))
            },
        )
        .expect("window");
    let view = window.update(cx, |_, _, cx| cx.entity()).expect("view");
    let closing = view.clone();
    window
        .update(cx, |_, window, cx| {
            window.on_window_should_close(cx, move |_window, cx| {
                closing.update(cx, |shell, cx| shell.quit_requested(cx));
                false
            });
        })
        .expect("window");
    (window, view, rx)
}

#[allow(clippy::too_many_arguments)]
fn build_shell(
    cx: &mut Context<Shell>,
    cfg: &UiConfig,
    wants: Wants,
    api: String,
    cfg_path: PathBuf,
    tx: futures::channel::mpsc::UnboundedSender<Msg>,
    theme: Theme,
    auto_stop: Option<(f64, Option<String>)>,
    watch_events: bool,
) -> Shell {
    let chat_field = cx.new(|cx| TextField::new_multiline(strings::t("chat.placeholder"), 8, cx));
    let sheet_title = cx.new(|cx| TextField::new("", cx));
    let sheet_desc = cx.new(|cx| TextField::new(strings::t("task.new_desc"), cx));
    let settings_threshold = cx.new(|cx| TextField::new(strings::t("settings.bots.tokens"), cx));
    let session_field = cx.new(|cx| TextField::new("", cx));
    let queue_field = cx.new(|cx| TextField::new_multiline("", 4, cx));
    let knowledge_field = cx.new(|cx| TextField::new(strings::t("know.search"), cx));
    let rail_focus = cx.focus_handle();
    let sidebar_focus = cx.focus_handle();
    Shell {
        state: AppState { cfg: cfg.clone(), rail_collapsed: if cfg.unfold { tasklist::Collapsed(std::collections::BTreeSet::new()) } else { tasklist::Collapsed::default() }, wants: Some(wants.clone()), ..Default::default() },
        client: Client::new(api),
        cfg_path,
        tx,
        theme,
        chat_field,
        sheet_title,
        sheet_desc,
        settings_threshold,
        chat_scroll: ScrollHandle::new(),
        selection: crate::ui::selection::new_handle(),
        detail_selection: crate::ui::selection::new_handle(),
        md_selection: crate::ui::selection::new_handle(),
        rail_scroll: ScrollHandle::new(),
        rail_focus,
        centre_focus: cx.focus_handle(),
        centre_focused_for: None,
        rail_drag: None,
        rail_selected_index: None,
        rail_scroll_pending: if wants.file.is_some() { 3 } else { 0 },
        picking_role: false,
        chat_follow: Follow { following: true, unseen: false },
        chat_fp: 0,
        chat_live: false,
        chat_pin: 0,
        chat_for: None,
        chat_field_draft: None,
        chat_composer_h: std::rc::Rc::new(std::cell::Cell::new(0.)),
        chat_viewport: size(px(0.), px(0.)),
        chat_pad: 0.,
        chat_hold: None,
        chat_air: 0.,
        stream_pending: Vec::new(),
        stream_flush_scheduled: false,
        frames_drawn: std::rc::Rc::new(std::cell::Cell::new(0)),
        composer_frames: std::rc::Rc::new(std::cell::Cell::new(0)),
        chat_heights: Default::default(),
        chat_headers: Default::default(),
        chat_header_placed: 0.,
        chat_header_rows: 0,
        chat_header_init: false,
        chat_laid: crate::viewport::Heights::default(),
        chat_keys: Default::default(),
        chat_jump: None,
        rows_built: std::rc::Rc::new(std::cell::Cell::new(0)),
        chat_total: 0.,
        chat_rows: 0,
        frame_requests: std::rc::Rc::new(std::cell::Cell::new(0)),
        repaints: std::rc::Rc::new(std::cell::Cell::new(0)),
        chat_doc: std::rc::Rc::new(std::cell::RefCell::new(None)),
        focus_first_field: None,
        rename_focus: None,
        hover_block: None,
        copied_flash: None,
        auto_stop: auto_stop.map(|(secs, text)| (secs, text, now_ms() + (secs * 1000.0) as i64)),
        session_field,
        rename_sub: None,
        last_sheet: None,
        code_copied: None,
        table_scrolls: Default::default(),
        rename_open_for: None,
        sidebar_focus,
        sidebar_scroll: ScrollHandle::new(),
        sidebar_drag: None,
        sidebar_scroll_pending: 0,
        sidebar_row_index: None,
        knowledge_field,
        reader_scroll: ScrollHandle::new(),
        reader_focus: cx.focus_handle(),
        knowledge_settle: 0,
        pictures: Default::default(),
        previews: crate::ui::previews::Previews::new(crate::api::data_dir()),
        file_data: Default::default(),
        copied_path: None,
        watch_events,
        live_native: crate::ui::live::new_native(),
        live_frames: crate::ui::live::new_frames(),
        live_pages: crate::ui::live::new_kept(),
        live_slots: crate::ui::live::new_slots(),
        live_ran: crate::ui::live::new_ran(),
        live_pill: std::rc::Rc::new(std::cell::Cell::new(None)),
        queue_focus: cx.focus_handle(),
        queue_field,
        queue_edit_open: None,
        queue_edit_focus: None,
        viewport_h: 0.,
        viewport_w: 0.,
        menu_scroll: ScrollHandle::new(),
        menu_shown: None,
        menu_scroll_pending: 0,
        #[cfg(feature = "ui-tests")]
        effect_log: std::cell::RefCell::new(Vec::new()),
        stack: None,
        starting: None,
        quitting: false,
        #[cfg(feature = "ui-tests")]
        quit_log: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
    }
}

pub(crate) fn wire(cx: &mut gpui::App, view: Entity<Shell>, mut rx: futures::channel::mpsc::UnboundedReceiver<Msg>, periodic: bool) {
    let view_rx = view.clone();
    cx.spawn(async move |cx| {
        while let Some(action) = rx.next().await {
            view_rx.update(cx, |app, cx| app.dispatch(action, cx)).ok();
        }
    })
    .detach();
    if periodic {
        let view_tick = view.clone();
        cx.spawn(async move |cx| {
            let mut next_tick = Instant::now() + REFRESH_EVERY;
            loop {
                let now = Instant::now();
                let until_tick = next_tick.saturating_duration_since(now);
                let until_stop = view_tick
                    .update(cx, |app, _| app.auto_stop.as_ref().map(|(_, _, at)| (at - now_ms()).max(0) as u64))
                    .ok()
                    .flatten()
                    .map(Duration::from_millis);
                let wait = match until_stop {
                    Some(left) => until_tick.min(left),
                    None => until_tick,
                };
                cx.background_executor().timer(wait).await;
                let fired_tick = Instant::now() >= next_tick;
                let _ = view_tick.update(cx, |app, cx| {
                    if let Some((_, text, at)) = app.auto_stop.clone() {
                        if now_ms() >= at {
                            app.auto_stop = None;
                            let p = app.selected_id();
                            if !p.is_empty() {
                                if let Some(text) = text {
                                    app.dispatch(Msg::SetDraft(p.clone(), text), cx);
                                    let p2 = p.clone();
                                    app.dispatch(Msg::SendDraft(p2), cx);
                                } else {
                                    app.dispatch(Msg::StopTurn(p), cx);
                                }
                            }
                        }
                    }
                    if fired_tick {
                        app.dispatch(Msg::Tick, cx);
                    }
                });
                if fired_tick {
                    let every = view_tick.update(cx, |app, _| Duration::from_millis(live::refresh_every_ms(&app.state))).unwrap_or(REFRESH_EVERY);
                    next_tick = Instant::now() + every;
                }
            }
        })
        .detach();
    }
    let _ = view.update(cx, |app, cx| app.dispatch(Msg::Start, cx));
}

pub(crate) fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([
        KeyBinding::new("cmd-w", CloseCentreTab, None),
        KeyBinding::new("cmd-c", CopyText, None),
        KeyBinding::new("cmd-a", SelectText, None),
        KeyBinding::new("escape", Escape, None),
        KeyBinding::new("cmd-1", Select1, None),
        KeyBinding::new("cmd-2", Select2, None),
        KeyBinding::new("cmd-3", Select3, None),
        KeyBinding::new("cmd-4", Select4, None),
        KeyBinding::new("cmd-5", Select5, None),
        KeyBinding::new("cmd-6", Select6, None),
        KeyBinding::new("cmd-7", Select7, None),
        KeyBinding::new("cmd-8", Select8, None),
        KeyBinding::new("cmd-9", Select9, None),
        KeyBinding::new("up", RailUp, Some("Rail")),
        KeyBinding::new("down", RailDown, Some("Rail")),
        KeyBinding::new("enter", RailOpen, Some("Rail")),
        KeyBinding::new("right", RailRight, Some("Rail")),
        KeyBinding::new("left", RailLeft, Some("Rail")),
        KeyBinding::new("alt-up", QueueUp, Some("Queue")),
        KeyBinding::new("alt-down", QueueDown, Some("Queue")),
        KeyBinding::new("backspace", QueueDelete, Some("Queue")),
        KeyBinding::new("enter", QueueEdit, Some("Queue")),
        KeyBinding::new("up", SidebarUp, Some("Sidebar")),
        KeyBinding::new("down", SidebarDown, Some("Sidebar")),
        KeyBinding::new("enter", SidebarOpen, Some("Sidebar")),
        KeyBinding::new("alt-up", ChatPrevious, Some("Chat")),
        KeyBinding::new("alt-down", ChatNext, Some("Chat")),
        KeyBinding::new("up", ReaderUp, Some("Reader")),
        KeyBinding::new("down", ReaderDown, Some("Reader")),
        KeyBinding::new("pageup", ReaderPageUp, Some("Reader")),
        KeyBinding::new("pagedown", ReaderPageDown, Some("Reader")),
        KeyBinding::new("home", ReaderHome, Some("Reader")),
        KeyBinding::new("end", ReaderEnd, Some("Reader")),
    ]);
}
