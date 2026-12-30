use std::sync::Arc;

use super::*;

pub const POLL_EVERY: Duration = Duration::from_millis(250);
pub const WAIT_AFTER_UP: Duration = Duration::from_secs(60);
pub const SAID_SHOWN: usize = 6;
pub const PROJECTS_LOADED: u8 = 1;
pub const STATUS_LOADED: u8 = 2;
pub const FIRST_LOAD_IN: u8 = PROJECTS_LOADED | STATUS_LOADED;

pub struct Starting {
    pub said: Vec<String>,
    pub failed: Option<Failed>,
    pub answered: bool,
    pub loaded: u8,
    pub run: Arc<crate::ui::stack::Run>,
    pub rediscover: bool,
}

pub struct Failed {
    pub heading: String,
    pub lines: Vec<String>,
}

pub fn shown(app: &Shell) -> bool {
    app.starting.is_some()
}

pub fn waits_for_the_stack(app: &Shell, action: &Msg) -> bool {
    app.starting.as_ref().is_some_and(|s| !s.answered) && matches!(action, Msg::Start | Msg::Tick)
}

pub fn first_load_answered(app: &mut Shell, action: &Msg) {
    if let Some(starting) = app.starting.as_mut().filter(|s| s.answered) {
        match action {
            Msg::ProjectsLoaded(_) => starting.loaded |= PROJECTS_LOADED,
            Msg::StatusLoaded(..) => starting.loaded |= STATUS_LOADED,
            _ => {}
        }
    }
}

pub fn show_shell_once_loaded(app: &mut Shell, cx: &mut Context<Shell>) {
    if app.starting.as_ref().is_some_and(|s| s.answered && s.loaded == FIRST_LOAD_IN) {
        app.starting = None;
        cx.notify();
    }
}

pub fn body(app: &mut Shell, cx: &mut Context<Shell>) -> AnyElement {
    let t = app.theme;
    let Some(starting) = app.starting.as_ref() else { return div().into_any_element() };
    let column = div().flex_1().min_h_0().flex().flex_col().items_center().justify_center().gap_2().px(px(48.)).pb(px(48.)).id("start-screen").debug_selector(|| "start-screen".into());
    let newest_said = starting.said.iter().rev().take(SAID_SHOWN).map(|l| squeeze(l)).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>();
    let Some(failed) = &starting.failed else {
        return column
            .child(label(strings::t("start.title"), px_size(15.), t.text).font_weight(FontWeight::SEMIBOLD))
            .children(newest_said.into_iter().map(|l| mono(l).text_color(t.muted)))
            .into_any_element();
    };
    column
        .child(label(failed.heading.clone(), px_size(15.), t.text).font_weight(FontWeight::SEMIBOLD).text_center())
        .children(failed.lines.iter().map(|l| mono(squeeze(l)).text_color(t.muted)))
        .child(
            div().flex().items_center().gap_2().mt_3()
                .child(primary(strings::t("start.retry"), &t).debug_selector(|| "start-retry".into()).on_click(cx.listener(|app, _, _, cx| app.retry_stack(cx))))
                .child(button(strings::t("quit.confirm"), &t).debug_selector(|| "start-quit".into()).on_click(cx.listener(|app, _, _, cx| app.quit_requested(cx)))),
        )
        .into_any_element()
}

fn squeeze(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Shell {
    pub fn start_stack(&mut self, rediscover: bool, cx: &mut Context<Self>) {
        let Some(cli) = self.stack.clone() else { return };
        let run = Arc::new(crate::ui::stack::Run::default());
        self.starting = Some(Starting { said: Vec::new(), failed: None, answered: false, loaded: 0, run: run.clone(), rediscover });
        cx.notify();
        let (tx, rx) = futures::channel::mpsc::unbounded::<crate::ui::stack::Said>();
        std::thread::spawn(move || crate::ui::stack::run_up(&cli, run, tx));
        cx.spawn(async move |this, cx| {
            let mut heard = futures::StreamExt::fuse(rx);
            while let Some(one) = futures::StreamExt::next(&mut heard).await {
                if this.update(cx, |app, cx| app.starting_heard(one, cx)).is_err() {
                    return;
                }
            }
            let Some(client) = this.update(cx, |app, cx| app.starting_up_over(cx)).ok().flatten() else { return };
            let until = Instant::now() + WAIT_AFTER_UP;
            loop {
                let probe = client.clone();
                if cx.background_executor().spawn(async move { probe.answers(crate::ui::stack::PROBE) }).await {
                    break;
                }
                if Instant::now() >= until {
                    let _ = this.update(cx, |app, cx| app.starting_unanswered(cx));
                    return;
                }
                cx.background_executor().timer(POLL_EVERY).await;
            }
            let _ = this.update(cx, |app, cx| app.starting_answered(cx));
        })
        .detach();
    }

    pub fn retry_stack(&mut self, cx: &mut Context<Self>) {
        let rediscover = self.starting.as_ref().is_some_and(|s| s.rediscover);
        self.start_stack(rediscover, cx);
    }

    pub fn stop_starting(&self) {
        if let Some(starting) = &self.starting {
            starting.run.stop();
        }
    }

    fn starting_heard(&mut self, one: crate::ui::stack::Said, cx: &mut Context<Self>) {
        let Some(starting) = self.starting.as_mut() else { return };
        if self.quitting {
            return;
        }
        match one {
            crate::ui::stack::Said::Line(line) => starting.said.push(line),
            crate::ui::stack::Said::Over(end) => match end {
                crate::ui::stack::End::Code(0) => {}
                crate::ui::stack::End::Code(code) => starting.failed = Some(failed(strings::tf("start.failed", &[("code", &code.to_string())]), &starting.said)),
                crate::ui::stack::End::Killed => starting.failed = Some(failed(strings::tf("start.failed", &[("code", "?")]), &starting.said)),
                crate::ui::stack::End::NotStarted(e) => starting.failed = Some(Failed { heading: strings::t("start.not_started").to_owned(), lines: vec![e] }),
            },
        }
        cx.notify();
    }

    fn starting_up_over(&mut self, _: &mut Context<Self>) -> Option<Client> {
        let starting = self.starting.as_mut()?;
        if starting.failed.is_some() || self.quitting {
            return None;
        }
        if starting.rediscover {
            let api = crate::api::discover_api();
            if api != self.client.base {
                self.client = Client::new(api);
            }
        }
        Some(self.client.clone())
    }

    fn starting_unanswered(&mut self, cx: &mut Context<Self>) {
        if let Some(starting) = self.starting.as_mut() {
            starting.failed = Some(failed(strings::t("start.unanswered").to_owned(), &starting.said));
            cx.notify();
        }
    }

    fn starting_answered(&mut self, cx: &mut Context<Self>) {
        if let Some(starting) = self.starting.as_mut() {
            starting.answered = true;
        }
        self.send(Msg::Start, cx);
    }
}

fn failed(heading: String, said: &[String]) -> Failed {
    Failed { heading, lines: crate::ui::stack::last_lines(&said.join("\n")) }
}
