use super::chat::message_chars;
#[test]
fn the_parse_cache_goes_with_the_session_and_stays_through_its_own_reload() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    reduce(&mut s, Msg::PickSession("p".into(), "s1".into()));
    s.chat("p").markdown.borrow_mut().blocks("a reply");
    assert_eq!(s.chat("p").markdown.borrow().parses(), 1);
    let mut loaded: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "role": "developer", "messages": [{"id": 1, "at": "2026-01-02T08:00:00Z", "role": "assistant", "text": "a reply", "status": "done"}]})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(loaded.clone())));
    assert_eq!(s.chat("p").markdown.borrow().parses(), 1, "the same session's load keeps its parses");
    assert_eq!(*s.chat("p").markdown.borrow_mut().blocks("a reply"), crate::markdown::parse("a reply"));
    assert_eq!(s.chat("p").markdown.borrow().parses(), 1, "…and the message the frame draws is one it already had");
    loaded.id = "s2".into();
    let before = s.chat("p").markdown.borrow().parses();
    reduce(&mut s, Msg::SessionLoaded(Ok(loaded)));
    assert_eq!(s.chat("p").markdown.borrow().parses(), before, "the load of another session leaves the one on screen alone");
    reduce(&mut s, Msg::PickSession("p".into(), "s2".into()));
    assert!(s.chat("p").markdown.borrow().is_empty(), "another session's transcript starts with nothing kept");
    let fresh = s.chat("p").markdown.borrow().parses();
    s.chat("p").markdown.borrow_mut().blocks("a reply");
    assert_eq!(s.chat("p").markdown.borrow().parses(), fresh + 1, "…so its own text is parsed anew");
}

#[test]
fn only_the_streams_deltas_are_gathered() {
    assert!(is_stream_delta(&Msg::ChatEvent("p".into(), StreamEvent::Text("a chunk".into()))));
    assert!(is_stream_delta(&Msg::ChatEvent("p".into(), StreamEvent::Thinking("a thought".into()))));
    assert!(!is_stream_delta(&Msg::ChatEvent("p".into(), StreamEvent::Tool { phase: "start".into(), name: "bash".into(), summary: "ls".into(), description: None, arguments: None })));
    assert!(!is_stream_delta(&Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "done"})))));
    assert!(!is_stream_delta(&Msg::ChatEvent("p".into(), StreamEvent::Steered("go on".into()))));
    assert!(!is_stream_delta(&Msg::Tick));
    assert!(!is_stream_delta(&Msg::SetDraft("p".into(), "typing…".into())), "the composer's text is the person's: it is never held back");
    assert!(STREAM_COALESCE_MS >= 1 && STREAM_COALESCE_MS <= 16, "the window is one frame, not more");
}

#[test]
fn badges_and_groups_follow_the_state_words() {
    let mut s = AppState::default();
    s.tasks.insert("p".into(), vec![
        task("a", "awaiting_ruling", None, &today()),
        task("b", "running", None, &today()),
        task("c", "closed", Some("completed"), &today()),
        task("d", "closed", Some("canceled"), &yesterday()),
        task("e", "closed", Some("completed"), &yesterday()),
    ]);
    assert_eq!(s.needs_you("p"), 1);
    assert!(s.busy("p"));
    let (waiting, queued, prog, done) = s.task_groups("p");
    assert!(queued.is_empty(), "nothing is queued here");
    assert_eq!(prog.len(), 1);
    assert_eq!(waiting[0].id, "a");
    assert_eq!(done.len(), 3, "done is one group: completed and stopped, today and earlier");
    assert_eq!(task("x", "closed", Some("canceled"), "").outcome(), Outcome::Stopped);
    s.tasks.insert("p".into(), vec![task("a", "awaiting_ruling", None, "")]);
    assert!(!s.busy("p"), "waiting is not running");
}

#[test]
fn the_rail_list_keys_walk_the_rows_on_screen_and_open_the_selection() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    s.tasks.insert("p".into(), vec![
        task("run", "running", None, &today()),
        task("wait", "awaiting_ruling", None, &today()),
        task("done", "closed", Some("completed"), &today()),
    ]);
    assert_eq!(s.rail_collapsed.iter().copied().collect::<Vec<_>>(), vec![Group::Done], "only the done group starts folded");
    assert_eq!(tasklist::visible_ids(&s.rail_groups("p"), &s.rail_collapsed), vec!["wait", "run"], "the task that waits for the person is on top");
    reduce(&mut s, Msg::RailKey(RailKey::Down));
    assert_eq!(s.rail_selected.as_deref(), Some("wait"));
    reduce(&mut s, Msg::RailKey(RailKey::Down));
    assert_eq!(s.rail_selected.as_deref(), Some("run"));
    reduce(&mut s, Msg::RailKey(RailKey::Down));
    assert_eq!(s.rail_selected.as_deref(), Some("wait"), "it wraps");
    reduce(&mut s, Msg::ToggleGroup(Group::Done));
    reduce(&mut s, Msg::RailKey(RailKey::Up));
    assert_eq!(s.rail_selected.as_deref(), Some("done"), "an unfolded group joins the walk");
    let fx = reduce(&mut s, Msg::RailKey(RailKey::Open));
    assert!(fx.contains(&Effect::LoadTask("done".into())));
    assert!(matches!(s.tabs["p"][1], CentreTab::Task(ref id) if id == "done"));
    assert_eq!(tasklist::visible_ids(&s.rail_groups("p"), &s.rail_collapsed), vec!["wait", "run", "done"], "no filter hides a group; the fold still does");
}

#[test]
fn the_files_tree_walks_with_the_keys_and_folds_to_the_changed_files() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    s.rail = RailTab::Files;
    let entry = |name: &str, kind: &str| serde_json::from_value(serde_json::json!({"name": name, "kind": kind})).unwrap();
    let rf = s.files.repos.entry("app".into()).or_default();
    rf.listings.insert(String::new(), vec![entry("src", "dir"), entry("README.md", "file")]);
    rf.status = Some(serde_json::from_value(serde_json::json!({"branch": "main", "entries": [{"path": "src/deep/x.rs", "status": " M"}]})).unwrap());
    rf.open.insert(String::new());
    reduce(&mut s, Msg::RailKey(RailKey::Down));
    assert_eq!(s.files_selected, Some(("app".into(), "".into())), "the repository row comes first");
    reduce(&mut s, Msg::RailKey(RailKey::Down));
    assert_eq!(s.files_selected, Some(("app".to_owned(), "src".to_owned())));
    let fx = reduce(&mut s, Msg::RailKey(RailKey::Right));
    assert!(fx.contains(&Effect::ListDir("p".into(), "app".into(), "src".into())) && s.files.repos["app"].open.contains("src"), "Right expands and lists");
    reduce(&mut s, Msg::DirListed("p".into(), "app".into(), "src".into(), Ok(vec![entry("deep", "dir"), entry("main.rs", "file")])));
    let paths: Vec<String> = s.file_rows("p").iter().map(|r| r.path.clone()).collect();
    assert_eq!(paths, vec!["", "src", "src/deep", "src/main.rs", "README.md"], "directories first, open ones followed by their children");
    s.files_selected = Some(("app".into(), "src/main.rs".into()));
    reduce(&mut s, Msg::RailKey(RailKey::Left));
    assert_eq!(s.files_selected, Some(("app".to_owned(), "src".to_owned())));
    reduce(&mut s, Msg::RailKey(RailKey::Left));
    assert!(!s.files.repos["app"].open.contains("src"), "Left folds an open directory");
    assert_eq!(s.files_selected, Some(("app".to_owned(), "src".to_owned())));
    let fx = reduce(&mut s, Msg::FilesChangedOnly(true));
    assert!(fx.contains(&Effect::ListDir("p".into(), "app".into(), "src/deep".into())), "the unlisted parent of the change is asked for");
    assert!(!fx.contains(&Effect::ListDir("p".into(), "app".into(), "src".into())) || !s.files.repos["app"].open.contains("src"), "src is already listed");
    let shape: Vec<(String, bool)> = s.file_rows("p").iter().map(|r| (r.path.clone(), r.open)).collect();
    assert_eq!(shape, vec![(String::new(), true), ("src".into(), true), ("src/deep".into(), true)]);
    let fx = reduce(&mut s, Msg::ToggleDir("p".into(), "app".into(), "src/deep".into()));
    assert!(fx.contains(&Effect::ListDir("p".into(), "app".into(), "src/deep".into())), "a parent with no listing yet is listed when clicked");
    assert!(s.files.repos["app"].open.contains("src/deep"), "parents of a change stay open in the changed-only view");
    reduce(&mut s, Msg::DirListed("p".into(), "app".into(), "src/deep".into(), Ok(vec![entry("x.rs", "file")])));
    let paths: Vec<String> = s.file_rows("p").iter().map(|r| r.path.clone()).collect();
    assert_eq!(paths, vec!["", "src", "src/deep", "src/deep/x.rs"], "README.md and main.rs are not changed: hidden");
    assert_eq!(s.files_selected, Some(("app".into(), "src/deep".into())), "a click selects the row");
    reduce(&mut s, Msg::RailKey(RailKey::Down));
    assert_eq!(s.files_selected, Some(("app".into(), "src/deep/x.rs".into())));
    let fx = reduce(&mut s, Msg::RailKey(RailKey::Open));
    assert!(matches!(fx[0], Effect::LoadFile(_, ref r, ref p) if r == "app" && p == "src/deep/x.rs"), "Enter on a file opens it");
}

#[test]
fn colours_follow_order_and_are_kept() {
    let ps = vec![project("a"), project("b"), project("c")];
    let mut cfg = UiConfig::default();
    assign_colours(&mut cfg, &ps);
    assert_eq!(cfg.colours["a"], "blue");
    assert_eq!(cfg.colours["c"], "green");
    let mut cfg2 = cfg.clone();
    cfg2.colours.remove("a");
    let ps2 = vec![project("z"), project("b"), project("c")];
    assign_colours(&mut cfg2, &ps2);
    assert_eq!(cfg2.colours["z"], "blue");
    assert_eq!(cfg2.colours["b"], "orange");
    assert_eq!(colour_hex(&cfg2, "z"), "#2f6fed");
}

#[test]
fn more_than_six_collapse_and_the_hidden_badge_is_summed() {
    let mut s = AppState::default();
    for i in 0..8 {
        s.projects.push(project(&format!("p{i}")));
    }
    s.cfg.tab_order = (0..8).map(|i| format!("p{i}")).collect();
    s.tasks.insert("p6".into(), vec![task("x", "awaiting_ruling", None, "")]);
    s.tasks.insert("p7".into(), vec![task("y", "awaiting_ruling", None, ""), task("z", "awaiting_ruling", None, "")]);
    let (v, h) = s.visible_tabs();
    assert_eq!(v.len(), 6);
    assert_eq!(h.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), vec!["p6", "p7"]);
    assert_eq!(s.hidden_badge_sum(), 3);
}

#[test]
fn tabs_reorder_persist_and_chat_stays_first() {
    let mut s = AppState::default();
    s.projects = vec![project("a"), project("b"), project("c")];
    let fx = reduce(&mut s, Msg::ReorderTab { from: "c".into(), to: "a".into() });
    assert_eq!(s.cfg.tab_order, vec!["c", "a", "b"]);
    assert!(fx.contains(&Effect::SaveConfig));
    s.open_tab("a", CentreTab::Task("t1".into()));
    s.open_tab("a", CentreTab::File { repo: "app".into(), path: "x.rs".into() });
    s.open_tab("a", CentreTab::Task("t1".into()));
    assert_eq!(s.tabs_of("a").len(), 3, "opening the same task reuses its tab");
    assert_eq!(s.active_of("a"), CentreTab::Task("t1".into()));
    reduce(&mut s, Msg::CloseTab("a".into(), "chat".into()));
    assert_eq!(s.tabs_of("a").len(), 3, "Chat cannot be closed");
    reduce(&mut s, Msg::CloseTab("a".into(), "task:t1".into()));
    assert_eq!(s.tabs_of("a").len(), 2);
    assert!(matches!(s.active_of("a"), CentreTab::File { .. }));
    assert!(s.task_tabs.get("t1").is_none(), "a closed task tab forgets its detail");
}

