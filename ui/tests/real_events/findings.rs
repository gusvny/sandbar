#[gpui::test]
fn clicking_a_blocking_finding_opens_the_spec_quote_and_the_reproduction(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-finding", W, H);
    open_waiting_task(&mut h);

    let quote = "The width is written once the drag ends, not on every move.";
    let reproduction = "Drag the divider 100 px";
    assert!(!h.has_text(quote), "the finding is one row on the first screen:\n{}", h.text_snapshot());
    assert!(!h.has_text(reproduction), "…and its reproduction is folded away:\n{}", h.text_snapshot());

    h.click("finding-t-waiting-1");

    let card = h.bounds("task-needs-findings");
    let line = h.text_bounds("The drag writes the width on every move").expect("the finding's row is still drawn");
    let says = h.text_bounds(strings::t("review.spec_quote")).expect("the quote's label is drawn");
    let q = h.text_bounds(quote).unwrap_or_else(|| panic!("the spec quote is open after the click:\n{}", h.text_snapshot()));
    let how = h.text_bounds(strings::t("review.reproduction")).expect("the reproduction's label is drawn");
    let r = h.text_bounds(reproduction).unwrap_or_else(|| panic!("the reproduction is open after the click:\n{}", h.text_snapshot()));
    assert!(says.top() >= line.bottom() - px(1.), "the spec label is under the finding's row: label {says:?} line {line:?}");
    assert!(q.top() >= says.bottom() - px(1.), "the spec quote is under its label: quote {q:?} label {says:?}");
    assert!(how.top() >= q.bottom() - px(1.), "the reproduction's label follows the quote: label {how:?} quote {q:?}");
    assert!(r.top() >= how.bottom() - px(1.), "the reproduction is under its label: reproduction {r:?} label {how:?}");
    for (what, b) in [("the spec quote", q), ("the reproduction", r)] {
        assert!(b.top() >= card.top() - px(1.) && b.bottom() <= card.bottom() + px(1.), "{what} opens inside the needs-you card: {b:?} card {card:?}");
    }

    h.click("finding-t-waiting-1");
    assert!(!h.has_text(quote), "a second click folds it again:\n{}", h.text_snapshot());
}

#[gpui::test]
fn the_steps_are_below_the_diff_and_folded(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-steps", W, H);
    open_waiting_task(&mut h);

    let agent = strings::t("step.agent");
    let verify = strings::t("step.verify");

    assert_only_pane(&mut h, TaskPane::Changes);
    assert!(h.bounds_or_none("task-changes").is_some(), "the changed files and the diff are the Changes pane");
    assert!(!h.has_text(agent), "the steps are not drawn until their tab is open:\n{}", h.text_snapshot());

    h.click("task-tab-steps");
    assert_only_pane(&mut h, TaskPane::Steps);
    let pane = h.bounds("task-pane-steps");
    let tabbar = h.bounds("task-tabbar");
    let head = h.bounds("task-steps");
    assert!(head.top() >= tabbar.bottom() - px(1.) && head.bottom() <= pane.bottom() + px(1.), "the steps' own header is in their pane: header {head:?} bar {tabbar:?} pane {pane:?}");

    let timeline: Vec<Bounds<Pixels>> = ["Worked", "Checks", "Review"].iter().filter_map(|s| h.text_bounds(s)).collect();
    assert_eq!(timeline.len(), 3, "the timeline names the stages:\n{}", h.text_snapshot());
    let mark = h.mark_bounds("timeline-current").unwrap_or_else(|| panic!("the marker is in the pane:\n{}", h.text_snapshot()));
    let approval = { let pane = h.bounds("task-pane-steps"); text_in(&mut h, pane, strings::t("step.timeline.approval")) }.expect("Approval is on the timeline");
    assert!(mark.right() <= approval.left() + px(1.) && (mark.center().y - approval.center().y).abs() <= px(3.), "the marker sits before Approval: {mark:?} {approval:?}");

    let painted = h.painted();
    let at = painted.iter().position(|p| p.text.trim() == agent).unwrap_or_else(|| panic!("the agent's step is drawn:\n{}", h.text_snapshot()));
    let after: Vec<&str> = painted.iter().skip(at + 1).take(3).map(|p| p.text.trim()).collect();
    assert!(after.iter().any(|t| *t == "3 s"), "the step's seconds are on its line: {after:?}");
    assert!(after.iter().any(|t| t.contains("1.20M in · 21.0k out")), "…and what it used: {after:?}");
    let verify_at = painted.iter().position(|p| p.text.trim() == verify).unwrap_or_else(|| panic!("the checks' step is drawn:\n{}", h.text_snapshot()));
    assert!(verify_at > at, "one step per line, in the order they ran: agent {at} checks {verify_at}");
}

