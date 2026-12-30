fn said_in(h: &mut Harness, area: Bounds<Pixels>, needle: &str) -> Option<Bounds<Pixels>> {
    h.painted().into_iter().find(|p| p.text.contains(needle) && p.bounds.top() >= area.top() - px(1.) && p.bounds.bottom() <= area.bottom() + px(1.)).map(|p| p.bounds)
}

#[gpui::test]
fn the_verdict_band_answers_first_and_the_blocking_finding_is_below_it(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-verdict", W, H);
    open_waiting_task(&mut h);

    let band = h.bounds("task-verdict");
    let tabbar = h.bounds("task-tabbar");
    let body = h.bounds("task-body");
    assert_eq!(band.size.height, px(92.), "a waiting task has the attention band: {band:?}");
    assert!(band.top() >= px(0.) && band.bottom() <= px(H), "the band is wholly visible: {band:?}");
    assert!(band.bottom() <= tabbar.top() + px(1.), "the tab bar is under the band: band {band:?} tab bar {tabbar:?}");
    assert!(tabbar.bottom() <= body.top() + px(1.), "the pane scrolls under the tab bar: tab bar {tabbar:?} body {body:?}");

    let title = h.bounds("task-title");
    let sentence = h.bounds("task-state");
    let first_metric = h.bounds("metric-time");
    let first_tab = h.bounds("task-tab-spec");
    let id = h.bounds("task-id");
    for (what, b) in [("the sentence", sentence), ("the id", id), ("the first figure", first_metric), ("the first tab", first_tab)] {
        assert!((b.left() - title.left()).abs() <= px(1.), "{what} starts on the title's left edge: {what} {b:?} title {title:?}");
    }
    assert!(((title.top() - sentence.bottom()) - px(4.)).abs() <= px(0.5), "sentence → title is 4 px: sentence {sentence:?} title {title:?}");
    assert!(((id.top() - title.bottom()) - px(2.)).abs() <= px(0.5), "title → id is 2 px: title {title:?} id {id:?}");
    assert!(((first_metric.top() - id.bottom()) - px(8.)).abs() <= px(0.5), "id → figures is 8 px: id {id:?} figure {first_metric:?}");
    assert!(sentence.top() >= band.top() + px(3.) && sentence.top() <= band.top() + px(5.), "the standing line is the band's first line: {sentence:?} band {band:?}");

    let s0 = h.bounds("task-state-0");
    let s1 = h.bounds("task-state-1");
    let s2 = h.bounds("task-state-2");
    let waiting = text_in(&mut h, band, "Waiting for you").unwrap_or_else(|| panic!("the wait is drawn first:\n{}", h.text_snapshot()));
    assert!(waiting.left() >= s0.left() - px(1.) && waiting.right() <= s0.right() + px(1.), "the first segment is the wait: {waiting:?} first {s0:?}");
    let said = text_in(&mut h, band, strings::t("task.state.review_blocking")).expect("the blocker follows the wait");
    assert!(said.left() >= s1.left() - px(1.) && said.right() <= s1.right() + px(1.), "the second segment is the blocker: said {said:?} second {s1:?}");
    assert!(said.left() > waiting.right(), "the evidence follows the wait: {waiting:?} {said:?}");
    let needed = texts_at(&mut h, "task-state-2");
    assert!(needed.iter().any(|t| t == &strings::t("task.state.needed_continue")), "the line ends with what is needed: {needed:?}");
    assert!(h.bounds_or_none("task-state-3").is_none(), "standing, evidence, what is needed: no fourth segment: {s2:?}\n{}", h.text_snapshot());
    assert!(!h.has_text("checks passed"), "the checks fact is the Checks tab's, not the sentence's:\n{}", h.text_snapshot());

    let cells = ["metric-time", "metric-model", "metric-tokens"];
    assert!(h.bounds_or_none("metric-rounds").is_none(), "the round is said once on the page, by the round that runs: the figures do not count it a second way");
    let mut boxes = Vec::new();
    for id in cells {
        let cell = h.bounds(id);
        assert!(cell.top() >= band.top() - px(1.) && cell.bottom() <= band.bottom() + px(1.), "{id} is in the band: {cell:?} band {band:?}");
        boxes.push(cell);
    }
    for pair in boxes.windows(2) {
        assert!(pair[0].left() < pair[1].left(), "the figures are in order: {:?}", boxes);
        assert!((pair[0].center().y - pair[1].center().y).abs() <= px(1.), "the figures share one row: {:?}", boxes);
    }
    let row_center = boxes[0].center().y;
    for id in ["metric-model-rule", "metric-tokens-rule"] {
        let rule = h.bounds(id);
        assert_eq!(rule.size.height, px(12.), "{id} is a 12 px rule: {rule:?}");
        assert!((rule.center().y - row_center).abs() <= px(1.), "{id} is centred on the figures' row: {rule:?} row {row_center:?}");
    }

    let card = h.bounds("task-needs-findings");
    assert!(card.top() >= band.bottom() - px(1.), "the findings card is under the band: card {card:?} band {band:?}");
    assert!(card.bottom() <= tabbar.top() + px(1.), "the findings card is above the tab bar: card {card:?} tab bar {tabbar:?}");
    let headline = h.text_bounds("The drag writes the width on every move").unwrap_or_else(|| panic!("the blocking finding's title is drawn:\n{}", h.text_snapshot()));
    let where_ = h.text_bounds("src/rail.rs:42").unwrap_or_else(|| panic!("the blocking finding's file:line is drawn:\n{}", h.text_snapshot()));
    for (what, b) in [("the blocking finding's title", headline), ("its file:line", where_)] {
        assert!(b.top() >= card.top() - px(1.) && b.bottom() <= card.bottom() + px(1.), "{what} is in the needs-you card: {b:?} card {card:?}");
        assert!(b.top() >= band.bottom() - px(1.) && b.bottom() <= tabbar.top() + px(1.), "{what} is between the band and the tab bar: {b:?}");
    }
    assert!((headline.top() - where_.top()).abs() <= px(2.), "the title and file:line are on the finding's row: title {headline:?} where {where_:?}");
    assert!(headline.left() < where_.left(), "the title comes before its file:line: title {headline:?} where {where_:?}");
}