#[test]
fn a_task_tab_closed_by_its_control_is_gone_and_the_neighbour_is_selected() {
    let mut s = AppState::default();
    s.wants = Some(wants_close("task:t1"));
    reduce(&mut s, Msg::ProjectsLoaded(Ok(vec![project("a")])));
    assert!(s.tabs_of("a").len() == 1, "only the chat remains: {:?}", s.tabs_of("a"));
    assert!(matches!(s.active_of("a"), CentreTab::Chat));
    assert!(s.task_tabs.get("t1").is_none(), "the closed task's detail is forgotten");

    let mut s = AppState::default();
    reduce(&mut s, Msg::ProjectsLoaded(Ok(vec![project("a")])));
    s.open_tab("a", CentreTab::Task("t1".into()));
    s.open_tab("a", CentreTab::Task("t2".into()));
    reduce(&mut s, Msg::CloseTab("a".into(), "task:t2".into()));
    assert_eq!(s.tabs_of("a").len(), 2);
    assert!(matches!(s.active_of("a"), CentreTab::Task(id) if id == "t1"));
}

#[test]
fn the_tab_mark_is_one_of_three_steady_states() {
    let mut s = AppState::default();
    assert_eq!(s.tab_mark("p"), TabMark::Quiet, "nothing open, nothing to show");
    s.tasks.insert("p".into(), vec![task("b", "running", None, &today())]);
    assert_eq!(s.tab_mark("p"), TabMark::Working);
    s.tasks.insert("p".into(), vec![task("a", "awaiting_ruling", None, &today()), task("b", "running", None, &today())]);
    assert_eq!(s.tab_mark("p"), TabMark::Waiting, "waiting for the user outranks work in flight");
    s.tasks.insert("p".into(), vec![task("a", "awaiting_ruling", None, &today())]);
    assert_eq!(s.tab_mark("p"), TabMark::Waiting);
    s.tasks.insert("p".into(), vec![task("c", "closed", Some("completed"), &today())]);
    assert_eq!(s.tab_mark("p"), TabMark::Quiet);
    s.chat.insert("p".into(), ChatState { streaming: true, ..Default::default() });
    assert_eq!(s.tab_mark("p"), TabMark::Working, "a streaming turn is work in flight");
}

#[test]
fn a_step_with_only_thinking_and_tool_calls_shows_rows_not_an_empty_done_bubble() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    for ev in [
        StreamEvent::Thinking("weighing the options".into()),
        StreamEvent::Tool { phase: "start".into(), name: "bash".into(), summary: "cargo test".into(), description: None, arguments: None },
        StreamEvent::Tool { phase: "end".into(), name: "bash".into(), summary: "ok".into(), description: None, arguments: None },
        StreamEvent::Done(json!({"status": "done"})),
    ] {
        reduce(&mut s, Msg::ChatEvent("p".into(), ev));
    }
    let chat = s.chat("p");
    let Some(ChatItem::Assistant { parts, status, live, .. }) = chat.items.last() else { panic!("the step keeps a row") };
    assert_eq!(status.as_deref(), Some("done"));
    assert!(!live);
    assert!(assistant_text(parts).is_empty(), "there was no answer text");
    assert!(!assistant_is_blank(parts), "thinking and a tool call are content");
    assert_eq!(assistant_thinking(parts), "weighing the options");
    assert_eq!(assistant_tool_count(parts), 1);
}

#[test]
fn a_job_shows_a_running_row_from_its_start_then_finished() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let start = now_ms() - 37_000;
    for ev in [
        StreamEvent::Tool { phase: "start".into(), name: "bash".into(), summary: "sleep 40 && echo done".into(), description: None, arguments: None },
        StreamEvent::Tool { phase: "end".into(), name: "bash".into(), summary: "job 7 started · still running · 0 lines so far".into(), description: None, arguments: None },
        StreamEvent::Job { id: 7, phase: "start".into(), summary: "sleep 40 && echo done".into(), started_ms: start },
    ] {
        reduce(&mut s, Msg::ChatEvent("p".into(), ev));
    }
    let chat = s.chat("p");
    let Some(ChatItem::Assistant { parts, live, .. }) = chat.items.last() else { panic!("the step keeps a row") };
    assert!(live, "the turn goes on while the job runs");
    let rows: Vec<&ToolRow> = assistant_tools(parts).collect();
    assert_eq!(rows.len(), 2, "the bash call and the job");
    let job = rows[1];
    assert_eq!(job.name, "job 7");
    assert_eq!(job.arg, "sleep 40 && echo done");
    assert!(!job.ended(), "the job row runs until its exit");
    let elapsed = job.elapsed_text(now_ms());
    assert!(elapsed == "37 s" || elapsed == "38 s", "the row counts from the command's start: {elapsed}");
    let mut s = s;
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Job { id: 7, phase: "end".into(), summary: "job 7 finished · exit 0 · last 1 line:\ndone".into(), started_ms: start }));
    let chat = s.chat("p");
    let Some(ChatItem::Assistant { parts, .. }) = chat.items.last() else { panic!("the same block") };
    let rows: Vec<&ToolRow> = assistant_tools(parts).collect();
    assert_eq!(rows.len(), 2, "the exit finishes the row, it does not add one");
    assert!(rows[1].ended(), "finished");
    assert_eq!(rows[1].phase(), crate::toolrow::ToolPhase::Done);
    assert!(crate::toolrow::tool_groups(parts).is_empty(), "a job's row never folds into the group of finished calls around it");
    assert!(rows[1].result.as_deref().unwrap().starts_with("job 7 finished · exit 0"));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Job { id: 8, phase: "start".into(), summary: "make".into(), started_ms: start }));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Job { id: 8, phase: "end".into(), summary: "exit code: 2\nerror".into(), started_ms: start }));
    let chat = s.chat("p");
    let Some(ChatItem::Assistant { parts, .. }) = chat.items.last() else { panic!("the same block") };
    let rows: Vec<&ToolRow> = assistant_tools(parts).collect();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[2].name, "job 8");
    assert_eq!(rows[2].phase(), crate::toolrow::ToolPhase::Failed, "a failed exit marks the row failed");
    for (summary, failed) in [
        ("job 9 finished · exit 2 · last 1 line:\nerr", true),
        ("job 9 finished · exit unknown · no output", true),
        ("job 9 timed out after 600 s · no output", true),
        ("job 9 stopped · stopped by a person", true),
        ("job 9 finished · exit 0 · last 1 line:\ndone", false),
    ] {
        assert_eq!(crate::toolrow::job_end_failed(summary), failed, "{summary}");
    }
}

#[test]
fn an_empty_done_turn_leaves_no_bubble() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "done"}))));
    assert!(s.chat("p").items.is_empty(), "an empty done step is not a bubble: {:?}", s.chat("p").items);
}

#[test]
fn a_stored_context_edit_is_one_row_that_says_what_it_cut_and_why() {
    let m = Message {
        id: 1, at: "t".into(), role: "assistant".into(), text: String::new(),
        tool_calls: Some(json!([
            {"id": "c1", "name": "bash", "arguments": {"command": "cat a.rs"}, "result": "fn main() {}", "is_error": false},
            {"id": "call-edit", "name": "context_edit", "arguments": {"ids": ["r-0", "a-0"], "reason": "the first read is done with"}, "result": "context edited: 12 older tool results folded (312k → 96k); one full-price cache write", "is_error": false},
            {"id": "c2", "name": "bash", "arguments": {"command": "cat b.rs"}, "result": "fn b() {}", "is_error": false}
        ])),
        status: Some("done".into()), ..Default::default()
    };
    let parts = message_parts(&m);
    let rows: Vec<&ToolRow> = assistant_tools(&parts).collect();
    assert_eq!(rows.len(), 3);
    let edit = rows[1];
    assert_eq!(crate::toolrow::Species::of(&edit.name), crate::toolrow::Species::Context);
    assert_eq!(crate::toolrow::species_verb(crate::toolrow::Species::Context), "Context edited", "the row's own words, not a tool's");
    assert_eq!(crate::toolrow::row_object(edit), "the first read is done with");
    assert_eq!(edit.result.as_deref(), Some("context edited: 12 older tool results folded (312k → 96k); one full-price cache write"), "the sizes and the rewrite cost are the row's line");
    assert!(crate::toolrow::is_context_row(edit));
    assert!(crate::toolrow::tool_groups(&parts).is_empty(), "the edit stands alone, never folded into a run of tool calls");
}

#[test]
fn a_turn_that_ends_context_full_says_so_in_its_own_words() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::SendDraft("p".into()));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({
        "status": "context_full",
        "error": "the context is full: 1.2M of a 1M window after this turn's edits, and a call that does not fit is not sent (nothing was truncated). you cut 2. `continue` resumes from the kept work."
    }))));
    let c = s.chat("p");
    assert!(c.turn_full, "the end is the window's, not a failure's");
    assert_eq!(c.turn_error_line().as_deref(), Some("the context is full: 1.2M of a 1M window after this turn's edits, and a call that does not fit is not sent (nothing was truncated). you cut 2. `continue` resumes from the kept work."));
    reduce(&mut s, Msg::DismissTurnError("p".into()));
    assert!(s.chat("p").turn_error.is_none(), "the explanation is dismissed like any other");
    assert!(!s.chat("p").turn_full, "and the full flag goes with it");
    assert!(matches!(s.chat("p").items.last(), Some(ChatItem::Assistant { live, .. }) if !*live), "the turn's own block stays, ended");
}

#[test]
fn a_stored_assistant_row_with_only_thinking_and_tool_calls_has_parts() {
    let m = Message {
        id: 1, at: "t".into(), role: "assistant".into(), text: String::new(),
        thinking: Some("looked at the file".into()),
        tool_calls: Some(json!([{"id": "c1", "name": "read", "arguments": {"path": "a.rs"}, "result": "ok", "is_error": false}])),
        status: Some("done".into()), ..Default::default()
    };
    assert!(message_shown(&m));
    let parts = message_parts(&m);
    assert!(matches!(parts.first(), Some(AssistantPart::Thinking(t)) if t == "looked at the file"));
    assert_eq!(assistant_tool_count(&parts), 1);
    assert!(!assistant_is_blank(&parts));
}