#[gpui::test]
fn the_review_notes_are_folded_and_open_on_click(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-notes", W, 900.);
    open_waiting_task(&mut h);

    let note = "The grip could be two pixels wider";
    assert!(!h.has_text(note), "the note is folded away:\n{}", h.text_snapshot());
    assert!(h.has_text("1 note"), "the fold says how many there are:\n{}", h.text_snapshot());

    h.click("task-notes");
    assert!(h.has_text(note), "a click opens the notes:\n{}", h.text_snapshot());

    h.click("task-notes");
    assert!(!h.has_text(note), "a second click folds them again:\n{}", h.text_snapshot());
}

#[gpui::test]
fn the_latest_rounds_findings_come_first_and_the_earlier_ones_are_folded(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-earlier", W, H);
    open_waiting_task(&mut h);
    let title = "The drag writes the width on every move";
    let said = strings::tf("review.status.rereported", &[("n", "2")]);
    let (muted, text, bad) = h.read(|s| (s.theme.muted, s.theme.text, s.theme.bad));
    assert_ne!(muted, text);
    assert_ne!(muted, bad);

    let card = h.bounds("task-needs-findings");
    let current = h.text_bounds(title).unwrap_or_else(|| panic!("the latest round's blocker is on the first screen:\n{}", h.text_snapshot()));
    assert!(current.top() >= card.top() - px(1.) && current.bottom() <= card.bottom() + px(1.), "the current finding is in the card: {current:?} card {card:?}");
    let count = text_in(&mut h, card, "1 blocking").expect("the header counts the one current blocker");
    assert!(count.top() >= card.top() - px(1.) && count.bottom() <= current.top() + px(1.), "the count is in the header, above the row: {count:?} row {current:?}");
    let rows: Vec<_> = h.painted().into_iter().filter(|p| p.text == title).collect();
    assert_eq!(rows.len(), 1, "one row of the finding is drawn, the latest round's:\n{}", h.text_snapshot());
    assert_eq!(rows[0].colour, Some(text), "the current finding keeps the plain text colour");
    let band = h.bounds("task-verdict");
    text_in(&mut h, band, strings::t("task.state.review_blocking")).unwrap_or_else(|| panic!("the latest round reports it, so the band says the reviewer blocks:\n{}", h.text_snapshot()));

    let fold = h.bounds("task-earlier-rounds");
    assert!(fold.top() >= current.bottom() - px(1.), "the fold is under the current finding: {fold:?} row {current:?}");
    assert!(fold.top() >= card.top() - px(1.) && fold.bottom() <= card.bottom() + px(1.) && fold.left() >= card.left() - px(1.) && fold.right() <= card.right() + px(1.), "the fold is inside the card: {fold:?} card {card:?}");
    let name = text_in(&mut h, fold, "Earlier rounds").expect("the fold names the earlier rounds");
    let count = text_in(&mut h, fold, "re-reported 1").expect("the fold says one finding came back");
    assert!(name.left() < count.left(), "the count follows the name: {name:?} {count:?}");
    assert!(!h.has_text(said.as_str()), "folded: the first report and where it stands are not drawn:\n{}", h.text_snapshot());

    h.click("task-earlier-rounds");
    let card = h.bounds("task-needs-findings");
    let fold = h.bounds("task-earlier-rounds");
    let painted = h.painted();
    let rows: Vec<_> = painted.iter().filter(|p| p.text == title).collect();
    assert_eq!(rows.len(), 2, "the first report is drawn under the fold:\n{}", h.text_snapshot());
    let (current, first) = (rows[0], rows[1]);
    assert_eq!(current.colour, Some(text), "the current finding keeps the plain text colour");
    assert_eq!(first.colour, Some(muted), "the earlier report is history, muted, never a blocker's");
    assert!(first.bounds.top() >= fold.bottom() - px(1.), "under the fold: {:?} fold {:?}", first.bounds, fold);
    assert!(first.bounds.bottom() <= card.bottom() + px(1.), "inside the card: {:?} card {:?}", first.bounds, card);
    let status = painted.iter().find(|p| p.text == said.as_str()).unwrap_or_else(|| panic!("the first report says it came back in round 2:\n{}", h.text_snapshot()));
    assert!((status.bounds.top() - first.bounds.top()).abs() <= px(4.), "said on its row: {status:?} row {first:?}");
    assert_eq!(status.colour, Some(muted), "quietly");
    text_in(&mut h, card, "1 blocking").expect("the header still counts the one current blocker, not the earlier report");

    h.click("task-earlier-rounds");
    assert!(!h.has_text(said.as_str()), "a second click folds the earlier rounds again:\n{}", h.text_snapshot());
    assert_eq!(h.painted().into_iter().filter(|p| p.text == title).count(), 1, "the current finding stays:\n{}", h.text_snapshot());
}

