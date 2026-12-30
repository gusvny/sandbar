//! Sheets: the small modal windows (add a project, new task, land changes, reject) and the
//! shared frame they draw in. Escape and the backdrop close them.

use gpui::*;

use crate::ui::record;
use crate::state::*;
use crate::strings;
use crate::ui::app::Shell;
use crate::ui::parts::*;
use crate::models;
use crate::model::Appearance;
use crate::ui::theme::Theme;

pub fn render(app: &mut Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let t = app.theme;
    let sheet = app.state.sheet.clone()?;
    // Enter in the first field confirms, as the primary button does.
    let weak = cx.weak_entity();
    app.sheet_title.update(cx, |f, _| {
        f.on_submit = Some(std::rc::Rc::new(move |_, _, cx| {
            weak.update(cx, |this, cx| {
                this.sync_sheet_fields(cx);
                this.dispatch(Msg::SheetSubmit, cx);
            })
            .ok();
        }))
    });
    // The New bot sheet's two fields are live, so the state holds what is typed: the sheet
    // reads them on submit, and the bot it makes may start without a goal (261205-1EkY).
    // The other sheets keep their fields, and read them on submit.
    let live = matches!(&sheet, Sheet::NewBot { .. });
    let on_change = |which: usize| {
        let typed = cx.weak_entity();
        let hook = move |text: &str, cx: &mut Context<crate::ui::input::TextField>| {
            typed
                .update(cx, |this, cx| crate::ui::input::without_unwinding(|| this.dispatch(Msg::SheetTyped(which, text.to_owned()), cx)))
                .ok();
        };
        live.then(|| std::rc::Rc::new(hook) as std::rc::Rc<dyn Fn(&str, &mut Context<crate::ui::input::TextField>)>)
    };
    let (goal_typed, name_typed) = (on_change(0), on_change(1));
    app.sheet_title.update(cx, |f, _| f.on_change = goal_typed);
    app.sheet_desc.update(cx, |f, _| f.on_change = name_typed);
    let threshold_live = matches!(&sheet, Sheet::Settings { section: SettingsSection::Bots });
    if threshold_live {
        let weak = cx.weak_entity();
        let typed = cx.weak_entity();
        app.settings_threshold.update(cx, |f, _| {
            f.on_submit = Some(std::rc::Rc::new(move |_, _, cx| {
                weak.update(cx, |this, cx| this.dispatch(Msg::ReopenAtSet, cx)).ok();
            }));
            f.on_change = Some(std::rc::Rc::new(move |text: &str, cx: &mut Context<crate::ui::input::TextField>| {
                typed.update(cx, |this, cx| crate::ui::input::without_unwinding(|| this.dispatch(Msg::ReopenAtTyped(text.to_owned()), cx))).ok();
            }));
        });
    }
    let (title, hint): (&str, Option<&str>) = match &sheet {
        Sheet::AddProject { .. } => (strings::t("add.title"), Some(strings::t("add.hint"))),
        Sheet::NewTask { .. } => (strings::t("task.new_title"), None),
        Sheet::NewBot { .. } => (strings::t("bot.new_title"), Some(strings::t("bot.new_hint"))),
        Sheet::Land { .. } => (strings::t("chat.land_title"), Some(strings::t("chat.land_why"))),
        Sheet::Reject { .. } => (strings::t("task.reject_title"), None),
        Sheet::ConfirmEnd { .. } => (strings::t("session.end_title"), Some(strings::t("session.end_why"))),
        Sheet::ConfirmDelete { .. } => (strings::t("session.delete_title"), Some(strings::t("session.delete_why"))),
        Sheet::ConfirmFullAccess { .. } => (strings::t("session.full_access_title"), Some(strings::t("session.full_access_why"))),
        Sheet::RemoveProject { .. } => (strings::t("remove.title"), Some(strings::t("remove.why"))),
        Sheet::Settings { .. } => (strings::t("settings.title"), None),
        Sheet::ConfirmQuit => (strings::t("quit.title"), Some(strings::t("quit.why"))),
        Sheet::Picture { .. } => ("", Some(strings::t("file.picture_open"))),
    };
    let title: SharedString = match &sheet {
        Sheet::Picture { source, .. } => source.name().to_owned().into(),
        _ => title.into(),
    };
    let confirm = confirm_word(&sheet);
    let cancel = strings::t("chat.cancel");
    let error = sheet.error_ref().cloned();
    let body = match &sheet {
        Sheet::AddProject { offer, .. } => add_project_body(app, offer.clone(), &t, cx),
        Sheet::NewTask { workflow, .. } => div().flex().flex_col().gap_3().child(field_label(strings::t("task.new_title"), &t)).child(row(app, 0, cx)).child(field_label(strings::t("task.new_desc"), &t)).child(row(app, 1, cx)).child(workflow_picker(app, workflow.clone(), &t, cx)).into_any_element(),
        Sheet::NewBot { project, role, model, .. } => new_bot_body(app, project, role, model, &t, cx),
        Sheet::Land { .. } => div().flex().flex_col().gap_3().child(row(app, 0, cx)).child(row(app, 1, cx)).into_any_element(),
        Sheet::Reject { .. } => div().flex().flex_col().gap_2().child(row(app, 0, cx)).into_any_element(),
        // "End this session?" asks first; the hint under the title says what happens.
        Sheet::ConfirmEnd { .. } | Sheet::ConfirmDelete { .. } => div().into_any_element(),
        // "Give this session full access?": the sentence under the title is the warning.
        Sheet::ConfirmFullAccess { .. } => div().into_any_element(),
        Sheet::RemoveProject { project, force, .. } => remove_project_body(app, project, *force, &t, cx),
        Sheet::Settings { section } => settings_body(app, *section, &t, cx),
        Sheet::ConfirmQuit => quit_body(app, &t),
        Sheet::Picture { source, error, .. } => picture_body(app, source, error.as_deref(), &t, cx),
    };
    Some(
        deferred(
            div()
                .absolute()
                .inset_0()
                .bg(t.overlay)
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.dispatch(Msg::CloseSheet, cx)))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("sheet")
                        .w(match &sheet {
                            Sheet::Settings { section: SettingsSection::Gateway, .. } => px(900.),
                            Sheet::Settings { .. } => px(640.),
                            Sheet::Picture { .. } => px(picture_box(app).0 + 48.),
                            _ => px(560.),
                        })
                        .max_h(match &sheet {
                            Sheet::Picture { .. } => px(picture_box(app).1 + 120.),
                            _ => px(600.),
                        })
                        .flex()
                        .flex_col()
                        .rounded(px(14.))
                        .border_1()
                        .border_color(t.line)
                        .bg(t.bg)
                        .shadow_lg()
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .px_4()
                                .py_3()
                                .border_b_1()
                                .border_color(t.line)
                                .child(label(title, px_size(14.), t.text).font_weight(FontWeight::SEMIBOLD))
                                .child(div().ml_auto())
                                .child(div().id("sheet-x").cursor_pointer().on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::CloseSheet, cx))).child(label("×", px_size(14.), t.muted))),
                        )
                        .child(div().id("sheet-body").flex().flex_col().gap_3().p_4().overflow_y_scroll().child(body).children(hint.map(|h| muted(h, &t))).children(error.map(|e| label(e, px_size(12.5), t.bad))))
                        // Settings has no primary action: only Close.
                        .children((!matches!(&sheet, Sheet::Settings { .. } | Sheet::Picture { .. })).then(|| {
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap_2()
                                .px_4()
                                .py_3()
                                .border_t_1()
                                .border_color(t.line)
                                .child(div().id("sheet-cancel").debug_selector(|| "sheet-cancel".to_owned()).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::CloseSheet, cx))).child(button(cancel, &t)))
                                .child({
                                    // Every sheet's primary control is live. The bot sheet
                                    // takes an empty goal, so nothing keeps it inert (261205-1EkY).
                                    div().id("sheet-ok").debug_selector(|| "sheet-ok".to_owned())
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                            this.sync_sheet_fields(cx);
                                            this.dispatch(Msg::SheetSubmit, cx)
                                        }))
                                        .child(confirm_control(&sheet, confirm, &t))
                                })
                        }))
                        .children((matches!(&sheet, Sheet::Settings { .. } | Sheet::Picture { .. })).then(|| {
                            div().flex().justify_end().px_4().py_3().border_t_1().border_color(t.line).child(div().id("sheet-close").debug_selector(|| "sheet-close".to_owned()).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::CloseSheet, cx))).child(button(confirm_word(&sheet), &t)))
                        }))

                ),
        )
        .into_any_element(),
    )
}

