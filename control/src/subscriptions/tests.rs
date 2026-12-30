    use super::*;

    #[cfg(test)]
    mod rows;
    #[cfg(test)]
    mod defaults;
    #[cfg(test)]
    mod ticks;
    #[cfg(test)]
    mod first_look;
    #[cfg(test)]
    mod reopen;

    use chrono::Timelike;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Recorded {
        delivered: Arc<Mutex<Vec<(String, String)>>>,
        sources: Arc<Mutex<Vec<(String, Value)>>>,
        lines: Arc<Mutex<Vec<(String, String)>>>,
        busy: Arc<Mutex<BTreeSet<String>>>,
        refuse: Arc<Mutex<BTreeSet<String>>>,
        handovers: Arc<Mutex<Vec<(String, String)>>>,
        handover_text: Arc<Mutex<BTreeMap<String, String>>>,
        refuse_handover: Arc<Mutex<BTreeSet<String>>>,
        opened: Arc<Mutex<Vec<(String, String)>>>,
    }

    #[async_trait]
    impl RoundSink for Recorded {
        async fn is_busy(&self, session_id: &str) -> bool {
            self.busy.lock().unwrap().contains(session_id)
        }
        async fn deliver(&self, session: &SessionRow, text: String) -> Result<(), String> {
            self.deliver_wake(session, text, Value::Null).await
        }
        async fn deliver_wake(&self, session: &SessionRow, text: String, source: Value) -> Result<(), String> {
            if self.refuse.lock().unwrap().contains(&session.id) {
                return Err("session-busy".into());
            }
            self.delivered.lock().unwrap().push((session.id.clone(), text));
            self.sources.lock().unwrap().push((session.id.clone(), source));
            Ok(())
        }
        async fn write_line(&self, session: &SessionRow, text: String) -> Result<(), String> {
            self.lines.lock().unwrap().push((session.id.clone(), text));
            Ok(())
        }
        async fn hand_over(&self, session: &SessionRow, message: &str) -> Result<String, String> {
            if self.refuse_handover.lock().unwrap().contains(&session.id) {
                return Err("the hand-over turn did not run".into());
            }
            self.handovers.lock().unwrap().push((session.id.clone(), message.to_owned()));
            Ok(self.handover_text.lock().unwrap().get(&session.id).cloned().unwrap_or_default())
        }
        async fn open_with(&self, session: &SessionRow, opening: &str) -> Result<(), String> {
            self.opened.lock().unwrap().push((session.id.clone(), opening.to_owned()));
            Ok(())
        }
    }

    impl Recorded {
        fn rounds(&self) -> Vec<(String, String)> {
            self.delivered.lock().unwrap().clone()
        }
        fn notices(&self) -> Vec<(String, String)> {
            self.lines.lock().unwrap().clone()
        }
        fn sources(&self) -> Vec<(String, Value)> {
            self.sources.lock().unwrap().clone()
        }
        fn handovers(&self) -> Vec<(String, String)> {
            self.handovers.lock().unwrap().clone()
        }
        fn opened(&self) -> Vec<(String, String)> {
            self.opened.lock().unwrap().clone()
        }
        fn writes_hand_over(&self, session: &str, text: &str) {
            self.handover_text.lock().unwrap().insert(session.to_owned(), text.to_owned());
        }
    }

    fn at(s: &str) -> DateTime<Utc> {
        parse_at(s).unwrap()
    }

    const OPENED_BEYOND_EVERY_TEST_CLOCK: &str = "2999-01-01T00:00:00Z";

    fn bot(store: &Store, id: &str, project: &str, name: &str) -> SessionRow {
        let s = SessionRow {
            id: id.into(),
            project: project.into(),
            role: "bot".into(),
            title: name.into(),
            model: "m".into(),
            thinking: "medium".into(),
            permission: "workspace-write".into(),
            history_window: None,
            history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
            created_at: OPENED_BEYOND_EVERY_TEST_CLOCK.to_owned(),
            ended_at: None,
            agent_session: None,
            gateway_token_id: None,
            kind: "bot".into(),
            path: None,
            bot_name: Some(name.into()),
            bot_goal: Some("watch".into()),
            api_token_hash: None,
        };
        store.insert_session(&s).unwrap();
        s
    }

    fn task_with(store: &Store, id: &str, project: &str, owner: Option<&str>, workflow: &str, tags: Value, title: String) {
        let branch = owner.map_or_else(|| "main".to_owned(), crate::types::bot_branch);
        store
            .insert_task(&crate::store::TaskRow {
                id: id.into(),
                project: project.into(),
                created_by: owner.unwrap_or("host").into(),
                owner: owner.map(str::to_owned),
                created_at: fmt_at(at("2026-12-04T00:00:00Z")),
                tags,
                title,
                desc: "d".into(),
                spec_files: json!([]),
                model_overrides: json!({}),
                workflow: workflow.into(),
                workflow_id: None,
                worktrees: json!([{"repo": "app", "branch": branch, "base_commit": "b", "commit": null}]),
                rounds: 0,
                close_state: None,
                modified_at: fmt_at(at("2026-12-04T00:00:00Z")),
                interrupts: 0, bases: serde_json::json!({}),
            })
            .unwrap();
    }

    fn task(store: &Store, id: &str, project: &str, owner: &str) {
        task_with(store, id, project, Some(owner), "quickdev", json!([]), id.into());
    }

    fn person_task(store: &Store, id: &str, project: &str) {
        task_with(store, id, project, None, "quickdev", json!([]), id.into());
    }

    fn merge_ticket(store: &Store, id: &str, project: &str, owner: &str) {
        task_with(store, id, project, Some(owner), "merge", json!(["merge"]), format!("merge {}", crate::types::bot_branch(owner)));
    }

    fn time_sub(store: &Store, session: &SessionRow, cfg: &BotConfig, now: DateTime<Utc>, mode: Value, prompt: &str, once: bool) -> SubscriptionRow {
        create(
            store,
            session,
            cfg,
            now,
            CreateRequest { source: json!({"kind": "time", "name": "fault-suite"}), condition: mode, prompt: prompt.into(), created_by: "host".into(), expires_at: None, once },
        )
        .unwrap()
    }

    fn task_sub(store: &Store, session: &SessionRow, cfg: &BotConfig, now: DateTime<Utc>, event: &str) -> SubscriptionRow {
        create(
            store,
            session,
            cfg,
            now,
            CreateRequest {
                source: json!({"kind": "task"}),
                condition: json!({"event": event, "owned_only": true}),
                prompt: "look and reopen what it broke".into(),
                created_by: "host".into(),
                expires_at: None,
                once: false,
            },
        )
        .unwrap()
    }

    fn add_activity(store: &Store, task: &str, kind: &str, status: Option<&str>) -> i64 {
        let id = store.start_activity(task, kind, Some(1)).unwrap();
        if let Some(s) = status {
            store.finish_activity(id, 0.1, s, None, None).unwrap();
        }
        id
    }

    fn open_activity(store: &Store, task: &str, kind: &str) -> i64 {
        store.start_activity(task, kind, Some(1)).unwrap()
    }

    const ORCA_DAY_TOKENS: u64 = 68_150_187;

    fn spend(store: &Store, session: &str, now: DateTime<Utc>, tokens: u64) {
        store.add_bot_day_tokens(session, &day_of(now), tokens).unwrap();
    }

    fn left_by_the_daily_budget(dir: &Path, store: &Store, session: &str, sub: &SubscriptionRow) {
        let older = rusqlite::Connection::open(dir.join("sandbar.db")).unwrap();
        older.execute_batch("CREATE TABLE IF NOT EXISTS bot_budget (session_id TEXT PRIMARY KEY, tokens INTEGER NOT NULL)").unwrap();
        older.execute("INSERT INTO bot_budget(session_id, tokens) VALUES (?1, 1)", [session]).unwrap();
        drop(older);
        store.set_scheduler_meta(&Engine::hold_key(sub), Some("budget")).unwrap();
    }

    fn person(store: &Store, id: &str, project: &str) -> SessionRow {
        let s = SessionRow {
            id: id.into(),
            project: project.into(),
            role: "assistant".into(),
            title: format!("person {id}"),
            model: "m".into(),
            thinking: "medium".into(),
            permission: "workspace-write".into(),
            history_window: None,
            history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
            created_at: OPENED_BEYOND_EVERY_TEST_CLOCK.to_owned(),
            ended_at: None,
            agent_session: None,
            gateway_token_id: None,
            kind: "chat".into(),
            path: None,
            bot_name: None,
            bot_goal: None,
            api_token_hash: None,
        };
        store.insert_session(&s).unwrap();
        s
    }

    fn round_of(sink: &Recorded, session: &str) -> Option<String> {
        sink.rounds().into_iter().find(|(sid, _)| sid == session).map(|(_, text)| text)
    }