#[gpui::test]
fn findings_a_later_review_cleared_are_folded_as_history_and_never_block(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-resolved", W, H);
    h.fake.push_resolved_review_task("t-resolved", "harbor");
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-resolved".into())));
    h.pump();
    let muted = h.read(|s| s.theme.muted);
    let one = "The workspace path guard serves arbitrary files when the workspace is empty";
    let two = "The live-page cache is not invalidated when the project workspace changes";
    let in_one = strings::tf("review.status.resolved", &[("n", "3")]);
    let in_two = strings::tf("review.status.resolved", &[("n", "4")]);

    let band = h.bounds("task-verdict");
    let first = text_in(&mut h, band, strings::t("task.state.waiting_for_you")).expect("the wait is the band's first segment");
    let s0 = h.bounds("task-state-0");
    assert!(first.left() >= s0.left() - px(1.) && first.right() <= s0.right() + px(1.), "the wait is the sentence's first segment: {first:?} {s0:?}");
    assert!(!h.has_text(strings::t("task.state.review_blocking")), "nothing says the reviewer blocks:\n{}", h.text_snapshot());
    let texts = task_texts(&mut h);
    assert!(texts.iter().any(|t| t == strings::t("task.approve")), "a clean review waits for the approve: {texts:?}");
    assert!(!texts.iter().any(|t| t == strings::t("task.continue")), "…and no continue, nothing stopped: {texts:?}");

    let card = h.bounds("task-needs-findings");
    assert!(card.top() >= band.bottom() - px(1.), "the card is under the band: {card:?} band {band:?}");
    let fold = h.bounds("task-earlier-rounds");
    assert!(fold.top() >= card.top() - px(1.) && fold.bottom() <= card.bottom() + px(1.), "the fold is the card's one row: {fold:?} card {card:?}");
    let name = text_in(&mut h, fold, "Earlier rounds").expect("the fold names the earlier rounds");
    let count = text_in(&mut h, fold, "resolved 2").expect("the fold says two were resolved");
    assert!(name.left() < count.left(), "the count follows the name: {name:?} {count:?}");
    let painted = h.painted();
    for word in ["Earlier rounds", "resolved 2"] {
        let said = painted.iter().find(|p| p.text.trim() == word).unwrap_or_else(|| panic!("the fold says {word:?}"));
        assert_eq!(said.colour, Some(muted), "{word:?} is in the grey of a note, not a blocker's colour");
    }
    for n in 1..=4u64 {
        let blockers = strings::count("review.n_blocking", n, "blocking", "blocking");
        assert!(!h.has_text(blockers.as_str()), "no count of blockers, the findings are history: {blockers:?}\n{}", h.text_snapshot());
    }
    for word in [one, two, in_one.as_str(), in_two.as_str()] {
        assert!(!h.has_text(word), "folded: {word:?} is not drawn:\n{}", h.text_snapshot());
    }

    h.click("task-earlier-rounds");
    let card = h.bounds("task-needs-findings");
    let fold = h.bounds("task-earlier-rounds");
    let painted = h.painted();
    let row = |needle: &str| painted.iter().find(|p| p.text == needle);
    for (title, status) in [(one, in_one.as_str()), (two, in_two.as_str())] {
        let (Some(r), Some(s)) = (row(title), row(status)) else {
            panic!("{title:?} and {status:?} are drawn under the fold:\n{}", h.text_snapshot())
        };
        assert_eq!(r.colour, Some(muted), "{title:?} is history, muted, never a blocker's colour");
        assert_eq!(s.colour, Some(muted), "{status:?} is said quietly");
        assert!(r.bounds.top() >= fold.bottom() - px(1.) && r.bounds.bottom() <= card.bottom() + px(1.), "{title:?} is under the fold, inside the card: {:?} fold {:?} card {:?}", r.bounds, fold, card);
        assert!((s.bounds.top() - r.bounds.top()).abs() <= px(4.), "{status:?} is said on its row: {s:?} {r:?}");
    }
    let (Some(first), Some(second)) = (row(one), row(two)) else {
        panic!("both findings are drawn under the fold:\n{}", h.text_snapshot())
    };
    assert!(first.bounds.top() < second.bounds.top(), "the round-1 finding comes first: {first:?} {second:?}");
    assert!(!h.has_text(strings::t("task.state.review_blocking")), "the band still says no blocker:\n{}", h.text_snapshot());

    h.click("task-earlier-rounds");
    assert!(!h.has_text(one) && !h.has_text(two) && !h.has_text(in_one.as_str()), "a second click folds the earlier rounds again:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_stopped_agent_is_said_first_and_its_questions_come_one_per_line(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-questions", W, 700.);
    let summary = "Could not reach the knowledge repository.";
    let questions = ["Should the knowledge edit be done by someone with access?", "Is the second question preserved?"];
    h.fake.push_blocked_task("t-blocked", "harbor", summary, &questions);
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-blocked".into())));
    h.pump();

    let band = h.bounds("task-verdict");
    let card = h.bounds("task-questions");
    let tabbar = h.bounds("task-tabbar");
    let state = strings::tf("task.state.agent", &[("summary", summary)]);
    let said = text_in(&mut h, band, &state).unwrap_or_else(|| panic!("the stopped agent is said first, in the band:\n{}", h.text_snapshot()));
    let first = text_in(&mut h, card, questions[0]).unwrap_or_else(|| panic!("the first question is in the card:\n{}", h.text_snapshot()));
    let second = text_in(&mut h, card, questions[1]).unwrap_or_else(|| panic!("the second question is in the card:\n{}", h.text_snapshot()));
    let how = text_in(&mut h, card, strings::t("review.open_after")).expect("the sentence that says how to answer them is in the card");
    assert!(said.top() < first.top(), "the state is above the questions: state {said:?} first {first:?}");
    assert!(first.bottom() <= second.top() + px(1.), "one question per line: first {first:?} second {second:?}");
    assert!(second.bottom() <= how.top() + px(1.), "how to answer comes under them: second {second:?} how {how:?}");
    assert!(card.top() >= band.bottom() - px(1.) && card.bottom() <= tabbar.top() + px(1.), "the questions are between the band and the tab bar: card {card:?} band {band:?} bar {tabbar:?}");
    assert_only_pane(&mut h, TaskPane::Spec);
}