/// The Add project sheet: the folder (typed or chosen with the native picker), Add project,
/// and after a refusal the plain reason or the offer to create sandbar.project, which
/// shows the exact content and asks before writing.
fn add_project_body(app: &mut Shell, offer: Option<AddOffer>, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let mut col = div().flex().flex_col().gap_3();
    col = col.child(field_label(strings::t("add.path"), t)).child(
        div().flex().items_center().gap_2()
            .child(div().flex_1().min_w_0().px_2().py_1().rounded_lg().border_1().border_color(t.line).bg(t.panel).on_key_up(cx.listener(|this, _: &KeyUpEvent, _, cx| this.sync_sheet_fields(cx))).child(app.sheet_title.clone()))
            .child(div().id("add-choose").on_click(cx.listener(|this, _: &ClickEvent, window, cx| choose_folder(this, window, cx))).child(button(strings::t("add.choose"), t))),
    );
    if let Some(o) = offer {
        let text = crate::projectfile::content(&o.folder);
        let (file, _) = crate::projectfile::destinations(&o.folder).map(|d| (d.0.to_string_lossy().to_string(), d.1)).unwrap_or_default();
        col = col.child(
            div().flex().flex_col().gap_2().p_3().rounded_lg().border_1().border_color(t.line).bg(t.panel)
                .child(label(strings::t("add.missing_title"), px_size(13.), t.text).font_weight(FontWeight::SEMIBOLD))
                .child(label(strings::t("add.missing_why"), px_size(12.5), t.muted).whitespace_normal())
                .children(o.folder.repos.iter().filter(|r| !r.has_commits).map(|r| label(strings::tf("add.no_commits", &[("repo", &r.id)]), px_size(12.), t.warn).whitespace_normal()))
                .children((!o.confirm).then(|| div().id("add-create").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::OfferCreate, cx))).child(primary(strings::t("add.create"), t))))
                .children(o.confirm.then(|| {
                    div().flex().flex_col().gap_2()
                        .child(label(strings::t("add.create_confirm_title"), px_size(12.), t.muted).font_weight(FontWeight::SEMIBOLD))
                        .child(label(strings::tf("add.create_where", &[("file", &file)]), px_size(12.), t.muted).whitespace_normal())
                        .child(div().p_2().rounded_md().bg(t.bg).border_1().border_color(t.line).child(div().font_family("Menlo").text_size(px(11.5)).text_color(t.text).whitespace_normal().child(record::wrap(SharedString::from(text.clone()), SharedString::from(text)))))
                })),
        );
    }
    col.into_any_element()
}