#[gpui::test]
fn the_action_button_sits_on_the_standing_line(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-action-line", W, H);
    open_waiting_task(&mut h);
    let line = h.bounds("task-state");
    let action = h.bounds("task-continue");
    assert!((action.center().y - line.center().y).abs() <= px(2.), "the action's centre is the standing line's: action {action:?} line {line:?}");
}

fn band_height(attention: bool, lines: u32) -> Pixels {
    let (least, _) = sandbar_ui::ui::kit::band_metrics(attention);
    least.max((if attention { px(71.) } else { px(47.) }) + sandbar_ui::ui::kit::LINE_BODY * lines as f32)
}

#[gpui::test]
fn the_band_is_92_for_a_waiting_task_and_68_for_a_quiet_one_and_grows_a_line_per_wrapped_title_line(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-band-heights", W, H);
    open_waiting_task(&mut h);
    assert_eq!(h.bounds("task-verdict").size.height, px(92.), "a waiting task whose title fits its line: the attention band");
    let long = "Control plane adopts the gateway's rows: a token names its bot, a round's record says which source ran it, totals come from the rows and a disagreement with the agent's usage is recorded";
    h.fake.update_task("t-waiting", |t| t["title"] = json!(long));
    h.tick();
    let (band, title) = (h.bounds("task-verdict"), h.bounds("task-title"));
    let lines = (title.size.height / sandbar_ui::ui::kit::LINE_BODY) as u32;
    assert!(lines >= 2, "a title longer than its line wraps on its own line rather than being cut: {title:?}");
    assert!((band.size.height - band_height(true, lines)).abs() <= px(1.), "the band grows by one line per wrapped line of the title, and by nothing else: band {band:?} title {title:?} lines {lines}");
    copies_whole_title(&mut h, long, "on the waiting task");
    h.resize(900., H);
    assert!(h.bounds("task-verdict").size.height >= px(92.), "the band is never shorter than the attention band, however narrow the window");

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-running".into())));
    h.pump();
    let (band, title) = (h.bounds("task-verdict"), h.bounds("task-title"));
    let lines = (title.size.height / sandbar_ui::ui::kit::LINE_BODY) as u32;
    assert!((band.size.height - band_height(false, lines)).abs() <= px(1.), "a working task at 900 px: the quiet band, grown only by the lines its title wraps to: band {band:?} title {title:?} lines {lines}");
    h.resize(W, H);
    assert_eq!(h.bounds("task-verdict").size.height, px(68.), "still 68 at 1440 px wide, the title on one line");
    let band_texts = texts_at(&mut h, "task-verdict");
    assert!(!band_texts.iter().any(|t| t == strings::t("cost.time")), "the quiet band has no figures: {band_texts:?}");
}