#[test]
fn a_turn_streams_into_the_last_assistant_message() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    s.chat_mut("p").draft = "  fix the bug  ".into();
    let fx = reduce(&mut s, Msg::SendDraft("p".into()));
    assert_eq!(fx, vec![Effect::StreamMessage("s1".into(), "p".into(), "fix the bug".into(), vec![])]);
    assert!(matches!(&s.chat("p").items[0], ChatItem::User { text, .. } if text == "fix the bug"));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    assert!(s.chat("p").streaming);
    for ev in [
        StreamEvent::Text("Hel".into()),
        StreamEvent::Text("lo".into()),
        StreamEvent::Tool { phase: "start".into(), name: "read".into(), summary: "".into(), description: None, arguments: None },
        StreamEvent::Session("pi".into()),
        StreamEvent::Tool { phase: "end".into(), name: "read".into(), summary: "calc.py".into(), description: None, arguments: None },
        StreamEvent::Done(json!({"status": "done", "usage": {"input": 1}})),
    ] {
        reduce(&mut s, Msg::ChatEvent("p".into(), ev));
    }
    let c = s.chat("p");
    assert!(!c.streaming);
    let ChatItem::Assistant { parts, status, usage, live, .. } = &c.items[1] else { panic!() };
    assert_eq!(assistant_text(parts), "Hello");
    let tools: Vec<&ToolRow> = assistant_tools(parts).collect();
    assert_eq!(tools.len(), 1);
    assert!(tools[0].ended() && tools[0].arg.is_empty() && tools[0].result.as_deref() == Some("calc.py"));
    assert_eq!(parts.iter().map(|p| matches!(p, AssistantPart::Text(_))).collect::<Vec<_>>(), vec![true, false], "text stays before the tool in stream order");
    assert_eq!(c.turn_started_ms, None, "the turn's clock stops when it ends");
    assert_eq!(status.as_deref(), Some("done"));
    assert!(usage.is_some() && !live);
    reduce(&mut s, Msg::ToggleTool("p".into(), 1, 0));
    let ChatItem::Assistant { parts, .. } = &s.chat("p").items[1] else { panic!() };
    assert!(assistant_tool(parts, 0).is_some_and(|t| t.expanded));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    let mut held = Held::new();
    s.chat_mut("p").draft = "again".into();
    assert!(queued(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty(), "the session held it and the running turn was asked for it");
    assert_eq!(s.chat("p").items.len(), 3, "a queued message is in the transcript from the moment the turn takes it, once, and nowhere else: {:?}", s.chat("p").items);
    assert!(s.chat("p").queue.is_empty() && s.chat("p").queue_in_flight.is_none(), "it waits in no tray: the session's queue holds nothing older");
    assert_eq!(s.chat("p").turn.phase, Phase::Streaming, "the turn goes on");
    assert!(s.chat("p").streaming);
    assert!(matches!(s.chat("p").items.last(), Some(ChatItem::User { text, steered, .. }) if text == "again" && *steered));
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Steered("again".into()))).is_empty());
    assert_eq!(s.chat("p").items.len(), 3, "the stream's `steered` for a row the server's answer already took adds no second row: {:?}", s.chat("p").items);
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text("carrying on".into())));
    assert!(matches!(s.chat("p").items.last(), Some(ChatItem::Assistant { live: true, .. })), "the continuation has its own block");
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "done", "context": {"used_tokens": 120000, "window_tokens": 1000000, "turns": 3}}))));
    assert_eq!(s.chat("p").context.map(|c| c.percent()), Some(12), "the done payload refreshes the header");
    assert!(!s.chat("p").streaming);
    reduce(&mut s, Msg::TurnStarted("p".into()));
    assert_eq!(s.chat("p").turn.phase, Phase::Streaming);
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    s.open_tab("p", CentreTab::Chat);
    assert_eq!(reduce(&mut s, Msg::Escape), vec![Effect::StopTurn("s1".into())]);
    assert_eq!(s.chat("p").turn.phase, Phase::Stopping);
    reduce(&mut s, Msg::TurnStopped(Err(crate::api::ApiError::Unreachable("x".into()))));
    assert!(s.notice.is_some());
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "stopped"})))).is_empty());
    assert_eq!(s.chat("p").turn.phase, Phase::Idle);
    assert!(crate::turn::last_turn_was_stopped(&s.chat("p").items), "the line under the reply says the turn was stopped");
    assert!(!s.chat("p").streaming);
    reduce(&mut s, Msg::StreamFailed("p".into(), crate::api::ApiError::Refused { status: 409, code: "session-busy".into(), message: "a turn is already running".into() }));
    assert!(!s.chat("p").streaming);
    assert!(s.chat("p").turn_error.as_deref().unwrap().contains("session-busy"), "the refusal is the turn's error row, not a hint elsewhere");
}

#[test]
fn a_failed_turn_keeps_its_error_until_closed_or_a_new_turn_starts() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "error", "error": "harness: writer lease is already held for /tmp/s/transcript.jsonl"}))));
    let c = s.chat("p");
    assert_eq!(c.turn_error.as_deref(), Some("harness: writer lease is already held for /tmp/s/transcript.jsonl"));
    assert_eq!(c.turn_error_line().as_deref(), Some("harness: writer lease is already held for /tmp/s/transcript.jsonl"));
    assert!(c.hint.is_none(), "the error is the turn's own row, never a line elsewhere in the column");
    assert!(matches!(c.items.last(), Some(ChatItem::Assistant { status, live, .. }) if status.as_deref() == Some("error") && !*live), "the failed turn stays, marked, with its error row under it");
    assert!(!c.streaming);
    reduce(&mut s, Msg::DismissTurnError("p".into()));
    assert!(s.chat("p").turn_error.is_none(), "Close removes the error");

    reduce(&mut s, Msg::TurnStarted("p".into()));
    assert!(s.chat("p").turn_error.is_none());
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Error("harness: writer lease is already held\nwhat followed".into())));
    assert_eq!(s.chat("p").turn_error_line().as_deref(), Some("harness: writer lease is already held"), "the status line takes the first line");
    reduce(&mut s, Msg::TurnStarted("p".into()));
    assert!(s.chat("p").turn_error.is_none(), "a new turn starts with no stale error");

    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "error"}))));
    assert_eq!(s.chat("p").turn_error.as_deref(), Some(""), "an error with no words is still an error");
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "done"}))));
    assert_eq!(s.chat("p").turn_error.as_deref(), Some(""), "a turn that ended well leaves the error to the person");
}

#[test]
fn a_failed_turn_after_a_steer_keeps_the_error_and_leaves_the_steered_message_after_it() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text("working".into())));
    s.chat_mut("p").draft = "again".into();
    let mut held = Held::new();
    assert!(queued(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty());
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Steered("again".into())));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "error", "error": "harness: writer lease is already held"}))));
    let c = s.chat("p");
    assert_eq!(c.items.len(), 2, "the failed turn and the steered message, nothing else");
    assert!(matches!(c.items.last(), Some(ChatItem::User { text, steered, .. }) if text == "again" && *steered), "the steered message stands after the turn it went into");
    assert!(matches!(c.items.first(), Some(ChatItem::Assistant { status, live, .. }) if status.as_deref() == Some("error") && !*live), "the failed turn before it carries the error the row is drawn under");
    assert_eq!(c.turn_error.as_deref(), Some("harness: writer lease is already held"));
}

#[test]
fn another_session_on_screen_has_its_own_error_and_draft() {
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    reduce(&mut s, Msg::TurnStarted("s1".into()));
    reduce(&mut s, Msg::ChatEvent("s1".into(), StreamEvent::Done(json!({"status": "error", "error": "harness: writer lease is already held for /tmp/s/transcript.jsonl"}))));
    assert_eq!(s.chat("p").turn_error_line().as_deref(), Some("harness: writer lease is already held for /tmp/s/transcript.jsonl"));
    s.chat_mut("p").draft = "a message for the first session".into();
    reduce(&mut s, Msg::PickSession("p".into(), "s2".into()));
    assert!(s.chat("p").turn_error.is_none(), "the status line is the session on screen: the one before it left no error behind it");
    assert_eq!(s.chat("p").draft, "", "the other session has its own draft");
    reduce(&mut s, Msg::SessionLoaded(Ok(crate::model::Session { id: "s2".into(), project: "p".into(), ..Default::default() })));
    assert!(s.chat("p").turn_error.is_none(), "the load that follows the switch adds no error of the session before it");
    reduce(&mut s, Msg::ChatEvent("s2".into(), StreamEvent::Done(json!({"status": "error", "error": "agent: http error 502"}))));
    assert_eq!(s.chat("p").turn_error.as_deref(), Some("agent: http error 502"), "a failure of the session on screen is shown");
    reduce(&mut s, Msg::PickSession("p".into(), "s1".into()));
    assert!(s.chat("p").turn_error.is_none(), "going back to the first session clears its stale error");
    assert_eq!(s.chat("p").draft, "a message for the first session", "and its draft is still there");
}

#[test]
fn a_posted_row_leaves_the_tray_with_the_server_s_answer_in_the_window_that_reads_the_turn_and_a_refusal_keeps_it_held() {
    let (mut s, mut held) = steering();
    s.chat_mut("p").draft = "go left".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)]);
    assert_eq!(tray(&s), vec!["go left"], "held by the session, the row waits in the tray, on its way into the turn");
    assert_eq!(s.chat("p").queue_in_flight, Some(1));
    assert!(s.chat("p").turn.attached, "this window reads the turn's stream: a `steered` frame for the row is still to come");
    assert_eq!(posted(&mut s, &mut held, vec![Effect::QueueSend("s1".into(), "p".into(), 1)]), Vec::<Effect>::new(), "nothing else waits");
    let c = s.chat("p");
    assert!(c.queue.is_empty() && c.queue_in_flight.is_none(), "the server's answer says the turn has it: the row goes at once, though the stream has not said `steered` yet: {:?}", c.queue);
    assert_eq!(held["s1"].texts(), Vec::<&str>::new(), "the turn has it: the session's queue does not");
    assert!(matches!(c.items.last(), Some(ChatItem::User { text, steered, .. }) if text == "go left" && *steered), "it stands in the transcript as the person's steered message: {:?}", c.items);
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Steered("go left".into()))).is_empty());
    assert_eq!(s.chat("p").items.len(), 1, "the stream's `steered`, when the loop delivers it, adds no second row: {:?}", s.chat("p").items);

    s.chat_mut("p").draft = "again".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 2)]);
    let refused = crate::api::ApiError::Refused { status: 409, code: "session-ended".into(), message: "session s1 has ended".into() };
    assert!(step(&mut s, &mut held, Msg::QueueSent("s1".into(), 2, Err(refused))).is_empty());
    let c = s.chat("p");
    assert_eq!(c.queue.len(), 1, "a refused send is not lost: the session still holds the row");
    assert_eq!(held["s1"].texts(), vec!["again"]);
    assert_eq!(c.queue_in_flight, None);
    assert!(c.queue_refused, "it is not posted again by itself");
    assert_eq!(c.hint.as_deref(), Some("session s1 has ended"));

    s.chat_mut("p").queue_refused = false;
    s.chat_mut("p").queue_in_flight = Some(2);
    assert!(held.get_mut("s1").unwrap().take(2));
    assert_eq!(step(&mut s, &mut held, Msg::QueueSent("s1".into(), 2, Ok(QueuedReply::Sent))), vec![Effect::LoadSession("s1".into())], "the turn had ended: the session sent it as an ordinary turn and its stream was read");
    assert!(s.chat("p").queue.is_empty());
}
#[test]
fn an_ordinary_send_that_meets_a_running_turn_is_steered_and_drawn_once() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    s.chat_mut("p").draft = "go left".into();
    assert_eq!(reduce(&mut s, Msg::SendDraft("p".into())), vec![Effect::StreamMessage("s1".into(), "p".into(), "go left".into(), vec![])]);
    reduce(&mut s, Msg::TurnStarted("p".into()));
    assert_eq!(s.chat("p").items.len(), 2, "the send put the person's row and the optimistic turn's block up");
    assert!(reduce(&mut s, Msg::SendSteered("p".into(), "go left".into(), vec![])).is_empty());
    let c = s.chat("p");
    assert_eq!(c.items.len(), 1, "the optimistic turn's empty block goes; the person's message stands: {:?}", c.items);
    assert!(matches!(c.items[0], ChatItem::User { ref text, steered: true, .. } if text == "go left"));
    assert!(c.turn_error.is_none(), "a steer is not an error");
    assert!(c.streaming && c.turn.phase == Phase::Streaming, "the running turn keeps streaming");
    assert!(!c.turn.attached, "its stream is not this window's");
    assert!(c.queue.is_empty() && c.queue_in_flight.is_none(), "the message is in the conversation, not waiting twice");
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Steered("go left".into()))).is_empty());
    assert_eq!(s.chat("p").items.len(), 1, "the stream's `steered` adds no second row: {:?}", s.chat("p").items);
}

#[test]
fn an_ordinary_send_that_is_refused_keeps_its_code_in_the_red_row() {
    for (status, code, message) in [(422u16, "session-refused", "the session is not running"), (500, "session-failed", "the turn could not start")] {
        let mut s = AppState::default();
        s.chat_mut("p").session_id = Some("s1".into());
        s.chat_mut("p").draft = "go left".into();
        reduce(&mut s, Msg::SendDraft("p".into()));
        reduce(&mut s, Msg::TurnStarted("p".into()));
        reduce(&mut s, Msg::StreamFailed("p".into(), crate::api::ApiError::Refused { status, code: code.into(), message: message.into() }));
        let c = s.chat("p");
        assert!(c.turn_error.as_deref().is_some_and(|e| e.contains(code) && e.contains(message)), "{status} keeps its code and words: {:?}", c.turn_error);
        assert!(matches!(c.items.last(), Some(ChatItem::Assistant { status, live: false, .. }) if status.as_deref() == Some("error")), "the red row has the failed turn it belongs to: {:?}", c.items);
        assert!(!c.streaming);
    }
}