#[gpui::test]
fn a_blocked_agent_with_one_question_says_so_and_draws_it(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-one-question", W, 700.);
    let summary = "Could not reach the knowledge repository.";
    let question = "Should the knowledge edit be done by someone with access?";
    h.fake.push_blocked_task("t-one", "harbor", summary, &[question]);
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-one".into())));
    h.pump();

    let band = h.bounds("task-verdict");
    let card = h.bounds("task-questions");
    let tabbar = h.bounds("task-tabbar");
    let state = strings::tf("task.state.agent", &[("summary", summary)]);
    let said = text_in(&mut h, band, &state).unwrap_or_else(|| panic!("the stopped agent is said first, its one question with it:\n{}", h.text_snapshot()));
    let q = text_in(&mut h, card, question).unwrap_or_else(|| panic!("the one question is drawn, one per line:\n{}", h.text_snapshot()));
    let how = text_in(&mut h, card, strings::t("review.open_after")).unwrap_or_else(|| panic!("how to answer it is drawn under it:\n{}", h.text_snapshot()));
    let generic = strings::tf("task.state.waiting_plain", &[("checks", strings::t("task.checks_none"))]);
    assert!(!h.has_text(&generic), "the screen says the stop, not the generic waiting line {generic:?}:\n{}", h.text_snapshot());
    assert!(said.top() < q.top(), "the state is above the question: state {said:?} question {q:?}");
    assert!(q.bottom() <= how.top() + px(1.), "how to answer comes under the question: question {q:?} how {how:?}");
    assert!(card.top() >= band.bottom() - px(1.) && card.bottom() <= tabbar.top() + px(1.), "the question is between the band and the tab bar: card {card:?} band {band:?} bar {tabbar:?}");
    assert_only_pane(&mut h, TaskPane::Spec);
}