#[gpui::test]
fn a_working_task_with_a_red_check_has_the_attention_band(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-working-red", W, H);
    open_running_task(&mut h);
    assert_eq!(h.bounds("task-verdict").size.height, px(68.), "nothing wrong: the quiet band");
    h.fake.update_task("t-running", |t| {
        t["approval"] = json!({
            "required": true, "waiting": false, "changes": [],
            "verifications": [{"id": "no-secrets", "repo": "app", "status": "red", "error": "one line"}]
        });
    });
    h.tick();
    let band = h.bounds("task-verdict");
    assert_eq!(band.size.height, px(92.), "a red check is something wrong: the attention band: {band:?}");
    let card = h.bounds("task-needs-checks");
    assert!(card.bottom() <= h.bounds("task-tabbar").top() + px(1.), "the red check's card is above the tab bar");
}

#[gpui::test]
fn a_landed_task_opens_on_its_answer_with_only_reopen(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-landed", W, H);
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-done".into())));
    h.pump();

    let band = h.bounds("task-verdict");
    assert_eq!(band.size.height, px(68.), "a landed task has the quiet band: {band:?}");
    let first = text_in(&mut h, band, strings::t("task.state.done")).unwrap_or_else(|| panic!("the answer is done:\n{}", h.text_snapshot()));
    let s0 = h.bounds("task-state-0");
    assert!(first.left() >= s0.left() - px(1.) && first.right() <= s0.right() + px(1.), "done is the line's first segment: said {first:?} first {s0:?}");
    assert!(text_in(&mut h, band, "Approved by you").is_some() && text_in(&mut h, band, strings::t("task.state.needed_nothing")).is_some(), "who signed and that nothing is needed follow: {}", h.text_snapshot());
    assert!(h.bounds_or_none("metric-time").is_none(), "the quiet band carries no figures:\n{}", h.text_snapshot());

    assert_only_pane(&mut h, TaskPane::Changes);

    let texts = h.texts();
    assert!(texts.iter().any(|t| t == strings::t("task.reopen")), "a landed task offers reopen: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.approve")), "…and no approve: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.reject")), "…and no reject: {texts:?}");
}

#[gpui::test]
fn a_stop_after_a_red_check_says_so_and_lists_the_checks(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-red", W, H);
    let reason = "a red check: no-secrets failed";
    h.fake.push_red_check_task("t-red", "harbor", reason);
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-red".into())));
    h.pump();

    let band = h.bounds("task-verdict");
    assert_eq!(band.size.height, px(92.), "a stop has the attention band: {band:?}");
    let said = strings::tf("task.state.stopped", &[("reason", reason)]);
    let first = text_in(&mut h, band, &said).unwrap_or_else(|| panic!("the stop is the line's first segment:\n{}", h.text_snapshot()));
    let s0 = h.bounds("task-state-0");
    assert!(first.left() >= s0.left() - px(1.) && first.right() <= s0.right() + px(1.), "the stop is the first segment: said {first:?} first {s0:?}");
    let s1 = h.bounds("task-state-1");
    assert!(text_in(&mut h, s1, strings::t("task.state.needed_nothing")).is_some(), "nothing is needed follows the stop: {}", h.text_snapshot());
    assert!(h.bounds_or_none("task-state-2").is_none(), "the stop and what is needed are the whole line: {}\n{}", h.text_snapshot(), format!("{s0:?}"));

    let card = h.bounds("task-needs-checks");
    let tabbar = h.bounds("task-tabbar");
    assert!(card.bottom() <= tabbar.top() + px(1.), "the checks card is above the tab bar: {card:?} tab bar {tabbar:?}");
    let red = text_in(&mut h, card, "no-secrets").expect("the red check is listed by name in the card");
    let why = text_in(&mut h, card, "the built-in tool panicked on a multibyte character").expect("the red check carries its reason in the card");
    assert!(red.top() >= card.top() - px(1.) && why.bottom() <= card.bottom() + px(1.), "the check and its reason are in the card: check {red:?} reason {why:?} card {card:?}");

    assert_only_pane(&mut h, TaskPane::Checks);
    let pane = h.bounds("task-pane-checks");
    let no_secrets = text_in(&mut h, pane, "no-secrets").expect("the red check has a row");
    let control = text_in(&mut h, pane, "control-tests").expect("the green check has a row");
    assert!(no_secrets.top() < control.top(), "the failing one comes first: {no_secrets:?} {control:?}");
    let repo = text_in(&mut h, pane, "sandbar").expect("the row names its repository");
    let failed = text_in(&mut h, pane, strings::t("step.stopped")).expect("the row says stopped");
    assert!(failed.left() > repo.left(), "the word follows the repository: {repo:?} {failed:?}");

    h.click("task-tab-steps");
    assert_only_pane(&mut h, TaskPane::Steps);
    let steps = h.bounds("task-pane-steps");
    let checks = text_in(&mut h, steps, strings::t("step.timeline.checks")).expect("the timeline names the check stage");
    let mark = h.mark_bounds("timeline-current").unwrap_or_else(|| panic!("the marker is on the check that broke:\n{}", h.text_snapshot()));
    assert!(mark.right() <= checks.left() + px(1.) && (mark.center().y - checks.center().y).abs() <= px(3.), "the marker sits before Checks, on its row: {mark:?} {checks:?}");

    let texts = h.texts();
    assert!(texts.iter().any(|t| t == strings::t("task.reopen")), "a stopped task offers reopen: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.approve")), "…and no approve: {texts:?}");
}