#[test]
fn a_steered_ordinary_send_is_not_lost_when_the_turn_ends_at_once() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    s.chat_mut("p").draft = "go left".into();
    reduce(&mut s, Msg::SendDraft("p".into()));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::SendSteered("p".into(), "go left".into(), vec![]));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({ "status": "done" }))));
    let c = s.chat("p");
    assert!(matches!(c.items.as_slice(), [ChatItem::User { text, steered: true, .. }] if text == "go left"), "the steered message stands once: {:?}", c.items);
    assert!(!c.queue_prompt && c.queue.is_empty(), "it is not also a silent leftover");
    assert!(!c.streaming);
}

#[test]
fn a_stop_while_a_row_is_on_its_way_to_the_session_leaves_it_held_and_asks() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let mut held = Held::new();
    reduce(&mut s, Msg::TurnStarted("p".into()));
    s.chat_mut("p").draft = "go left".into();
    let hold = QueueChange::Hold { text: "go left".into(), attachments: vec![] };
    assert_eq!(reduce(&mut s, Msg::SendDraft("p".into())), vec![Effect::Queue("s1".into(), "p".into(), hold.clone())], "the row goes to the session's queue first");
    assert_eq!(outbox(&s), vec!["go left".to_owned()], "until the session holds it, it is the window's, on its way");
    assert_eq!(reduce(&mut s, Msg::StopTurn("p".into())), vec![Effect::StopTurn("s1".into())]);
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "stopped"})))).is_empty());
    reduce(&mut s, Msg::TurnStopped(Ok(json!({"status": "stopped"}))));
    assert_eq!(s.chat("p").turn.phase, Phase::Idle);
    let view = held.entry("s1".to_owned()).or_default().hold("go left");
    assert!(reduce(&mut s, Msg::QueueChanged("s1".into(), Box::new(hold), Ok(view))).is_empty(), "no turn runs: the held row is not posted");
    let c = s.chat("p");
    assert_eq!(tray(&s), vec!["go left".to_owned()], "the message the loop never took stays in the tray");
    assert!(c.queue_prompt, "the end of the turn asks what to do with it");
    assert!(!c.streaming);
    assert!(
        !c.items.iter().any(|i| matches!(i, ChatItem::User { text, .. } if text == "go left")),
        "a queued message never stands in the transcript: {:?}",
        c.items
    );
    assert_eq!(held["s1"].texts(), vec!["go left"], "the session holds it: a reloaded window finds it there");
    assert!(step(&mut s, &mut held, Msg::QueueDiscardRemaining("p".into())).is_empty());
    assert!(s.chat("p").queue.is_empty() && !s.chat("p").queue_prompt);
    assert!(held["s1"].rows.is_empty(), "and the person chose to let it go: the session does not hold it either");
}
#[test]
fn a_queued_frame_for_a_row_the_server_s_answer_took_adds_no_row_and_the_stopped_turn_ends_cleanly() {
    let (mut s, mut held) = steering();
    s.chat_mut("p").draft = "go left".into();
    assert!(queued(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty());
    let c = s.chat("p");
    assert!(c.queue.is_empty() && c.queue_in_flight.is_none(), "the server's answer took the row out of the tray: {:?}", c.queue);
    assert!(matches!(c.items.last(), Some(ChatItem::User { text, steered, .. }) if text == "go left" && *steered), "and marked its line");
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text("working".into())));
    assert!(matches!(s.chat("p").items.last(), Some(ChatItem::Assistant { live: true, .. })), "the turn's text goes on under the message, in a block of its own");
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Queued("go left".into())));
    assert_eq!(s.chat("p").items.len(), 2, "the turn ended under the message after all: its `queued` frame stands no second row: {:?}", s.chat("p").items);
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "stopped"}))));
    assert_eq!(s.chat("p").turn.phase, Phase::Idle);
    assert!(
        matches!(s.chat("p").items.as_slice(), [ChatItem::User { text, steered: true, .. }, ChatItem::Assistant { status, .. }] if text == "go left" && status.as_deref() == Some("stopped")),
        "the message once, and the stopped turn under it with its own status: no empty bubble follows either: {:?}",
        s.chat("p").items
    );
}
#[test]
fn a_turn_that_ends_under_a_waiting_item_asks_send_or_discard() {
    let (mut s, mut held) = steering();
    s.chat_mut("p").draft = "first".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)], "the head is posted; the session has not answered yet");
    s.chat_mut("p").draft = "too late".into();
    assert!(step(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty(), "the second waits behind the posted head");
    assert_eq!(tray(&s), vec!["first", "too late"]);
    assert!(held.get_mut("s1").unwrap().take(1), "the turn took it: the session's queue no longer holds it");
    assert_eq!(
        reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "done"})))),
        vec![Effect::LoadSession("s1".into())],
        "the stream ended before the session said what became of the posted row: the session is read again, its transcript holds it"
    );
    let c = s.chat("p");
    assert_eq!(c.turn.phase, Phase::Idle);
    assert!(c.queue_prompt, "the row left is not silently dropped: the person is asked");
    assert!(!c.items.iter().any(|i| matches!(i, ChatItem::User { text, .. } if text == "too late")), "it is not silently shown either");
    let read = shown("s1", false, vec![json!({"id": 1, "at": "t1", "role": "user", "text": "first", "status": "steered"})], &held["s1"].view());
    assert!(reduce(&mut s, Msg::SessionLoaded(Ok(read))).is_empty(), "no turn runs: nothing is posted");
    assert_eq!(tray(&s), vec!["too late".to_owned()], "the posted row stands in the transcript now; the waiting one is still the person's");
    assert!(s.chat("p").queue_in_flight.is_none() && s.chat("p").queue_prompt);
    assert_eq!(reduce(&mut s, Msg::QueueSendRemaining("p".into())), vec![Effect::QueueStart("s1".into(), "p".into(), 2)], "the head opens a turn of its own");
    assert!(s.chat("p").queue_in_flight == Some(2) && !s.chat("p").queue_prompt);
    assert!(matches!(s.chat("p").items.last(), Some(ChatItem::User { text, steered, .. }) if text == "too late" && !*steered), "it shows at once as the person's message, not marked steered: it opened a turn of its own");
    assert!(step(&mut s, &mut held, Msg::QueueTaken("s1".into(), 2)).is_empty(), "nothing else waits");
    assert!(s.chat("p").queue.is_empty() && s.chat("p").queue_in_flight.is_none());
}
#[test]
fn the_queue_keeps_order_and_edits_deletes_clears_and_moves_only_waiting_items() {
    let (mut s, mut held) = steering();
    s.chat_mut("p").draft = "one".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)], "the head is posted");
    assert!(held.get_mut("s1").unwrap().take(1), "the turn has it, so the session's queue no longer does; the window has not heard the answer yet");
    for text in ["two", "three"] {
        s.chat_mut("p").draft = text.into();
        assert!(step(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty(), "the rest wait behind the posted head");
    }
    assert_eq!(tray(&s), vec!["one", "two", "three"]);
    assert_eq!(held["s1"].texts(), vec!["two", "three"], "the head is the turn's; the rest are the session's");
    assert_eq!(s.chat("p").queue_in_flight, Some(1));
    step(&mut s, &mut held, Msg::QueueSelect("p".into(), 3));
    assert!(step(&mut s, &mut held, Msg::QueueMove("p".into(), -1)).is_empty());
    assert_eq!(tray(&s), vec!["one", "three", "two"]);
    assert_eq!(held["s1"].texts(), vec!["three", "two"], "the session's order is the window's");
    step(&mut s, &mut held, Msg::QueueMove("p".into(), -1));
    assert_eq!(tray(&s), vec!["one", "three", "two"], "nothing moves above the message the agent has");
    step(&mut s, &mut held, Msg::QueueBeginEdit("p".into(), 3));
    assert!(step(&mut s, &mut held, Msg::QueueSaveEdit("p".into(), "three, edited".into())).is_empty());
    assert_eq!(tray(&s), vec!["one", "three, edited", "two"]);
    assert_eq!(held["s1"].texts(), vec!["three, edited", "two"], "the edit is the session's too");
    step(&mut s, &mut held, Msg::QueueDelete("p".into(), 2));
    assert_eq!(tray(&s), vec!["one", "three, edited"]);
    assert_eq!(held["s1"].texts(), vec!["three, edited"]);
    assert_eq!(
        step(&mut s, &mut held, Msg::QueueSent("s1".into(), 1, Ok(QueuedReply::Steered))),
        vec![Effect::QueueSend("s1".into(), "p".into(), 3)],
        "the server's answer takes the head out of the tray at once, and the next head goes out"
    );
    assert_eq!(tray(&s), vec!["three, edited"], "the taken row is neither counted nor shown");
    assert_eq!(s.chat("p").queue_in_flight, Some(3));
    step(&mut s, &mut held, Msg::QueueDelete("p".into(), 3));
    assert_eq!(tray(&s), vec!["three, edited"], "a posted item cannot be taken back");
    step(&mut s, &mut held, Msg::QueueBeginEdit("p".into(), 3));
    assert_eq!(s.chat("p").queue_edit, None, "nor edited: the agent has it");
    assert!(posted(&mut s, &mut held, vec![Effect::QueueSend("s1".into(), "p".into(), 3)]).is_empty(), "nothing waits behind it");
    assert!(s.chat("p").queue.is_empty() && s.chat("p").queue_in_flight.is_none(), "and the tray is the session's empty queue");
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Steered("one".into()))).is_empty(), "the stream's frames for both rows take nothing more");
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Steered("three, edited".into()))).is_empty());
    let c = s.chat("p");
    let steered: Vec<&str> = c.items.iter().filter_map(|i| match i {
        ChatItem::User { text, steered: true, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert_eq!(steered, vec!["one", "three, edited"], "both stand in the transcript as steered, top first, once each: {:?}", c.items);
    s.chat_mut("p").draft = "four".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 4)], "the turn still runs: the next head goes out at once");
    s.chat_mut("p").draft = "five".into();
    assert!(step(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty(), "and the row behind it waits while it is on its way");
    assert_eq!(tray(&s), vec!["four", "five"]);
    step(&mut s, &mut held, Msg::QueueClear("p".into()));
    assert_eq!(tray(&s), vec!["four"], "the posted one stays");
    assert_eq!(held["s1"].texts(), Vec::<&str>::new(), "the rest are the session's no longer");
}
#[test]
fn a_queued_row_can_be_taken_to_the_top_and_goes_out_before_the_rest() {
    let (mut s, mut held) = steering();
    s.chat_mut("p").draft = "one".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)]);
    assert!(held.get_mut("s1").unwrap().take(1), "the turn has it; the window has not heard yet");
    for text in ["two", "three"] {
        s.chat_mut("p").draft = text.into();
        assert!(step(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty());
    }
    step(&mut s, &mut held, Msg::QueuePostNow("p".into(), 3));
    assert_eq!(tray(&s), vec!["one", "three", "two"]);
    assert_eq!(held["s1"].texts(), vec!["three", "two"]);
    assert_eq!(
        step(&mut s, &mut held, Msg::QueueSent("s1".into(), 1, Ok(QueuedReply::Steered))),
        vec![Effect::QueueSend("s1".into(), "p".into(), 3)],
        "the server's answer takes the head out of the tray, and the row taken to the top goes out before the rest"
    );
}
#[test]
fn the_queue_posts_the_next_head_with_the_server_s_answer_and_a_late_frame_takes_nothing_else() {
    let (mut s, mut held) = steering();
    s.chat_mut("p").draft = "one".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)]);
    s.chat_mut("p").draft = "two".into();
    assert!(step(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty(), "the second waits behind the posted head");
    s.chat_mut("p").draft = "three".into();
    assert!(step(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty());
    assert_eq!(tray(&s), vec!["one", "two", "three"]);
    assert_eq!(
        posted(&mut s, &mut held, vec![Effect::QueueSend("s1".into(), "p".into(), 1)]),
        vec![Effect::QueueSend("s1".into(), "p".into(), 2)],
        "the server's answer, not the stream's frame, is what lets the next head go out"
    );
    assert_eq!(tray(&s), vec!["two", "three"]);
    assert_eq!(s.chat("p").queue_in_flight, Some(2), "the second is on its way: the server has not answered yet");
    assert_eq!(held["s1"].texts(), vec!["two", "three"], "the session holds the second until the turn takes it");
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text("working".into())));
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Steered("one".into()))).is_empty(), "the loop delivers the first while the second is on its way");
    let c = s.chat("p");
    assert_eq!(tray(&s), vec!["two", "three"], "the frame is the first's, long gone from the tray: it takes neither row the session still holds: {:?}", c.queue);
    assert_eq!(c.queue_in_flight, Some(2), "and the second is still the one on its way, not posted twice");
    let steered: Vec<&str> = c.items.iter().filter_map(|i| match i {
        ChatItem::User { text, steered: true, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert_eq!(steered, vec!["one"], "only the first stands as steered: the frame marked no other row: {:?}", c.items);
    assert_eq!(posted(&mut s, &mut held, vec![Effect::QueueSend("s1".into(), "p".into(), 2)]), vec![Effect::QueueSend("s1".into(), "p".into(), 3)], "the answer for the second takes it out and posts the third");
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Steered("two".into()))).is_empty());
    assert_eq!(tray(&s), vec!["three"], "the frame for the second took nothing: the third is on its way");
    assert_eq!(s.chat("p").queue_in_flight, Some(3));
    assert_eq!(posted(&mut s, &mut held, vec![Effect::QueueSend("s1".into(), "p".into(), 3)]), Vec::<Effect>::new(), "nothing waits behind the third");
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Steered("three".into()))).is_empty());
    let c = s.chat("p");
    assert!(c.queue.is_empty() && c.queue_in_flight.is_none(), "the tray is the session's empty queue");
    assert!(c.queue_owed.is_empty(), "every frame the answers owed has come: {:?}", c.queue_owed);
    let steered: Vec<&str> = c.items.iter().filter_map(|i| match i {
        ChatItem::User { text, steered: true, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert_eq!(steered, vec!["one", "two", "three"], "each stands in the transcript as steered, once, top first: {:?}", c.items);
}

#[test]
fn a_frame_that_reaches_the_window_before_the_server_s_answer_takes_its_own_row_and_the_late_answer_adds_nothing() {
    let (mut s, mut held) = steering();
    s.chat_mut("p").draft = "go left".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)]);
    s.chat_mut("p").draft = "and this".into();
    assert!(step(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty(), "the second waits behind the posted head");
    assert!(held.get_mut("s1").unwrap().take(1), "the turn took the first: on this stream its frame reaches the window before the answer does");
    assert_eq!(
        reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Steered("go left".into()))),
        vec![Effect::QueueSend("s1".into(), "p".into(), 2)],
        "the frame takes the first out of the tray, and the second goes out"
    );
    assert_eq!(tray(&s), vec!["and this"]);
    assert_eq!(s.chat("p").queue_in_flight, Some(2));
    assert_eq!(posted(&mut s, &mut held, vec![Effect::QueueSend("s1".into(), "p".into(), 2)]), Vec::<Effect>::new(), "nothing waits behind the second");
    assert!(reduce(&mut s, Msg::QueueSent("s1".into(), 1, Ok(QueuedReply::Steered))).is_empty(), "the first's answer, late, adds nothing: its row left with the frame");
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Steered("and this".into()))).is_empty());
    let c = s.chat("p");
    assert!(c.queue.is_empty() && c.queue_in_flight.is_none(), "the tray is the session's empty queue: {:?}", c.queue);
    assert!(c.queue_owed.is_empty(), "no frame is owed: both came: {:?}", c.queue_owed);
    let steered: Vec<&str> = c.items.iter().filter_map(|i| match i {
        ChatItem::User { text, steered: true, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert_eq!(steered, vec!["go left", "and this"], "both stand in the transcript as steered, once each: {:?}", c.items);
}
#[test]
fn a_reload_that_finds_the_posted_steer_in_the_transcript_takes_it_out_of_the_tray() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let mut held = Held::new();
    let running: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "busy": true})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(running)));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    s.chat_mut("p").draft = "两个都重新插了".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)], "the session held it and the running turn is asked for it");
    assert!(held.get_mut("s1").unwrap().take(1), "the turn took it; the answer has not reached this window: only a read of the session can tell it");
    assert_eq!(s.chat("p").queue_in_flight, Some(1));
    assert_eq!(tray(&s), vec!["两个都重新插了"], "so the row is still in the tray, on its way");
    let loaded: Session = serde_json::from_value(json!({
        "id": "s1", "project": "p", "busy": true, "queue": [], "queue_revision": 2,
        "messages": [
            {"id": 1, "at": "t1", "role": "user", "text": "wake round"},
            {"id": 2, "at": "t2", "role": "user", "text": "两个都重新插了", "status": "steered"},
            {"id": 3, "at": "t3", "role": "assistant", "text": "both reconnected", "status": "done"}
        ]
    })).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(loaded)));
    let c = s.chat("p");
    assert!(c.queue.is_empty() && c.queue_in_flight.is_none(), "the transcript holds the row the window posted, and the session's queue no longer does: {:?}", c.queue);
    assert!(
        c.items.iter().any(|i| matches!(i, ChatItem::User { text, steered: true, .. } if text == "两个都重新插了")),
        "it stands in the conversation as the person's steered message: {:?}",
        c.items
    );
    assert!(!c.queue_prompt, "nothing is left to ask about");
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Steered("两个都重新插了".into()))).is_empty(), "the frame for it, if this window still reads the turn's stream, adds nothing");
    let c = s.chat("p");
    assert!(c.queue.is_empty() && c.queue_in_flight.is_none());
    assert_eq!(c.items.iter().filter(|i| matches!(i, ChatItem::User { text, .. } if text == "两个都重新插了")).count(), 1, "and the transcript holds it once: {:?}", c.items);
}
#[test]
fn a_reload_after_the_turn_ended_takes_the_delivered_row_and_asks_about_the_rest() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let mut held = Held::new();
    let first: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "busy": false})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(first)));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    s.chat_mut("p").draft = "one".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)], "the first is posted; the session has not answered yet");
    assert!(held.get_mut("s1").unwrap().take(1), "the turn took it; the window has not heard");
    s.chat_mut("p").draft = "two".into();
    assert!(step(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty());
    assert_eq!(tray(&s), vec!["one", "two"], "the first was posted, the second waits");
    let loaded = shown("s1", false, vec![
        json!({"id": 1, "at": "t1", "role": "user", "text": "one", "status": "delivered"}),
        json!({"id": 2, "at": "t2", "role": "assistant", "text": "done", "status": "done"}),
    ], &held["s1"].view());
    reduce(&mut s, Msg::SessionLoaded(Ok(loaded)));
    let c = s.chat("p");
    assert_eq!(tray(&s), vec!["two"], "the delivered row leaves; the waiting one stays");
    assert!(c.queue_in_flight.is_none());
    assert!(c.queue_prompt, "the turn is over: the row left asks send or discard");
}
#[test]
fn a_reload_after_the_turn_ended_lets_a_leftover_go_back_to_waiting() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let mut held = Held::new();
    let first: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "busy": false})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(first)));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    s.chat_mut("p").draft = "go left".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)]);
    assert_eq!(s.chat("p").queue_in_flight, Some(1), "the row is posted; the session has not answered yet");
    let loaded = shown("s1", false, vec![], &held["s1"].view());
    reduce(&mut s, Msg::SessionLoaded(Ok(loaded)));
    let c = s.chat("p");
    assert_eq!(tray(&s), vec!["go left"], "the row is not lost: the session still holds it");
    assert!(c.queue_in_flight.is_none(), "no turn runs: nothing is on its way any more");
    assert!(c.queue_prompt, "and the person is asked what to do with it");
}
#[test]
fn a_row_posted_into_a_turn_no_stream_of_ours_will_answer_can_be_dismissed_and_the_server_s_late_answer_adds_nothing() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let mut held = Held::new();
    let loaded: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "busy": true})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(loaded)));
    s.chat_mut("p").draft = "go left".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)], "the row is posted; the session has not answered yet");
    s.chat_mut("p").draft = "and this".into();
    assert!(step(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty(), "the second waits behind the posted head");
    assert_eq!(tray(&s), vec!["go left", "and this"]);
    assert_eq!(s.chat("p").queue_in_flight, Some(1));
    assert!(!s.chat("p").turn.attached, "the turn was found running: this window has no stream of it");
    assert_eq!(
        step(&mut s, &mut held, Msg::QueueDelete("p".into(), 1)),
        vec![Effect::QueueSend("s1".into(), "p".into(), 2)],
        "the ✕ on the posted row asks nothing of the server: the request is on its way and cannot be unsent. The row behind goes out now that the head is gone"
    );
    assert_eq!(tray(&s), vec!["and this"], "the waiting row is still the person's");
    assert_eq!(s.chat("p").queue_in_flight, Some(2));

    assert!(held.get_mut("s1").unwrap().take(1), "the turn had taken the dismissed row already when the ✕ came: nothing is left to take");
    assert!(step(&mut s, &mut held, Msg::QueueSent("s1".into(), 1, Ok(QueuedReply::Steered))).is_empty(), "the server's answer for a row the person let go stands nothing");
    let c = s.chat("p");
    assert!(tray(&s) == vec!["and this"] && c.queue_in_flight == Some(2) && !c.queue_prompt, "nothing of it comes back, and the row on its way is left alone: {:?}", c.queue);
    assert!(c.items.is_empty(), "and nothing is marked steered that the person dismissed: {:?}", c.items);
}
#[test]
fn a_row_posted_into_a_turn_no_stream_of_ours_will_answer_leaves_the_tray_with_the_server_s_answer() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let mut held = Held::new();
    let loaded: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "busy": true, "messages": [
        {"id": 1, "at": "t1", "role": "user", "text": "Tick: read the state of my tasks"},
        {"id": 2, "at": "t2", "role": "assistant", "text": "working on it", "status": "done"}
    ]})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(loaded)));
    assert!(!s.chat("p").turn.attached, "the turn was found running: this window has no stream of it");
    s.chat_mut("p").draft = "为什么在老版本的那边回复很快？".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)]);
    assert_eq!(tray(&s), vec!["为什么在老版本的那边回复很快？"], "held by the session, the row waits in the tray, on its way into the turn");
    assert_eq!(s.chat("p").queue_in_flight, Some(1));
    assert!(held.get_mut("s1").unwrap().take(1), "the turn takes it: the session's queue no longer holds it");
    assert_eq!(
        reduce(&mut s, Msg::QueueSent("s1".into(), 1, Ok(QueuedReply::Steered))),
        vec![Effect::QueueLoad("s1".into())],
        "nothing else waits: the answer asks for the session's queue again, the moment the tray changes"
    );
    assert!(settle(&mut s, &mut held, vec![Effect::QueueLoad("s1".into())]).is_empty(), "and the read, holding nothing, adds nothing");
    let c = s.chat("p");
    assert!(c.queue.is_empty() && c.queue_outbox.is_empty() && c.queue_in_flight.is_none(), "no stream will ever say `steered`: the server's answer is the last this window hears of the row, and the tray is the session's queue, nothing older: {:?}", c.queue);
    assert!(matches!(c.items.last(), Some(ChatItem::User { id: None, text, steered: true, delivery: None, sent_after: 2, .. }) if text == "为什么在老版本的那边回复很快？"), "the transcript holds it as the person's steered message, as the stream's `steered` would have it: {:?}", c.items);
    assert!(!c.queue_prompt && c.hint.is_none(), "nothing is asked and nothing is refused");

    let lagging = shown("s1", true, vec![json!({"id": 1, "at": "t1", "role": "user", "text": "Tick: read the state of my tasks"}), json!({"id": 2, "at": "t2", "role": "assistant", "text": "working on it", "status": "done"})], &held["s1"].view());
    assert!(reduce(&mut s, Msg::SessionLoaded(Ok(lagging))).is_empty(), "a read of the session whose transcript does not hold the row yet asks for nothing");
    let c = s.chat("p");
    assert!(c.queue.is_empty() && c.queue_in_flight.is_none(), "and brings nothing back on its way: the tray is the session's queue, which holds nothing: {:?}", c.queue);
    assert!(c.items.iter().filter(|i| matches!(i, ChatItem::User { text, steered: true, .. } if text == "为什么在老版本的那边回复很快？")).count() == 1, "the window's steered copy stands once: {:?}", c.items);
}
#[test]
fn clear_all_frees_a_posted_row_no_stream_of_ours_will_answer_and_the_server_s_late_answer_adds_nothing() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let mut held = Held::new();
    let loaded: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "busy": true})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(loaded)));
    s.chat_mut("p").draft = "one".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)]);
    s.chat_mut("p").draft = "two".into();
    assert!(step(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty(), "the second waits behind the posted head");
    assert_eq!(tray(&s), vec!["one", "two"]);
    assert_eq!(s.chat("p").queue_in_flight, Some(1));
    assert!(step(&mut s, &mut held, Msg::QueueClear("p".into())).is_empty());
    let c = s.chat("p");
    assert!(c.queue.is_empty() && c.queue_in_flight.is_none(), "Clear all frees the posted row too: {:?}", c.queue);
    assert!(held["s1"].rows.is_empty(), "and the session holds nothing");
    assert!(!held.get_mut("s1").unwrap().take(1), "the turn had the first already when the discard arrived: nothing is left to take");
    assert!(reduce(&mut s, Msg::QueueSent("s1".into(), 1, Ok(QueuedReply::Steered))).is_empty(), "the server's answer for a row the person let go stands nothing");
    let c = s.chat("p");
    assert!(c.queue.is_empty() && c.queue_in_flight.is_none() && c.items.is_empty(), "nothing of it comes back: {:?}", c.items);
}
#[test]
fn a_posted_row_taken_while_no_stream_will_answer_lets_the_row_behind_it_go() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let mut held = Held::new();
    let loaded: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "busy": true})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(loaded)));
    s.chat_mut("p").draft = "one".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)]);
    s.chat_mut("p").draft = "two".into();
    assert!(step(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty(), "the second waits behind the posted head: one goes out at a time");
    assert_eq!(tray(&s), vec!["one", "two"]);
    assert_eq!(s.chat("p").queue_in_flight, Some(1));
    assert!(held.get_mut("s1").unwrap().take(1), "the turn takes the first");
    let fx = reduce(&mut s, Msg::QueueSent("s1".into(), 1, Ok(QueuedReply::Steered)));
    assert!(matches!(fx.as_slice(), [Effect::QueueSend(sid, _, 2), Effect::QueueLoad(read)] if sid == "s1" && read == "s1"), "the server's answer is all this window will hear of the first: the row behind goes out at once, the tray is not held by a row on its way for ever, and the session's queue is read again behind it: {fx:?}");
    assert_eq!(tray(&s), vec!["two"], "the waiting row is still the person's; the taken one is not counted");
    assert_eq!(s.chat("p").queue_in_flight, Some(2));
    assert!(settle(&mut s, &mut held, vec![Effect::QueueLoad("s1".into())]).is_empty(), "the read holds only the row on its way, which stays as it is");
    assert_eq!(tray(&s), vec!["two"]);
    assert!(held.get_mut("s1").unwrap().take(2));
    assert!(step(&mut s, &mut held, Msg::QueueSent("s1".into(), 2, Ok(QueuedReply::Steered))).is_empty());
    let c = s.chat("p");
    let steered: Vec<&str> = c.items.iter().filter_map(|i| match i {
        ChatItem::User { text, steered: true, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert_eq!(steered, vec!["one", "two"], "both stand in the transcript as steered, top first: {:?}", c.items);
    assert!(c.queue.is_empty() && c.queue_in_flight.is_none(), "and the tray is the session's empty queue: {:?}", c.queue);
}
#[test]
fn a_reload_that_takes_the_posted_row_posts_the_row_behind_it() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let mut held = Held::new();
    let loaded: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "busy": true})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(loaded)));
    s.chat_mut("p").draft = "first".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)]);
    s.chat_mut("p").draft = "second".into();
    assert!(step(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty(), "the second waits behind the posted head");
    assert!(held.get_mut("s1").unwrap().take(1), "the turn takes the first; the window has not heard it yet");
    let grown = shown("s1", true, vec![json!({"id": 1, "at": "t1", "role": "user", "text": "first", "status": "steered"})], &held["s1"].view());
    let fx = reduce(&mut s, Msg::SessionLoaded(Ok(grown)));
    assert_eq!(fx, vec![Effect::QueueSend("s1".into(), "p".into(), 2)], "no stream of ours will answer the tray: it must not stall");
    assert_eq!(tray(&s), vec!["second"], "the taken row left");
    assert_eq!(s.chat("p").queue_in_flight, Some(2), "the row behind it is posted");
    assert!(held.get_mut("s1").unwrap().take(2));
    assert!(step(&mut s, &mut held, Msg::QueueSent("s1".into(), 2, Ok(QueuedReply::Steered))).is_empty());
    assert!(s.chat("p").queue.is_empty() && s.chat("p").queue_in_flight.is_none(), "and once the server answers, that one leaves too: nothing waits");
}
#[test]
fn an_older_message_with_the_same_words_does_not_take_a_fresh_row_out_of_the_tray() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let mut held = Held::new();
    let read: Session = serde_json::from_value(json!({
        "id": "s1", "project": "p", "busy": false, "queue": [], "queue_revision": 0,
        "messages": [{"id": 1, "at": "t1", "role": "user", "text": "yes", "status": "delivered"}, {"id": 2, "at": "t2", "role": "assistant", "text": "done", "status": "done"}]
    })).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(read.clone())));
    let mut running = read.clone();
    running.busy = true;
    reduce(&mut s, Msg::SessionLoaded(Ok(running.clone())));
    s.chat_mut("p").draft = "yes".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)]);
    assert_eq!(s.chat("p").queue_in_flight, Some(1));
    let mut again = running;
    let view = held["s1"].view();
    again.queue = view.queue;
    again.queue_revision = view.revision;
    reduce(&mut s, Msg::SessionLoaded(Ok(again)));
    let c = s.chat("p");
    assert_eq!(tray(&s), vec!["yes"], "the earlier `yes` is before the last read: it is not this row");
    assert_eq!(c.queue_in_flight, Some(1), "the fresh row is still on its way");
}
#[test]
fn text_tool_text_keeps_stream_order_and_a_fold_choice_is_per_message_group() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::TurnStarted("p".into()));
    for ev in [
        StreamEvent::Text("before".into()),
        StreamEvent::Tool { phase: "start".into(), name: "bash".into(), summary: "one".into(), description: None, arguments: None },
        StreamEvent::Tool { phase: "end".into(), name: "bash".into(), summary: "ok".into(), description: None, arguments: None },
        StreamEvent::Tool { phase: "start".into(), name: "bash".into(), summary: "two".into(), description: None, arguments: None },
        StreamEvent::Tool { phase: "end".into(), name: "bash".into(), summary: "ok".into(), description: None, arguments: None },
        StreamEvent::Text("after".into()),
    ] {
        reduce(&mut s, Msg::ChatEvent("p".into(), ev));
    }
    let ChatItem::Assistant { parts, .. } = &s.chat("p").items[0] else { panic!() };
    assert_eq!(parts.iter().map(|p| match p { AssistantPart::Text(t) => format!("t:{t}"), AssistantPart::Thinking(t) => format!("k:{t}"), AssistantPart::Tool(t) => format!("c:{}", t.arg), AssistantPart::Files(f) => format!("f:{}", f.len()) }).collect::<Vec<_>>(), vec!["t:before", "c:one", "c:two", "t:after"], "the answer text stays last");
    let groups = crate::toolrow::tool_groups(parts);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].first_tool, 0);
    reduce(&mut s, Msg::ToggleToolGroup("p".into(), 0, 0));
    assert!(s.chat("p").expanded_tool_groups.contains(&(0, 0)));
    reduce(&mut s, Msg::ToggleToolGroup("p".into(), 0, 0));
    assert!(!s.chat("p").expanded_tool_groups.contains(&(0, 0)));
}