/// The native folder picker; the chosen path goes into the sheet's field.
fn choose_folder(this: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(strings::t("add.title").into()) });
    let title = this.sheet_title.clone();
    cx.spawn_in(window, async move |this, cx| {
        if let Ok(Ok(Some(paths))) = rx.await {
            if let Some(path) = paths.into_iter().next() {
                this.update(cx, |app: &mut Shell, cx| {
                    let p = path.to_string_lossy().to_string();
                    app.sheet_title.update(cx, |f, cx| f.set_text(&p, cx));
                    app.dispatch(Msg::SheetUpdate(Sheet::AddProject { path: p, error: None, offer: None }), cx);
                    let _ = title;
                }).ok();
            }
        }
    }).detach();
}

/// The Settings sheet: Appearance (radio rows) and Models (what the gateway serves, read-only).
fn settings_body(app: &mut Shell, section: SettingsSection, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let tabs = seg_row(section, t, cx);
    let body = match section {
        SettingsSection::Appearance => appearance_body(app, t, cx),
        SettingsSection::Models => models_body(app, t),
        SettingsSection::Gateway => crate::ui::gateway::body(app, t, cx),
        SettingsSection::Bots => bots_body(app, t, cx),
    };
    div().flex().flex_col().gap_3().child(tabs).child(body).into_any_element()
}