#[gpui::test]
fn the_action_row_continues_a_stopped_round_approves_a_clean_review_and_offers_nothing_while_reworking(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-actions", W, H);
    let stall = "stalled for 300 s: no model call or tool result";
    h.fake.push_stalled_task("t-stalled", "harbor", stall);
    h.fake.push_clean_task("t-clean", "harbor");
    h.fake.push_reworking_task("t-rework", "harbor");
    h.tick();

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-stalled".into())));
    h.pump();
    let band = h.bounds("task-verdict");
    let said = said_in(&mut h, band, stall).unwrap_or_else(|| panic!("the stall is said first, in the control plane's words:\n{}", h.text_snapshot()));
    let s0 = h.bounds("task-state-0");
    assert!(said.left() >= s0.left() - px(1.) && said.right() <= s0.right() + px(1.), "the stop is the first segment: said {said:?} first {s0:?}");
    assert!(h.has_text(&strings::tf("task.state.stopped", &[("reason", stall)])), "it is said as a stop, with its reason: {}", h.text_snapshot());
    let s1 = h.bounds("task-state-1");
    assert!(text_in(&mut h, s1, strings::t("task.state.needed_continue")).is_some(), "the line ends with what is needed: {}", h.text_snapshot());
    let texts = task_texts(&mut h);
    assert!(texts.iter().any(|t| t == strings::t("task.continue")), "a stalled round offers continue: {texts:?}");
    assert!(texts.iter().any(|t| t == strings::t("task.reject")), "…and reject: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.approve")), "…and no approve, the button that used to close a stalled task: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.cancel")), "…and nothing it cannot do: {texts:?}");
    let do_ = h.bounds("task-continue");
    let reject = h.bounds("task-reject");
    for (what, b) in [("continue", do_), ("reject", reject)] {
        assert!(b.top() >= band.top() - px(1.) && b.bottom() <= band.bottom() + px(1.), "{what} is on the band's row: {b:?} band {band:?}");
    }
    assert!(reject.right() <= do_.left() + px(1.), "reject is the quieter one, to the left of continue: reject {reject:?} continue {do_:?}");
    h.click("task-continue");
    let requests = h.fake.requests();
    assert!(requests.iter().any(|r| r == "POST /v1/tasks/t-stalled/continue"), "the click sends the continue: {requests:?}");
    assert!(!requests.iter().any(|r| r == "POST /v1/tasks/t-stalled/approve"), "and never an approval: {requests:?}");

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-clean".into())));
    h.pump();
    let texts = task_texts(&mut h);
    assert!(texts.iter().any(|t| t == strings::t("task.approve")), "a clean review offers approve: {texts:?}");
    assert!(texts.iter().any(|t| t == strings::t("task.reject")), "…and reject: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.continue")), "…and no continue, nothing stopped: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.cancel")), "…and nothing it cannot do: {texts:?}");
    let approve = h.bounds("task-approve");
    let reject = h.bounds("task-reject");
    assert!(reject.right() <= approve.left() + px(1.), "reject is to the left of approve: reject {reject:?} approve {approve:?}");
    h.click("task-approve");
    let requests = h.fake.requests();
    assert!(requests.iter().any(|r| r == "POST /v1/tasks/t-clean/approve"), "the click sends the approval: {requests:?}");

    open_waiting_task(&mut h);
    let band = h.bounds("task-verdict");
    let texts = task_texts(&mut h);
    assert!(texts.iter().any(|t| t == strings::t("task.continue")), "a blocking review at the limit offers continue: {texts:?}");
    assert!(texts.iter().any(|t| t == strings::t("task.reject")), "…and reject: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.approve")), "…and no approve while a finding blocks: {texts:?}");
    let review = h.bounds("task-needs-findings");
    assert!(review.top() >= band.bottom() - px(1.), "the blocking finding is still under the band: review {review:?} band {band:?}");

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-rework".into())));
    h.pump();
    let texts = task_texts(&mut h);
    for word in ["task.approve", "task.continue", "task.reject"] {
        assert!(!texts.iter().any(|t| t == strings::t(word)), "a rework round offers no {word}: {texts:?}");
    }
    assert!(texts.iter().any(|t| t == strings::t("task.cancel")), "only the cancel it can take: {texts:?}");

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-running".into())));
    h.pump();
    let texts = task_texts(&mut h);
    assert!(!texts.iter().any(|t| t == strings::t("task.approve")), "a running task has no approve: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.continue")), "…and no continue: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.reject")), "…and no reject: {texts:?}");
    assert!(texts.iter().any(|t| t == strings::t("task.cancel")), "it has the cancel it can take: {texts:?}");
    h.click("task-cancel");
    let requests = h.fake.requests();
    assert!(requests.iter().any(|r| r == "POST /v1/tasks/t-running/cancel"), "the click sent the cancel: {requests:?}");
    assert!(!requests.iter().any(|r| r == "POST /v1/tasks/t-running/approve"), "and never an approval: {requests:?}");
}