#[test]
fn a_group_with_a_failed_call_folds_like_any_other_and_the_first_click_opens_it() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    reduce(&mut s, Msg::TurnStarted("p".into()));
    for (command, verdict) in [("one", "ok"), ("two", "error: test failed")] {
        for phase in ["start", "end"] {
            let summary = if phase == "start" { command } else { verdict };
            reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Tool { phase: phase.into(), name: "bash".into(), summary: summary.into(), description: None, arguments: None }));
        }
    }
    let ChatItem::Assistant { parts, .. } = &s.chat("p").items[0] else { panic!() };
    assert_eq!(crate::toolrow::tool_groups(parts)[0].failed, 1, "the group counts its failure");
    assert!(!assistant_tool(parts, 1).unwrap().expanded, "the failed call's own row stays folded");
    reduce(&mut s, Msg::ToggleToolGroup("p".into(), 0, 0));
    assert!(s.chat("p").expanded_tool_groups.contains(&(0, 0)), "the first click opens it, as it opens any other group");
    reduce(&mut s, Msg::ToggleToolGroup("p".into(), 0, 0));
    assert!(!s.chat("p").expanded_tool_groups.contains(&(0, 0)), "the second folds it again");
}

#[test]
fn the_whole_trace_fold_is_kept_per_message_and_a_new_turn_starts_folded() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let turn = |s: &mut AppState, one: &str, two: &str| {
        reduce(s, Msg::TurnStarted("p".into()));
        for ev in [
            StreamEvent::Tool { phase: "start".into(), name: "bash".into(), summary: one.into(), description: None, arguments: None },
            StreamEvent::Tool { phase: "end".into(), name: "bash".into(), summary: "ok".into(), description: None, arguments: None },
            StreamEvent::Text("and then".into()),
            StreamEvent::Tool { phase: "start".into(), name: "bash".into(), summary: two.into(), description: None, arguments: None },
            StreamEvent::Tool { phase: "end".into(), name: "bash".into(), summary: "ok".into(), description: None, arguments: None },
            StreamEvent::Done(json!({"status": "done"})),
        ] {
            reduce(s, Msg::ChatEvent("p".into(), ev));
        }
    };
    let hidden = |s: &AppState, i: usize| {
        let c = s.chat("p");
        let ChatItem::Assistant { parts, live, .. } = &c.items[i] else { panic!("message {i} is the agent's") };
        let groups = crate::toolrow::tool_groups(parts);
        crate::trace::fold(*live, crate::trace::anchors(parts, &groups).len(), crate::trace::any_failed(parts), c.expanded_earlier_steps.contains(&i)).hide
    };
    turn(&mut s, "one", "two");
    turn(&mut s, "three", "four");
    assert_eq!((hidden(&s, 0), hidden(&s, 1)), (2, 2), "both finished turns fold their two rows");
    reduce(&mut s, Msg::ToggleEarlierSteps("p".into(), 1));
    assert_eq!((hidden(&s, 0), hidden(&s, 1)), (2, 0), "opening is the one message's choice");
    turn(&mut s, "five", "six");
    assert_eq!((hidden(&s, 0), hidden(&s, 1), hidden(&s, 2)), (2, 0, 2), "a new turn in the session starts folded, and the choice stays with the message it was made on");
    reduce(&mut s, Msg::ToggleEarlierSteps("p".into(), 1));
    assert_eq!(hidden(&s, 1), 2, "a second click folds it again");
    assert!(s.chat("p").expanded_earlier_steps.is_empty());
}