fn seg_row(section: SettingsSection, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let mk = |id: &'static str, on: bool, s: SettingsSection, t: &Theme, cx: &mut Context<Shell>| {
        div().id(ElementId::Name(format!("settings-seg-{id}").into())).debug_selector(move || format!("settings-seg-{id}")).flex_1().flex().justify_center().items_center().py_1().rounded_md().text_size(px(12.5)).text_color(if on { t.text } else { t.muted }).bg(if on { t.bg } else { t.panel }).cursor_pointer().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::SettingsSection(s), cx))).child(label(strings::t(id), px_size(12.5), if on { t.text } else { t.muted }))
    };
    div().flex().gap_1().p(px(2.)).rounded_lg().bg(t.panel)
        .child(mk("settings.appearance", section == SettingsSection::Appearance, SettingsSection::Appearance, t, cx))
        .child(mk("settings.models", section == SettingsSection::Models, SettingsSection::Models, t, cx))
        .child(mk("settings.gateway", section == SettingsSection::Gateway, SettingsSection::Gateway, t, cx))
        .child(mk("settings.bots", section == SettingsSection::Bots, SettingsSection::Bots, t, cx))
        .into_any_element()
}

fn bots_body(app: &mut Shell, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let state = &app.state;
    if !state.settings_known {
        return label(strings::t("settings.bots.unavailable"), px_size(13.), t.muted).whitespace_normal().into_any_element();
    }
    let on = state.settings.bot_auto_reopen;
    let approves = state.settings.auto_approve_merges;
    let word = |id: &'static str| label(strings::t(id), px_size(13.), if on { t.text } else { t.muted });
    let field = app.settings_threshold.clone();
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .id("settings-auto-reopen")
                .debug_selector(|| "settings-auto-reopen".to_owned())
                .flex()
                .items_center()
                .gap_3()
                .py_1()
                .cursor_pointer()
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::SetAutoReopen(!this.state.settings.bot_auto_reopen), cx)))
                .child(switch_track(on, t))
                .child(label(strings::t("settings.bots.auto_reopen"), px_size(13.), t.text)),
        )
        .child(label(strings::t("settings.bots.auto_reopen_why"), px_size(12.), t.muted).whitespace_normal())
        .child(div().flex().items_center().gap_2().pt_2().child(word("settings.bots.reopen_at")).child(div().id("settings-reopen-at").debug_selector(|| "settings-reopen-at".to_owned()).w(px(120.)).px_2().py_1().rounded_lg().border_1().border_color(t.line).bg(t.panel).child(field)).child(word("settings.bots.tokens")))
        .child(label(strings::t("settings.bots.reopen_at_hint"), px_size(12.), t.muted))
        .children(state.reopen_at_problem.map(|key| label(strings::t(key), px_size(12.), t.bad).whitespace_normal()))
        .child(
            div()
                .id("settings-auto-approve")
                .debug_selector(|| "settings-auto-approve".to_owned())
                .flex()
                .items_center()
                .gap_3()
                .pt_3()
                .cursor_pointer()
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::SetAutoApproveMerges(!this.state.settings.auto_approve_merges), cx)))
                .child(switch_track(approves, t))
                .child(label(strings::t("settings.bots.auto_approve"), px_size(13.), t.text)),
        )
        .child(label(strings::t("settings.bots.auto_approve_why"), px_size(12.), t.muted).whitespace_normal())
        .into_any_element()
}

fn switch_track(on: bool, t: &Theme) -> AnyElement {
    let track = div().flex_shrink_0().w(px(30.)).h(px(17.)).rounded_full().bg(if on { t.accent } else { t.line }).flex().items_center().p(px(2.));
    (if on { track.justify_end() } else { track.justify_start() }).child(div().size(px(13.)).rounded_full().bg(t.bg)).into_any_element()
}

/// Three radio rows; the chosen one has a filled dot.
fn appearance_body(app: &mut Shell, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let current = app.state.cfg.appearance;
    // The chosen tab already says "Appearance"; the rows need no heading of their own.
    let mut col = div().flex().flex_col().gap_1();
    for (id, a) in [("settings.appearance.system", Appearance::System), ("settings.appearance.light", Appearance::Light), ("settings.appearance.dark", Appearance::Dark)] {
        let on = current == a;
        col = col.child(
            div()
                .id(ElementId::Name(format!("appearance-{id}").into()))
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .py_2()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(t.panel))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::SetAppearance(a), cx)))
                .child(div().flex_shrink_0().size(px(14.)).rounded_full().border_1().border_color(if on { t.accent } else { t.muted }).flex().items_center().justify_center().children(on.then(|| div().size(px(7.)).rounded_full().bg(t.accent))))
                .child(label(strings::t(id), px_size(13.), if on { t.text } else { t.muted })),
        );
    }
    col.into_any_element()
}