#[gpui::test]
fn the_review_record_shows_every_round_its_non_blocking_findings_and_each_experiment(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-review-record", W, H);
    h.fake.push_review_record_task("t-record", "harbor");
    h.tick();
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-record".into())));
    h.pump();
    assert_eq!(tab_value(&mut h, TaskPane::Steps).join(" "), strings::t("task.tab.review_found_none"), "the Steps tab says what the review holds now: nothing, the first round's findings being history");
    let band_before = h.bounds("task-verdict");
    let bar_before = h.bounds("task-tabbar");
    h.click("task-tab-steps");
    assert_only_pane(&mut h, TaskPane::Steps);

    let band = h.bounds("task-verdict");
    let tabbar = h.bounds("task-tabbar");
    let pane = h.bounds("task-pane-steps");
    assert_eq!(band, band_before, "opening the record leaves the band exactly as it was: {band:?} {band_before:?}");
    assert_eq!(tabbar, bar_before, "…and the tab bar where it was: {tabbar:?} {bar_before:?}");
    assert!(band.bottom() <= tabbar.top() + px(1.), "nothing of the record is in the band: band {band:?} bar {tabbar:?}");
    assert!(tabbar.bottom() <= pane.top() + px(1.), "the record is in the pane under the tab bar: bar {tabbar:?} pane {pane:?}");
    let review = h.bounds("task-review");
    let activity = h.bounds("task-activity");
    assert!(activity.top() >= tabbar.bottom() - px(1.) && review.top() >= activity.bottom() - px(1.), "the review's record is a group of the Steps pane, under the activity: activity {activity:?} review {review:?}");
    let above = h.painted().into_iter().filter(|p| p.bounds.top() < tabbar.bottom() - px(1.) && p.text.contains("Round ")).count();
    assert_eq!(above, 0, "no round of the record is drawn above the tab bar:\n{}", h.text_snapshot());

    let one = h.bounds("review-round-0");
    let two = h.bounds("review-round-1");
    assert!(one.bottom() <= two.top() + px(1.), "the rounds come in the order they ran: {one:?} {two:?}");
    let in_one = texts_in(&mut h, one);
    let in_two = texts_in(&mut h, two);
    for what in [
        "Round 1".to_owned(),
        strings::t("step.done").to_owned(),
        "1 blocking".to_owned(),
        "2 non-blocking".to_owned(),
        strings::t("review.record.ran").to_owned(),
        "14 requests".to_owned(),
        "4 m 44 s".to_owned(),
        "Read the changed files and proved the guard in a copy.".to_owned(),
        "The workspace guard serves any file when the workspace is empty".to_owned(),
        "ui/core/src/live.rs:171".to_owned(),
        strings::t("review.blocking_mark").to_owned(),
        "The page serves only files inside the workspace.".to_owned(),
        strings::t("review.disposition").to_owned(),
        "Fixed in rework: the guard rejects an empty workspace".to_owned(),
        strings::tf("review.status.resolved", &[("n", "2")]),
        "The snapshot test goes red when the fixture changes".to_owned(),
        strings::t("review.record.non_blocking").to_owned(),
        "the commit body should name the gate".to_owned(),
        strings::t("review.record.note").to_owned(),
        "The body names the ticket but not the gate that ran.".to_owned(),
    ] {
        assert!(in_one.iter().any(|t| t == &what), "round 1 says {what:?}:\n{}", h.text_snapshot());
    }
    for what in ["Round 2", strings::t("step.done"), "0 blocking", "0 non-blocking", "6 requests", "1 m 2 s", "Read the change again; the guard now rejects an empty workspace.", strings::t("review.record.no_findings")] {
        assert!(in_two.iter().any(|t| t == what), "round 2 says {what:?}:\n{}", h.text_snapshot());
    }
    for what in ["Round 1", "Round 2", "14 requests", "6 requests"] {
        let said = h.text_bounds(what).unwrap_or_else(|| panic!("{what:?} is drawn:\n{}", h.text_snapshot()));
        assert!(said.top() >= tabbar.bottom() - px(1.), "{what:?} is under the tab bar, not above it: {said:?} bar {tabbar:?}");
    }

    let edit = "Changed `within` in the copy to return true for an empty workspace (ui/core/src/live.rs:171)";
    let command = "ran `cd ui && cargo test --locked --features ui-tests`";
    let result = "the test `serves_only_the_workspace` failed with `served == /etc/passwd`";
    let blocking_experiment = in_one.iter().find(|t| t.contains(edit)).unwrap_or_else(|| panic!("the blocking finding names the edit made in the copy:\n{}", h.text_snapshot()));
    assert!(blocking_experiment.contains(command) && blocking_experiment.contains(result), "…the command run and what happened, not a summary: {blocking_experiment}");
    let test_red = in_one.iter().find(|t| t.contains("I changed the test; the red is the test's, not the product's")).unwrap_or_else(|| panic!("the non-blocking finding says it changed the test:\n{}", h.text_snapshot()));
    assert!(test_red.contains("ran `cargo test -p sandbar-ui-core`"), "…and what it ran: {test_red}");
    let mark = in_one.iter().find(|t| t.as_str() == strings::t("review.record.non_blocking")).expect("the changed-test finding is drawn as non-blocking");
    assert_eq!(colour_of(&mut h, mark.as_str()), Some(h.read(|s| s.theme.muted)), "a finding that rests on a changed test is drawn as a note, never as a blocker");
    assert_eq!(colour_of(&mut h, strings::t("review.blocking_mark")), Some(h.read(|s| s.theme.bad)), "the blocking finding keeps the blocker's colour");
    for (label, body) in [(strings::t("review.spec_quote"), "The page serves only files inside the workspace."), (strings::t("review.reproduction"), "I changed the test; the red is the test's, not the product's")] {
        let l = h.text_bounds(label).unwrap_or_else(|| panic!("the {label:?} label is drawn:\n{}", h.text_snapshot()));
        let b = h.text_bounds(body).unwrap_or_else(|| panic!("{body:?} is drawn:\n{}", h.text_snapshot()));
        assert!(l.top() >= tabbar.bottom() - px(1.) && b.top() >= l.bottom() - px(1.), "the finding's {label:?} and its text are in the record, under the label: label {l:?} text {b:?}");
    }
}