#[test]
fn stored_messages_become_items_and_an_ended_session_says_so() {
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    let sess: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "role": "developer", "ended": true, "busy": false,
        "messages": [{"id":1,"at":"t","role":"user","text":"hi"},{"id":2,"at":"t","role":"assistant","text":"there","status":"done"}]})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(sess)));
    let c = s.chat("p");
    assert_eq!(c.items.len(), 2);
    assert_eq!(c.hint.as_deref(), Some(strings::t("chat.ended")));
}

#[test]
fn the_older_line_appears_only_when_messages_are_left_out_and_a_page_keeps_the_tail() {
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    let tail: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "role": "developer", "older_count": 4, "total_messages": 6,
        "messages": [{"id":5,"at":"t","role":"user","text":"five"},{"id":6,"at":"t","role":"assistant","text":"six","status":"done"}]})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(tail)));
    let c = s.chat("p");
    assert_eq!(c.history.iter().map(|m| m.id).collect::<Vec<_>>(), vec![5, 6]);
    assert!(c.older_line().is_some(), "four messages are left out");

    assert_eq!(reduce(&mut s, Msg::LoadOlderChat("p".into())), vec![Effect::LoadSessionPage("s1".into(), 5)]);
    assert!(s.chat("p").older_loading);
    assert!(s.chat("p").older_line().is_some(), "the line stays while the page is on its way");
    assert!(reduce(&mut s, Msg::LoadOlderChat("p".into())).is_empty(), "no second request while one is in flight");

    let page: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "role": "developer", "older_count": 2,
        "messages": [{"id":3,"at":"t","role":"user","text":"three"},{"id":4,"at":"t","role":"assistant","text":"four","status":"done"}]})).unwrap();
    let before = s.chat("p").items.clone();
    reduce(&mut s, Msg::SessionPageLoaded("s1".into(), Ok(page)));
    let c = s.chat("p");
    assert!(!c.older_loading);
    assert_eq!(c.history.iter().map(|m| m.id).collect::<Vec<_>>(), vec![3, 4, 5, 6], "the page goes before the tail, with nothing duplicated");
    assert_eq!(c.items.len(), 4);
    assert_eq!(edits_between(&before, &c.items), vec![crate::viewport::RowEdit { at: 0, removed: 0, added: 2 }], "the frame is told which rows were inserted above");
    assert!(c.older_line().is_some());

    let rest: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "role": "developer", "older_count": 0,
        "messages": [{"id":1,"at":"t","role":"user","text":"one"},{"id":2,"at":"t","role":"assistant","text":"two","status":"done"}]})).unwrap();
    let before = s.chat("p").items.clone();
    reduce(&mut s, Msg::SessionPageLoaded("s1".into(), Ok(rest)));
    let c = s.chat("p");
    assert_eq!(c.history.len(), 6);
    assert_eq!(c.older_line(), None, "everything is loaded: no line");
    assert_eq!(edits_between(&before, &c.items), vec![crate::viewport::RowEdit { at: 0, removed: 0, added: 2 }]);

    let mut short = AppState::default();
    short.open_chat("p", "s2");
    let whole: Session = serde_json::from_value(json!({"id": "s2", "project": "p", "role": "developer", "older_count": 0,
        "messages": [{"id":1,"at":"t","role":"user","text":"one"}]})).unwrap();
    reduce(&mut short, Msg::SessionLoaded(Ok(whole)));
    assert_eq!(short.chat("p").older_line(), None);
    assert!(reduce(&mut short, Msg::LoadOlderChat("p".into())).is_empty(), "nothing older to ask for");
}