/// What the gateway serves, by provider, with the role defaults and the open session's model
/// marked; read-only, with a sentence on where it is configured.
fn models_body(app: &mut Shell, t: &Theme) -> AnyElement {
    let project = app.selected_id();
    let state = &app.state;
    let role_defaults: Vec<(String, String)> = state.selected_project().map(|p| p.roles().into_iter().filter_map(|r| p.project.get("roles")?.get(&r)?.get("model")?.as_str().map(|m| (r.clone(), m.to_owned()))).collect()).unwrap_or_default();
    let session_model = state.chat(&project).model.clone();
    let mut col = div().flex().flex_col().gap_2();
    if state.models_error {
        col = col.child(section(strings::t("settings.models"), t)).child(label(strings::t("settings.models_unreachable"), px_size(13.), t.muted).whitespace_normal());
    } else if state.models.is_empty() {
        col = col.child(section(strings::t("settings.models"), t)).child(label(strings::t("settings.models_none"), px_size(13.), t.muted).whitespace_normal());
    } else {
        for g in models::by_provider(&state.models) {
            let heading: SharedString = g.provider.clone().unwrap_or_else(|| strings::t("settings.models_configured").to_owned()).into();
            col = col.child(section(heading, t));
            for m in &g.models {
                let mut marks: Vec<SharedString> = role_defaults.iter().filter(|(_, dm)| dm == &m.id).map(|(r, _)| strings::tf("settings.models_role_default", &[("role", r)]).into()).collect();
                if session_model.as_deref() == Some(m.id.as_str()) {
                    marks.push(strings::t("settings.models_this_session").into());
                }
                col = col.child(
                    div().flex().items_center().gap_2().pl_3().py(px(3.))
                        .child(div().flex_shrink_0().size(px(5.)).rounded_full().bg(if session_model.as_deref() == Some(m.id.as_str()) { t.accent } else { t.line }))
                        .child(mono(m.id.clone()).text_color(t.text))
                        .children(models::mark(m.health.as_ref()).map(|text| label(text, px(12.), t.muted)))
                        .children(marks.into_iter().map(|mk| chip(crate::model::Outcome::Working, mk, t))),
                );
                for line in models::route_lines(m.health.as_ref()) {
                    col = col.child(div().pl_3().ml_3().py(px(1.)).child(label(line, px(12.), t.muted)));
                }
            }
        }
    }
    col = col.child(div().mt_2().pt_2().border_t_1().border_color(t.line).child(label(strings::t("settings.models_where"), px_size(12.), t.muted).whitespace_normal()));
    col.into_any_element()
}

fn confirm_word(sheet: &Sheet) -> &'static str {
    match sheet {
        Sheet::AddProject { offer: Some(o), .. } if o.confirm => strings::t("add.create_confirm"),
        Sheet::AddProject { .. } => strings::t("add.confirm"),
        Sheet::NewTask { .. } => strings::t("task.create"),
        Sheet::NewBot { .. } => strings::t("bot.create"),
        Sheet::Land { .. } => strings::t("chat.land.confirm"),
        Sheet::Reject { .. } => strings::t("task.reject_confirm"),
        Sheet::ConfirmEnd { .. } => strings::t("session.end_confirm"),
        Sheet::ConfirmDelete { .. } => strings::t("session.delete_confirm"),
        Sheet::ConfirmFullAccess { .. } => strings::t("session.full_access_confirm"),
        Sheet::RemoveProject { .. } => strings::t("remove.confirm"),
        Sheet::Settings { .. } => strings::t("settings.close"),
        Sheet::ConfirmQuit => strings::t("quit.confirm"),
        Sheet::Picture { .. } => strings::t("file.picture_close"),
    }
}