#[gpui::test]
fn the_action_row_continues_a_round_that_died_on_the_providers_quota_and_offers_no_approve(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-quota", W, H);
    let reset_at = "2026-12-04 06:26:18";
    let reason = h.fake.push_quota_task("t-quota", "harbor", reset_at);
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-quota".into())));
    h.pump();

    let band = h.bounds("task-verdict");
    let said = said_in(&mut h, band, &reason).unwrap_or_else(|| panic!("the stop is said first, in the control plane's words:\n{}", h.text_snapshot()));
    let s0 = h.bounds("task-state-0");
    assert!(said.left() >= s0.left() - px(1.) && said.right() <= s0.right() + px(1.), "the stop is the first segment: said {said:?} first {s0:?}");
    assert!(reason.contains("the model provider's usage limit, which resets at 2026-12-04 06:26:18"), "{reason}");
    let needed = text_in(&mut h, band, strings::t("task.state.needed_continue")).expect("what is needed follows the stop");
    assert!(needed.left() > said.right(), "what is needed follows the stop: said {said:?} needed {needed:?}");

    let texts = task_texts(&mut h);
    assert!(texts.iter().any(|t| t == strings::t("task.continue")), "a round that failed on the provider offers continue: {texts:?}");
    assert!(texts.iter().any(|t| t == strings::t("task.reject")), "…and reject: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.approve")), "…and no approve, the button that would have landed a round that never reported: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.cancel")), "…and nothing it cannot do: {texts:?}");
    let do_ = h.bounds("task-continue");
    let reject = h.bounds("task-reject");
    for (what, b) in [("continue", do_), ("reject", reject)] {
        assert!(b.top() >= band.top() - px(1.) && b.bottom() <= band.bottom() + px(1.), "{what} is on the band's row: {b:?} band {band:?}");
    }
    assert!(reject.right() <= do_.left() + px(1.), "reject is the quieter one, to the left of continue: reject {reject:?} continue {do_:?}");

    h.click("task-continue");
    let requests = h.fake.requests();
    assert!(requests.iter().any(|r| r == "POST /v1/tasks/t-quota/continue"), "the click sends the continue: {requests:?}");
    assert!(!requests.iter().any(|r| r == "POST /v1/tasks/t-quota/approve"), "and never an approval: {requests:?}");
}