#[test]
fn a_page_inserted_above_keeps_the_live_tail_that_is_not_in_the_transcript_yet() {
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    let tail: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "role": "developer", "older_count": 4,
        "messages": [{"id":5,"at":"t","role":"user","text":"five"},{"id":6,"at":"t","role":"assistant","text":"six","status":"done"}]})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(tail)));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text("streaming now".into())));

    let page: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "role": "developer", "older_count": 2,
        "messages": [{"id":3,"at":"t","role":"user","text":"three"},{"id":4,"at":"t","role":"assistant","text":"four","status":"done"}]})).unwrap();
    reduce(&mut s, Msg::SessionPageLoaded("s1".into(), Ok(page)));
    let c = s.chat("p");
    assert_eq!(c.items.len(), 5, "the page's two rows are above the tail and the live row");
    assert!(matches!(c.items.last(), Some(ChatItem::Assistant { parts, live: true, .. }) if assistant_text(parts) == "streaming now"), "the live row still ends the transcript");
    assert_eq!(c.history.iter().map(|m| m.id).collect::<Vec<_>>(), vec![3, 4, 5, 6], "the transcript the cursor walks stays the stored one");
}

fn edits_between(before: &[ChatItem], after: &[ChatItem]) -> Vec<crate::viewport::RowEdit> {
    crate::viewport::item_edits(&item_keys(before), &item_keys(after))
}

fn missing(chat: &ChatState) -> usize {
    chat.older_count + chat.holes.iter().map(|hole| hole.missing).sum::<usize>()
}

fn row(id: i64, role: &str) -> Value {
    match role {
        "user" => json!({"id": id, "at": "t", "role": "user", "text": format!("message {id}")}),
        _ => json!({"id": id, "at": "t", "role": "assistant", "text": format!("message {id}"), "status": "done"}),
    }
}

fn page_of(id: &str, from: i64, to: i64, older_count: usize) -> Session {
    let rows: Vec<Value> = (from..=to).map(|i| row(i, if i % 2 == 0 { "assistant" } else { "user" })).collect();
    serde_json::from_value(json!({"id": id, "project": "p", "role": "developer", "older_count": older_count,
        "total_messages": older_count + rows.len(), "messages": rows})).unwrap()
}

#[test]
fn two_older_pages_stay_loaded_when_a_message_arrives_and_nothing_moves_above_the_reader() {
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    reduce(&mut s, Msg::SessionLoaded(Ok(page_of("s1", 251, 450, 250))));
    assert_eq!(reduce(&mut s, Msg::LoadOlderChat("p".into())), vec![Effect::LoadSessionPage("s1".into(), 251)]);
    reduce(&mut s, Msg::SessionPageLoaded("s1".into(), Ok(page_of("s1", 51, 250, 50))));
    assert_eq!(reduce(&mut s, Msg::LoadOlderChat("p".into())), vec![Effect::LoadSessionPage("s1".into(), 51)]);
    reduce(&mut s, Msg::SessionPageLoaded("s1".into(), Ok(page_of("s1", 1, 50, 0))));
    let c = s.chat("p");
    assert_eq!(c.history.len(), 450, "the two pages joined the tail");
    assert_eq!(c.older_count, 0);
    assert!(c.holes.is_empty());
    assert_eq!(c.older_line(), None);

    s.chat_mut("p").reader = Some(Reader { top: 120.0, following: false, unseen: false });
    let before = s.chat("p").items.clone();

    reduce(&mut s, Msg::SessionLoaded(Ok(page_of("s1", 252, 451, 251))));
    let c = s.chat("p");
    assert_eq!(c.history.first().map(|m| m.id), Some(1), "the pages the reader loaded are still held");
    assert_eq!(c.history.len(), 451);
    assert_eq!(c.history.last().map(|m| m.id), Some(451), "and the message that arrived is merged in, though the server's page no longer reaches as far back");
    assert_eq!(c.items.len(), 451);
    assert_eq!(edits_between(&before, &c.items), vec![crate::viewport::RowEdit { at: 450, removed: 0, added: 1 }], "the row went in at the foot: nothing above the reader moved");
    assert_eq!(c.older_count, 0, "the oldest held row is still the session's first");
    assert_eq!(c.older_line(), None);
}

#[test]
fn a_reload_that_reaches_above_the_held_rows_inserts_them_above_and_says_so() {
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    reduce(&mut s, Msg::SessionLoaded(Ok(page_of("s1", 101, 300, 100))));
    let before = s.chat("p").items.clone();

    reduce(&mut s, Msg::SessionLoaded(Ok(page_of("s1", 51, 301, 50))));
    let c = s.chat("p");
    assert_eq!(c.history.first().map(|m| m.id), Some(51), "the rows the reload reached back to are held");
    assert_eq!(c.history.len(), 251);
    assert_eq!(c.older_count, 50);
    assert_eq!(edits_between(&before, &c.items), vec![crate::viewport::RowEdit { at: 0, removed: 0, added: 50 }, crate::viewport::RowEdit { at: 200, removed: 0, added: 1 }], "the frame is told which rows went in above the reader and which at the foot");
    assert_eq!(c.items.len(), 251);
}

#[test]
fn a_reload_that_does_not_reach_the_held_rows_keeps_them_and_offers_the_missing_middle() {
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    reduce(&mut s, Msg::SessionLoaded(Ok(page_of("s1", 1, 2, 0))));
    assert_eq!(s.chat("p").older_line(), None, "a short session is complete: no line");
    let before = s.chat("p").items.clone();

    reduce(&mut s, Msg::SessionLoaded(Ok(page_of("s1", 101, 300, 100))));
    let c = s.chat("p");
    assert_eq!(c.history.first().map(|m| m.id), Some(1), "the rows the reader holds are not thrown away for a tail that does not reach them");
    assert_eq!(c.history.last().map(|m| m.id), Some(300), "and the tail the server sent is merged in");
    assert_eq!(c.history.len(), 202);
    assert_eq!(c.holes, vec![Hole { at: 2, missing: 98 }], "the rows between the two runs are named as missing, never glued over");
    assert_eq!(c.history.len() + missing(&c), 300, "every message of the session is either held, counted above the rows held, or named in the middle");
    assert_eq!(c.older_line(), None, "the oldest row held is the session's first: nothing is left out above it");
    assert_eq!(c.items.len(), 203, "the pane draws the two runs and the row that says what is missing between them");
    assert!(matches!(&c.items[2], ChatItem::Gap { missing: 98, before: 101 }));
    assert_eq!(c.gap_line(101, 98), strings::tf("chat.gap", &[("n", "98")]), "so the pane says how many are not loaded");
    assert_eq!(edits_between(&before, &c.items), vec![crate::viewport::RowEdit { at: 2, removed: 0, added: 201 }], "nothing went in above the reader");

    assert_eq!(reduce(&mut s, Msg::LoadGap("p".into(), 101)), vec![Effect::LoadSessionGap("s1".into(), 101)], "the middle can be loaded from the row after it");
    assert!(reduce(&mut s, Msg::LoadGap("p".into(), 101)).is_empty(), "no second request while one is on its way");
    assert_eq!(s.chat("p").gap_line(101, 98), strings::t("chat.gap_loading").to_owned());
    reduce(&mut s, Msg::GapPageLoaded("s1".into(), 101, Ok(page_of("s1", 51, 100, 50))));
    let c = s.chat("p");
    assert_eq!(c.history.len(), 252, "the page filled the newest rows of the middle");
    assert_eq!(c.holes, vec![Hole { at: 2, missing: 48 }], "and what it did not reach is still named");
    assert_eq!(c.history.len() + missing(&c), 300);
    assert!(c.hole_loading.is_empty());

    reduce(&mut s, Msg::GapPageLoaded("s1".into(), 51, Ok(page_of("s1", 3, 50, 2))));
    let c = s.chat("p");
    assert_eq!(c.history.len(), 300, "the second page closed the middle");
    assert!(c.holes.is_empty());
    assert_eq!(c.older_count, 0);
    assert!(!c.items.iter().any(|item| matches!(item, ChatItem::Gap { .. })));
}