fn picture_box(app: &Shell) -> (f32, f32) {
    ((app.viewport_w - 120.).max(320.), (app.viewport_h - 180.).max(240.))
}

fn picture_body(app: &mut Shell, source: &PictureSource, error: Option<&str>, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let image = match source {
        PictureSource::Attachment { chat, id, .. } => app.picture(chat, id, crate::pictures::VIEW_HEIGHT),
        PictureSource::File { project, repo, path } => app.file_picture(project, repo, path, crate::pictures::VIEW_HEIGHT, cx),
    };
    let (max_w, max_h) = picture_box(app);
    match image {
        Some(image) => {
            let size = image.size(0);
            let ratio = (size.width.0 as f32 / size.height.0 as f32).max(0.01);
            let (w, h) = if max_w / max_h > ratio { (max_h * ratio, max_h) } else { (max_w, max_w / ratio) };
            div().id("picture-view").debug_selector(|| "picture-view".to_owned()).w(px(w)).h(px(h)).flex().items_center().justify_center().child(img(image).w(px(w)).h(px(h)).object_fit(ObjectFit::Contain)).into_any_element()
        }
        None => div()
            .id("picture-view")
            .debug_selector(|| "picture-view".to_owned())
            .w(px(max_w))
            .h(px(240.))
            .flex()
            .items_center()
            .justify_center()
            .child(label(error.map(str::to_owned).unwrap_or_else(|| strings::t("rail.loading").to_owned()), px(13.), t.muted))
            .into_any_element(),
    }
}

fn quit_body(app: &mut Shell, t: &Theme) -> AnyElement {
    let line = crate::quit::line(&app.state);
    div().debug_selector(|| "quit-in-flight".to_owned()).flex().flex_col().child(label(line, px(13.), t.warn).whitespace_normal()).into_any_element()
}

/// The sheet's confirming control. A dangerous action (removing a project, giving a session
/// full access) gets the secondary weight; adding, creating and landing keep the primary one.
fn confirm_control(sheet: &Sheet, word: &'static str, t: &Theme) -> AnyElement {
    if matches!(sheet, Sheet::RemoveProject { .. } | Sheet::ConfirmFullAccess { .. } | Sheet::ConfirmDelete { .. } | Sheet::ConfirmQuit) {
        button(word, t).into_any_element()
    } else {
        primary(word, t).into_any_element()
    }
}

/// The Remove project sheet: the project's name, the open tasks the control plane would
/// refuse on, and the second checkbox that lets the removal close them without history.
fn remove_project_body(app: &mut Shell, project: &str, force: bool, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let open: Vec<String> = app
        .state
        .tasks
        .get(project)
        .map(|ts| ts.iter().filter(|task| task.is_open()).map(|task| if task.title.is_empty() { task.id.clone() } else { format!("{} ({})", task.title, task.id) }).collect())
        .unwrap_or_default();
    let tasks = if open.is_empty() { strings::t("remove.no_open_tasks").to_owned() } else { strings::tf("remove.open_tasks", &[("tasks", &open.join(", "))]) };
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(label(strings::tf("remove.project", &[("project", project)]), px_size(13.), t.text).font_weight(FontWeight::SEMIBOLD))
        .child(label(tasks, px_size(13.), t.muted).whitespace_normal())
        .child(
            div()
                .id("remove-force")
                .debug_selector(|| "remove-force".to_owned())
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::ToggleRemoveForce, cx)))
                .child(
                    div()
                        .flex_shrink_0()
                        .size(px(14.))
                        .rounded_sm()
                        .border_1()
                        .border_color(if force { t.accent } else { t.line })
                        .bg(if force { t.tint(t.accent, 0.14) } else { t.panel })
                        .flex()
                        .items_center()
                        .justify_center()
                        .children(force.then(|| label("✓", px(11.), t.accent))),
                )
                .child(label(strings::t("remove.force"), px_size(13.), t.text)),
        )
        .into_any_element()
}

fn field_label(s: &str, t: &Theme) -> Div {
    label(s.to_owned(), px_size(12.), t.muted)
}