#[gpui::test]
fn a_rebase_conflict_wait_offers_continue_and_its_click_sends_it(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-rebase", W, H);
    let reason = "rebase conflict on main (onto 73fcef7): ui/core/src/strings.rs; the worktree was restored to the approved commit c636f1e (cause: rebase)";
    h.fake.update_task("t-waiting", |t| {
        t["approval"]["waiting_for"] = json!("rebase");
        t["approval"]["reason"] = json!(reason);
    });
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-waiting".into())));
    h.pump();

    assert!(h.bounds_or_none("task-continue").is_some(), "a rebase conflict offers continue");
    assert!(h.bounds_or_none("task-reject").is_some(), "…and reject");
    assert!(h.bounds_or_none("task-approve").is_none(), "…and no approve, which can only meet the same conflict");

    h.click("task-continue");
    let requests = h.fake.requests();
    assert!(requests.iter().any(|r| r == "POST /v1/tasks/t-waiting/continue"), "the click sends the continue: {requests:?}");
    assert!(!requests.iter().any(|r| r == "POST /v1/tasks/t-waiting/approve"), "and never an approval: {requests:?}");
}

#[gpui::test]
fn an_interrupted_round_resuming_says_so_and_offers_no_approve(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-resuming", W, H);
    h.fake.push_resuming_task("t-resuming", "harbor", 2, 3);
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-resuming".into())));
    h.pump();

    let band = h.bounds("task-verdict");
    let words = "Interrupted · resuming (attempt 2 of 3)";
    let in_band = strings::tf("task.state.resuming_attempt", &[("attempt", "2"), ("limit", "3")]);
    let said = text_in(&mut h, band, in_band.as_str()).unwrap_or_else(|| panic!("the resuming words are in the band:\n{}", h.text_snapshot()));
    assert!(!texts_in(&mut h, band).iter().any(|t| t.contains("Interrupted")), "the band says the attempt beside running, never interrupted beside running: {}", h.text_snapshot());
    let s1 = h.bounds("task-state-1");
    assert!(said.left() >= s1.left() - px(1.) && said.right() <= s1.right() + px(1.), "they are the evidence, after the standing: said {said:?} second {s1:?}");
    let running = text_in(&mut h, band, strings::t("task.state.running")).unwrap_or_else(|| panic!("the line still says the task runs:\n{}", h.text_snapshot()));
    let s0 = h.bounds("task-state-0");
    assert!(running.left() >= s0.left() - px(1.) && running.right() <= s0.right() + px(1.) && running.left() < said.left(), "running comes first: {running:?} {said:?}");
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == strings::t("task.cancel")), "a resuming round has the cancel a person may still make: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.approve")), "…and no approve: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.reject")), "…and no reject: {texts:?}");
    let before = h.fake.requests().len();
    let cancel = h.bounds("task-cancel");
    h.click_at(point(cancel.left() - px(60.), cancel.center().y));
    let requests_after = h.fake.requests()[before..].to_vec();
    assert!(!requests_after.iter().any(|r| r.contains("/approve") || r.contains("/reject")), "nothing was approved or rejected: {requests_after:?}");

    h.fake.set_session_tasks_created("s-kelp", &["t-resuming"]);
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Chat));
    open_session(&mut h, "s-kelp");
    let card = h.read(|s| s.state.tasks.get("harbor").map(|ts| ts.iter().find(|t| t.id == "t-resuming").map(|t| t.resuming).flatten()).flatten());
    assert_eq!(card, Some(sandbar_ui::model::Resuming { attempt: 2, limit: 3 }), "the listed task carries the resuming attempt");
    let pane = h.bounds("chat-pane");
    let line = text_in(&mut h, pane, &strings::tf("chat.strip_row", &[("title", "Resume the divider work"), ("state", words)])).unwrap_or_else(|| panic!("the strip lists the session's open task:\n{}", h.text_snapshot()));
    let chips = h.text_bounds_all(words);
    assert_eq!(chips.len(), 1, "the words are said once in the chat, in the strip: {chips:?}\n{}", h.text_snapshot());
    assert_eq!(chips[0], line, "the strip's row carries the words");
    assert!(!h.has_text("Opened task"), "the standing card gallery is gone:\n{}", h.text_snapshot());
}