#[test]
fn a_reader_who_loaded_every_page_keeps_them_when_two_turns_arrive_before_the_next_reload() {
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    reduce(&mut s, Msg::SessionLoaded(Ok(page_of("s1", 98, 100, 97))));
    while s.chat("p").older_count > 0 {
        let before = s.chat("p").history.first().map(|m| m.id).unwrap();
        let from = (before - 3).max(1);
        assert_eq!(reduce(&mut s, Msg::LoadOlderChat("p".into())), vec![Effect::LoadSessionPage("s1".into(), before)]);
        reduce(&mut s, Msg::SessionPageLoaded("s1".into(), Ok(page_of("s1", from, before - 1, (from - 1) as usize))));
    }
    let c = s.chat("p");
    assert_eq!(c.history.len(), 100, "the reader holds every row of the session");
    assert_eq!(c.older_line(), None);
    s.chat_mut("p").reader = Some(Reader { top: 10.0, following: false, unseen: false });
    let before = s.chat("p").items.clone();

    reduce(&mut s, Msg::SessionLoaded(Ok(page_of("s1", 102, 104, 101))));
    let c = s.chat("p");
    assert_eq!(c.history.len(), 103, "the four rows that arrived are merged in and nothing the reader holds is gone");
    assert_eq!(c.history.first().map(|m| m.id), Some(1));
    assert_eq!(c.holes, vec![Hole { at: 100, missing: 1 }], "the one row the page could not carry is named as missing");
    assert_eq!(edits_between(&before, &c.items), vec![crate::viewport::RowEdit { at: 100, removed: 0, added: 4 }], "the rows went in at the foot: the reader's place does not move");
    assert_eq!(reduce(&mut s, Msg::LoadGap("p".into(), 102)), vec![Effect::LoadSessionGap("s1".into(), 102)]);
    reduce(&mut s, Msg::GapPageLoaded("s1".into(), 102, Ok(page_of("s1", 101, 101, 100))));
    let c = s.chat("p");
    assert_eq!(c.history.len(), 104);
    assert!(c.holes.is_empty(), "the middle closed");
    assert_eq!(c.older_count, 0);
}

#[test]
fn a_reload_with_no_rows_leaves_the_rows_the_reader_holds_alone() {
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    reduce(&mut s, Msg::SessionLoaded(Ok(page_of("s1", 51, 60, 50))));
    let empty: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "role": "developer", "older_count": 0, "total_messages": 0, "messages": []})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(empty)));
    let c = s.chat("p");
    assert_eq!(c.history.iter().map(|m| m.id).collect::<Vec<_>>(), (51..=60).collect::<Vec<_>>(), "a page with no rows carries nothing to merge: the rows held stay");
    assert_eq!(c.older_count, 50, "and what is older than them is still said");
}

#[test]
fn a_reload_while_a_page_is_on_its_way_asks_for_it_once() {
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    let tail = page_of("s1", 5, 6, 4);
    reduce(&mut s, Msg::SessionLoaded(Ok(tail.clone())));
    assert_eq!(reduce(&mut s, Msg::LoadOlderChat("p".into())), vec![Effect::LoadSessionPage("s1".into(), 5)]);

    reduce(&mut s, Msg::SessionLoaded(Ok(tail)));
    let c = s.chat("p");
    assert!(c.older_loading, "the page is still on its way: a reload does not forget it");
    assert_eq!(c.older_line(), Some(strings::t("chat.older_loading").to_owned()));
    assert!(reduce(&mut s, Msg::LoadOlderChat("p".into())).is_empty(), "no second request for the page already on its way");

    let page = page_of("s1", 3, 4, 2);
    let before = s.chat("p").items.clone();
    reduce(&mut s, Msg::SessionPageLoaded("s1".into(), Ok(page.clone())));
    reduce(&mut s, Msg::SessionPageLoaded("s1".into(), Ok(page)));
    let c = s.chat("p");
    assert_eq!(c.history.iter().map(|m| m.id).collect::<Vec<_>>(), vec![3, 4, 5, 6], "one of each row in the transcript");
    assert_eq!(c.items.len(), 4, "and the page is in the pane once");
    assert_eq!(edits_between(&before, &c.items), vec![crate::viewport::RowEdit { at: 0, removed: 0, added: 2 }], "the frame is told about one insertion above");
}

#[test]
fn a_page_that_ends_above_the_rows_held_is_merged_and_says_what_it_left_out() {
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    reduce(&mut s, Msg::SessionLoaded(Ok(page_of("s1", 101, 102, 100))));
    s.chat_mut("p").older_loading = true;

    reduce(&mut s, Msg::SessionPageLoaded("s1".into(), Ok(page_of("s1", 3, 4, 2))));
    let c = s.chat("p");
    assert!(!c.older_loading, "the response settles the request");
    assert_eq!(c.history.iter().map(|m| m.id).collect::<Vec<_>>(), vec![3, 4, 101, 102], "the page is kept and nothing the reader holds is dropped");
    assert_eq!(c.holes, vec![Hole { at: 2, missing: 96 }], "the rows between them are named as missing");
    assert_eq!(c.older_count, 2, "and what is above them is still said");
    assert_eq!(c.history.len() + missing(&c), 102);
}

#[test]
fn a_page_overlapping_the_rows_held_is_merged_and_not_replaced() {
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    reduce(&mut s, Msg::SessionLoaded(Ok(page_of("s1", 5, 6, 4))));
    s.chat_mut("p").older_loading = true;

    let before = s.chat("p").items.clone();
    reduce(&mut s, Msg::SessionPageLoaded("s1".into(), Ok(page_of("s1", 3, 6, 2))));
    let c = s.chat("p");
    assert_eq!(c.history.iter().map(|m| m.id).collect::<Vec<_>>(), vec![3, 4, 5, 6], "the rows the page repeats are not held twice");
    assert_eq!(c.items.len(), 4);
    assert_eq!(edits_between(&before, &c.items), vec![crate::viewport::RowEdit { at: 0, removed: 0, added: 2 }], "and the frame is told about the two rows that went in above");
    assert_eq!(c.older_count, 2);
    assert!(c.holes.is_empty());
}

#[test]
fn a_page_needing_no_row_leaves_the_older_count_alone() {
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    reduce(&mut s, Msg::SessionLoaded(Ok(page_of("s1", 1, 4, 0))));
    assert_eq!(s.chat("p").older_line(), None);

    reduce(&mut s, Msg::SessionPageLoaded("s1".into(), Ok(page_of("s1", 3, 4, 2))));
    let c = s.chat("p");
    assert_eq!(c.history.len(), 4, "no row twice");
    assert_eq!(c.items.len(), 4);
    assert_eq!(c.older_count, 0, "nothing is missing above the transcript");
    assert_eq!(c.older_line(), None, "so the pane does not offer a page");
}

fn long_page(id: &str, from: i64, to: i64, older_count: usize, chars: usize) -> Session {
    let rows: Vec<Value> = (from..=to).map(|i| json!({"id": i, "at": "t", "role": "user", "text": "x".repeat(chars)})).collect();
    serde_json::from_value(json!({"id": id, "project": "p", "role": "developer", "older_count": older_count,
        "total_messages": older_count + rows.len(), "messages": rows})).unwrap()
}

#[test]
fn a_reader_at_the_bottom_keeps_a_bounded_history_and_is_told_what_was_set_aside() {
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    reduce(&mut s, Msg::SessionLoaded(Ok(page_of("s1", 1, 2, 0))));
    s.chat_mut("p").reader = Some(Reader { top: 0.0, following: true, unseen: false });
    let rows = (HELD_CHARS / 10_000) as i64 + 20;

    reduce(&mut s, Msg::SessionLoaded(Ok(long_page("s1", 3, rows + 2, 2, 10_000))));
    let c = s.chat("p");
    assert!(c.history.len() <= HELD_MESSAGES && c.history.iter().map(message_chars).sum::<usize>() <= HELD_CHARS, "the held history is bounded again");
    assert_eq!(c.history.last().map(|m| m.id), Some(rows + 2), "the newest message is held");
    assert!(c.trimmed > 0, "the oldest rows went");
    assert_eq!(c.older_count, c.trimmed, "the older line counts what was set aside: it can be loaded again");
    assert_eq!(c.older_line(), Some(strings::tf("chat.older", &[("n", &c.trimmed.to_string())])));
    assert_eq!(c.trim_line(), Some(strings::tf("chat.trimmed", &[("n", &c.trimmed.to_string())])), "the trim is announced");
    assert_eq!(c.items.len(), c.history.len(), "the pane draws exactly the rows held");
    let oldest = c.history.first().map(|m| m.id).unwrap();
    let set_aside = c.trimmed;
    s.chat_mut("p").reader = Some(Reader { top: 40.0, following: false, unseen: false });

    assert_eq!(reduce(&mut s, Msg::LoadOlderChat("p".into())), vec![Effect::LoadSessionPage("s1".into(), oldest)], "and the reader can load from the oldest row held");
    assert_eq!(s.chat("p").trim_line(), Some(strings::tf("chat.trimmed", &[("n", &set_aside.to_string())])), "the announcement stays while the page is on its way: the rows it names are still missing");
    reduce(&mut s, Msg::SessionPageLoaded("s1".into(), Err(ApiError::Unreachable("no server".into()))));
    assert_eq!(s.chat("p").trim_line(), Some(strings::tf("chat.trimmed", &[("n", &set_aside.to_string())])), "and it stays when the page fails to load");
    assert_eq!(s.chat("p").older_count, set_aside, "so the older line still names them");
    reduce(&mut s, Msg::SessionPageLoaded("s1".into(), Ok(page_of("s1", oldest - 1, oldest - 1, (oldest - 2) as usize))));
    assert_eq!(s.chat("p").trim_line(), None, "the announcement goes when the page it named has loaded");
    assert_eq!(s.chat("p").older_count, (oldest - 2) as usize, "and the older line counts what is still above");
}

#[test]
fn the_held_budget_counts_characters_as_the_server_counts_a_page() {
    let wide: Message = serde_json::from_value(json!({"id": 1, "at": "t", "role": "user", "text": "é".repeat(1000)})).unwrap();
    assert_eq!(message_chars(&wide), 1000, "the budget counts characters, not bytes, as the server's page does");
    let thought: Message = serde_json::from_value(json!({"id": 2, "at": "t", "role": "assistant", "text": "a", "thinking": "b".repeat(50), "status": "done"})).unwrap();
    assert_eq!(message_chars(&thought), 1, "a stored row carries no thinking: the budget measures what the server's page measures");
}

#[test]
fn a_reader_reading_older_messages_is_never_trimmed_under() {
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    reduce(&mut s, Msg::SessionLoaded(Ok(page_of("s1", 1, 2, 0))));
    s.chat_mut("p").reader = Some(Reader { top: 40.0, following: false, unseen: true });
    let rows = (HELD_CHARS / 10_000) as i64 + 20;

    reduce(&mut s, Msg::SessionLoaded(Ok(long_page("s1", 3, rows + 2, 2, 10_000))));
    let c = s.chat("p");
    assert_eq!(c.history.len(), rows as usize + 2, "the reader who is not at the bottom keeps every row they hold");
    assert_eq!(c.trimmed, 0);
    assert_eq!(c.trim_line(), None);

    s.chat_mut("p").reader = Some(Reader { top: 0.0, following: true, unseen: false });
    reduce(&mut s, Msg::SessionLoaded(Ok(long_page("s1", 3, rows + 2, 2, 10_000))));
    assert!(s.chat("p").trimmed > 0, "back at the bottom, the held history is trimmed");
}

#[test]
fn a_wake_with_no_subscription_of_its_own_is_named_by_what_it_is() {
    let owner = crate::model::WakeSource { kind: "task".into(), subscription: String::new(), condition: "a task of its own waits".into(), coalesced: 2 };
    let sub = crate::model::WakeSource { kind: "time".into(), subscription: "261207-sub1".into(), condition: "interval".into(), coalesced: 1 };
    assert_eq!(super::chat::reminder_subject(&owner), "task · a task of its own waits · 2 fires", "the control plane's own wake has no subscription id to show");
    assert_eq!(super::chat::reminder_subject(&sub), "time subscription 261207-sub1 · interval");
}