/// Field 0 is the first line (path, title or reason), field 1 the description.
fn row(app: &mut Shell, which: usize, cx: &mut Context<Shell>) -> AnyElement {
    let t = app.theme;
    let field = if which == 0 { app.sheet_title.clone() } else { app.sheet_desc.clone() };
    div().w_full().px_2().py_1().rounded_lg().border_1().border_color(t.line).bg(t.panel).on_key_up(cx.listener(|this, _: &KeyUpEvent, _, cx| this.sync_sheet_fields(cx))).child(field).into_any_element()
}

/// A field with an id, so the real-event tests can click it and type. `which` is 0 for the
/// first line and 1 for the second.
fn field_row(app: &mut Shell, which: usize, id: &'static str, cx: &mut Context<Shell>) -> AnyElement {
    let t = app.theme;
    let field = if which == 0 { app.sheet_title.clone() } else { app.sheet_desc.clone() };
    div().id(ElementId::Name(id.into())).debug_selector(move || id.to_owned()).w_full().px_2().py_1().rounded_lg().border_1().border_color(t.line).bg(t.panel).on_key_up(cx.listener(|this, _: &KeyUpEvent, _, cx| this.sync_sheet_fields(cx))).child(field).into_any_element()
}

/// The New bot sheet: the project's roles, a model the same chooser offers, a one-line goal
/// and the name. The goal is one optional line: the bot may start without one and a person may
/// set or clear it later through the API or the CLI, so nothing here refuses it. The name may
/// be refused by the server (it is unique per project) and its words are shown as they came.
fn new_bot_body(app: &mut Shell, project: &str, role: &str, model: &str, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let project_view = app.state.project(project).cloned();
    let roles = project_view.as_ref().map(|p| p.bot_roles()).unwrap_or_else(|| vec![role.to_owned()]);
    let shown_role = roles.first().cloned().unwrap_or_else(|| role.to_owned());
    let origin = match project_view.as_ref().map(|p| p.bot_role_origin()) {
        Some(crate::model::BotRoleSource::ProjectFile(file)) => strings::tf("bot.role_source_project", &[("file", &file)]),
        _ => strings::t("bot.role_source_builtin").to_owned(),
    };
    let chosen = shown_role.clone();
    let role_row = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(field_label(strings::t("bot.role"), t))
        .child(
            div()
                .id(ElementId::Name(format!("bot-role-{shown_role}").into()))
                .debug_selector({
                    let role = shown_role.clone();
                    move || format!("bot-role-{role}")
                })
                .px_3()
                .py_1()
                .rounded_full()
                .border_1()
                .border_color(t.accent)
                .bg(t.tint(t.accent, 0.12))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::BotRole(chosen.clone()), cx)))
                .child(label(shown_role, px(12.), t.accent)),
        )
        .child(label(origin, px(12.), t.muted).whitespace_normal())
        .child(label(strings::t("bot.role_hint"), px(12.), t.muted).whitespace_normal());
    let choices = crate::models::choices(&[], &app.state.models, Some(model));
    let mut model_row = div().flex().flex_col().gap_2().child(field_label(strings::t("bot.model"), t)).child(div().flex().flex_wrap().gap_2());
    if choices.is_empty() {
        model_row = model_row.child(label(strings::t("bot.no_models"), px(12.), t.muted).whitespace_normal());
    }
    for m in choices {
        let on = model == m.id;
        let chosen = m.id.clone();
        model_row = model_row.child(
            div()
                .id(ElementId::Name(format!("bot-model-{}", m.id).into()))
                .debug_selector({
                    let id = m.id.clone();
                    move || format!("bot-model-{id}")
                })
                .px_3()
                .py_1()
                .rounded_full()
                .border_1()
                .border_color(if on { t.accent } else { t.line })
                .bg(if on { t.tint(t.accent, 0.12) } else { t.bg })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::BotModel(chosen.clone()), cx)))
                .child(mono(m.id).text_color(if on { t.accent } else { t.text })),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(role_row)
        .child(model_row)
        .child(field_label(strings::t("bot.goal"), t))
        .child(field_row(app, 0, "bot-goal", cx))
        .child(label(strings::t("bot.goal_hint"), px(12.), t.muted).whitespace_normal())
        .child(field_label(strings::t("bot.name"), t))
        .child(field_row(app, 1, "bot-name", cx))
        .child(label(strings::t("bot.name_hint"), px(12.), t.muted).whitespace_normal())
        .into_any_element()
}

fn workflow_picker(app: &mut Shell, current: Option<String>, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let workflows = app.state.selected_project().map(|p| p.workflows()).unwrap_or_default();
    let mut row = div().flex().flex_col().gap_2().child(field_label(strings::t("task.new_workflow"), t)).child(div().flex().flex_wrap().gap_2());
    for w in workflows {
        let on = current.as_deref() == Some(w.key.as_str());
        let key = w.key.clone();
        let title: SharedString = if w.asks_approval() { format!("{} · {}", w.key, strings::t("task.approve_hint")).into() } else if w.definition == "builtin.land-only" { format!("{} · {}", w.key, strings::t("chat.land_why")).into() } else { w.key.clone().into() };
        row = row.child(
            div()
                .id(ElementId::Name(format!("wf-{}", w.key).into()))
                .px_3()
                .py_1()
                .rounded_full()
                .border_1()
                .border_color(if on { t.accent } else { t.line })
                .bg(if on { t.tint(t.accent, 0.12) } else { t.bg })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(Sheet::NewTask { workflow, .. }) = this.state.sheet.as_mut() {
                        *workflow = Some(key.clone());
                    }
                    cx.notify();
                }))
                .child(label(title, px_size(12.), if on { t.accent } else { t.text }).line_clamp(2)),
        );
    }
    row.into_any_element()
}

impl Shell {
    /// The sheet's text fields into state, so submit sees what was typed.
    pub fn sync_sheet_fields(&mut self, cx: &mut Context<Self>) {
        let a = self.sheet_title.read(cx).text();
        let b = self.sheet_desc.read(cx).text();
        if let Some(sheet) = self.state.sheet.as_mut() {
            match sheet {
                Sheet::AddProject { path, .. } => *path = a,
                Sheet::NewTask { title, desc, .. } | Sheet::Land { title, desc, .. } => {
                    *title = a;
                    *desc = b;
                }
                // The bot sheet's first field is the goal, the second the name.
                Sheet::NewBot { goal, name, .. } => {
                    *goal = a;
                    *name = b;
                }
                Sheet::Reject { reason, .. } => *reason = a,
                Sheet::ConfirmEnd { .. } | Sheet::ConfirmDelete { .. } | Sheet::ConfirmFullAccess { .. } | Sheet::RemoveProject { .. } | Sheet::Settings { .. } | Sheet::ConfirmQuit | Sheet::Picture { .. } => {}
            }
        }
    }

    /// Prefill the fields when a sheet opens and focus the first one.
    pub fn prefill_sheet_fields(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = self.state.sheet.clone() else { return };
        if let Sheet::Settings { section: SettingsSection::Bots } = &sheet {
            self.sync_threshold_field(cx);
            return;
        }
        let (a, b) = match &sheet {
            Sheet::AddProject { path, .. } => (path.clone(), String::new()),
            Sheet::NewTask { title, desc, .. } | Sheet::Land { title, desc, .. } => (title.clone(), desc.clone()),
            Sheet::NewBot { goal, name, .. } => (goal.clone(), name.clone()),
            Sheet::Reject { reason, .. } => (reason.clone(), String::new()),
            Sheet::ConfirmEnd { .. } | Sheet::ConfirmDelete { .. } | Sheet::ConfirmFullAccess { .. } | Sheet::RemoveProject { .. } | Sheet::Settings { .. } | Sheet::ConfirmQuit | Sheet::Picture { .. } => return,
        };
        self.sheet_title.update(cx, |f, cx| f.set_text(&a, cx));
        self.sheet_desc.update(cx, |f, cx| f.set_text(&b, cx));
        let handle = self.sheet_title.read(cx).focus_handle.clone();
        // Focus on the next frame, once the sheet is on screen.
        self.focus_first_field = Some(handle);
    }

    pub fn sync_threshold_field(&mut self, cx: &mut Context<Self>) {
        if self.state.reopen_at.is_some() {
            return;
        }
        let text = self.state.reopen_at_text();
        self.settings_threshold.update(cx, |f, cx| {
            if f.text() != text {
                f.set_text(&text, cx);
            }
        });
    }

}

#[allow(dead_code)]
fn px_size(v: f32) -> Pixels {
    px(v)
}
