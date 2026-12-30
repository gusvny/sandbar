use super::*;

pub struct Blocking {
    store: Store,
}

impl Store {
    pub fn blocking(&self) -> Blocking {
        Blocking { store: self.clone() }
    }
}

async fn on_blocking<T, F>(f: F) -> anyhow::Result<T>
where
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
    T: Send + 'static,
{
    if store_thread::marked() || tokio::runtime::Handle::try_current().is_err() {
        let _marked = store_thread::Marked::enter(store_thread::may_wait());
        return f();
    }
    match tokio::task::spawn_blocking(move || {
        let _marked = store_thread::Marked::enter(true);
        f()
    })
    .await
    {
        Ok(r) => r,
        Err(e) => Err(anyhow::anyhow!("a store call did not finish: {e}")),
    }
}

impl Blocking {
    pub async fn run<T, F>(&self, f: F) -> anyhow::Result<T>
    where
        F: FnOnce(&Store) -> T + Send + 'static,
        T: Send + 'static,
    {
        let store = self.store.clone();
        on_blocking(move || Ok(f(&store))).await
    }

    pub fn run_sync<T, F>(&self, f: F) -> T
    where
        F: FnOnce(&Store) -> T + Send + 'static,
        T: Send + 'static,
    {
        let store = self.store.clone();
        if store_thread::marked() || tokio::runtime::Handle::try_current().is_err() {
            let _marked = store_thread::Marked::enter(store_thread::may_wait());
            return f(&store);
        }
        match futures::executor::block_on(tokio::task::spawn_blocking(move || {
            let _marked = store_thread::Marked::enter(false);
            f(&store)
        })) {
            Ok(v) => v,
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        }
    }

    pub async fn projects(&self) -> anyhow::Result<Vec<ProjectRow>> {
        let store = self.store.clone();
        on_blocking(move || store.projects()).await
    }

    pub async fn project(&self, id: &str) -> anyhow::Result<Option<ProjectRow>> {
        let (store, id) = (self.store.clone(), id.to_owned());
        on_blocking(move || store.project(&id)).await
    }


    pub async fn upsert_project(&self, id: &str, workspace: &str) -> anyhow::Result<ProjectRow> {
        let (store, id, workspace) = (self.store.clone(), id.to_owned(), workspace.to_owned());
        on_blocking(move || store.upsert_project(&id, &workspace)).await
    }

    pub async fn delete_project(&self, id: &str) -> anyhow::Result<bool> {
        let (store, id) = (self.store.clone(), id.to_owned());
        on_blocking(move || store.delete_project(&id)).await
    }

    pub async fn task(&self, id: &str) -> anyhow::Result<Option<TaskRow>> {
        let (store, id) = (self.store.clone(), id.to_owned());
        on_blocking(move || store.task(&id)).await
    }

    pub async fn tasks(&self, project: Option<&str>, tags: Option<&[String]>, limit: usize) -> anyhow::Result<Vec<TaskRow>> {
        let (store, project, tags) = (self.store.clone(), project.map(str::to_owned), tags.map(<[_]>::to_vec));
        on_blocking(move || store.tasks(project.as_deref(), tags.as_deref(), limit)).await
    }

    pub async fn open_tasks_of(&self, project: &str, limit: usize) -> anyhow::Result<Vec<TaskRow>> {
        let (store, project) = (self.store.clone(), project.to_owned());
        on_blocking(move || store.open_tasks_of(&project, limit)).await
    }

    pub async fn insert_task(&self, t: &TaskRow) -> anyhow::Result<()> {
        let (store, t) = (self.store.clone(), t.clone());
        on_blocking(move || store.insert_task(&t)).await
    }

    pub async fn set_workflow_id(&self, id: &str, workflow_id: &str) -> anyhow::Result<()> {
        let (store, id, workflow_id) = (self.store.clone(), id.to_owned(), workflow_id.to_owned());
        on_blocking(move || store.set_workflow_id(&id, &workflow_id)).await
    }

    pub async fn assign_owner(&self, id: &str, owner: Option<&str>, record: &Value) -> anyhow::Result<i64> {
        let (store, id, owner, record) = (self.store.clone(), id.to_owned(), owner.map(str::to_owned), record.clone());
        on_blocking(move || store.assign_owner(&id, owner.as_deref(), &record)).await
    }

    pub async fn close_task(&self, id: &str, close_state: &str, rounds: i64) -> anyhow::Result<bool> {
        let (store, id, close_state) = (self.store.clone(), id.to_owned(), close_state.to_owned());
        on_blocking(move || store.close_task(&id, &close_state, rounds)).await
    }

    pub async fn notes_of(&self, task_id: &str) -> anyhow::Result<Vec<TaskNoteRow>> {
        let (store, task_id) = (self.store.clone(), task_id.to_owned());
        on_blocking(move || store.notes_of(&task_id)).await
    }

    pub async fn append_note(&self, task_id: &str, actor: &str, text: &str) -> anyhow::Result<TaskNoteRow> {
        let (store, task_id, actor, text) = (self.store.clone(), task_id.to_owned(), actor.to_owned(), text.to_owned());
        on_blocking(move || store.append_note(&task_id, &actor, &text)).await
    }

    pub async fn activities_of(&self, task_id: &str) -> anyhow::Result<Vec<ActivityRow>> {
        let (store, task_id) = (self.store.clone(), task_id.to_owned());
        on_blocking(move || store.activities_of(&task_id)).await
    }

    pub async fn activities_of_tasks(&self, task_ids: &[String]) -> anyhow::Result<HashMap<String, Vec<ActivityRow>>> {
        let (store, task_ids) = (self.store.clone(), task_ids.to_vec());
        on_blocking(move || store.activities_of_tasks(&task_ids)).await
    }

    pub async fn activities_of_tasks_with(&self, task_ids: &[String], kind: &str, status: &str) -> anyhow::Result<HashMap<String, Vec<ActivityRow>>> {
        let (store, task_ids, kind, status) = (self.store.clone(), task_ids.to_vec(), kind.to_owned(), status.to_owned());
        on_blocking(move || store.activities_of_tasks_with(&task_ids, &kind, &status)).await
    }

    pub async fn last_activity_of_kind(&self, task_id: &str, kind: &str) -> anyhow::Result<Option<ActivityRow>> {
        let (store, task_id, kind) = (self.store.clone(), task_id.to_owned(), kind.to_owned());
        on_blocking(move || store.last_activity_of_kind(&task_id, &kind)).await
    }

    pub async fn activity_count_of_kind(&self, task_id: &str, kind: &str) -> anyhow::Result<i64> {
        let (store, task_id, kind) = (self.store.clone(), task_id.to_owned(), kind.to_owned());
        on_blocking(move || store.activity_count_of_kind(&task_id, &kind)).await
    }

    pub async fn open_rounds_before(&self, before: &str) -> anyhow::Result<Vec<ActivityRow>> {
        let (store, before) = (self.store.clone(), before.to_owned());
        on_blocking(move || store.open_rounds_before(&before)).await
    }

    pub async fn start_activity(&self, task_id: &str, kind: &str, round: Option<i64>) -> anyhow::Result<i64> {
        let (store, task_id, kind) = (self.store.clone(), task_id.to_owned(), kind.to_owned());
        on_blocking(move || store.start_activity(&task_id, &kind, round)).await
    }

    pub async fn record_decided_approval(&self, task_id: &str, round: Option<i64>, status: &str, record: &Value) -> anyhow::Result<i64> {
        let (store, task_id, status, record) = (self.store.clone(), task_id.to_owned(), status.to_owned(), record.clone());
        on_blocking(move || store.record_decided_approval(&task_id, round, &status, &record)).await
    }

    pub async fn start_land_activity(&self, task_id: &str, round: Option<i64>) -> anyhow::Result<(i64, i64)> {
        let (store, task_id) = (self.store.clone(), task_id.to_owned());
        on_blocking(move || store.start_land_activity(&task_id, round)).await
    }

    pub async fn finish_land_activity(&self, id: i64, elapsed_s: f64, status: &str, reason: Option<&str>) -> anyhow::Result<()> {
        let (store, status, reason) = (self.store.clone(), status.to_owned(), reason.map(str::to_owned));
        on_blocking(move || store.finish_land_activity(id, elapsed_s, &status, reason.as_deref())).await
    }

    pub async fn set_activity_reason(&self, id: i64, reason: Option<&str>) -> anyhow::Result<()> {
        let (store, reason) = (self.store.clone(), reason.map(str::to_owned));
        on_blocking(move || store.set_activity_reason(id, reason.as_deref())).await
    }

    pub async fn finish_activity(&self, id: i64, elapsed_s: f64, status: &str, tokens: Option<&Value>, turns: Option<i64>) -> anyhow::Result<()> {
        let (store, status, tokens) = (self.store.clone(), status.to_owned(), tokens.cloned());
        on_blocking(move || store.finish_activity(id, elapsed_s, &status, tokens.as_ref(), turns)).await
    }

    pub async fn set_activity_tokens(&self, id: i64, tokens: &Value, turns: Option<i64>) -> anyhow::Result<()> {
        let (store, tokens) = (self.store.clone(), tokens.clone());
        on_blocking(move || store.set_activity_tokens(id, &tokens, turns)).await
    }

    pub async fn set_activity_result(&self, id: i64, result: &Value) -> anyhow::Result<()> {
        let (store, result) = (self.store.clone(), result.clone());
        on_blocking(move || store.set_activity_result(id, &result)).await
    }

    pub async fn set_activity_status(&self, id: i64, status: &str) -> anyhow::Result<()> {
        let (store, status) = (self.store.clone(), status.to_owned());
        on_blocking(move || store.set_activity_status(id, &status)).await
    }

    pub async fn mark_round_interrupted(&self, task: &str, kind: &str, round: i64, reason: &str, cause: &str, limit: i64, count_it: bool, by: &str) -> anyhow::Result<(i64, bool)> {
        let (store, task, kind, reason, cause, by) = (self.store.clone(), task.to_owned(), kind.to_owned(), reason.to_owned(), cause.to_owned(), by.to_owned());
        on_blocking(move || store.mark_round_interrupted(&task, &kind, round, &reason, &cause, limit, count_it, &by)).await
    }

    pub async fn session(&self, id: &str) -> anyhow::Result<Option<SessionRow>> {
        let (store, id) = (self.store.clone(), id.to_owned());
        on_blocking(move || store.session(&id)).await
    }

    pub async fn sessions(&self, project: Option<&str>, limit: usize) -> anyhow::Result<Vec<SessionRow>> {
        let (store, project) = (self.store.clone(), project.map(str::to_owned));
        on_blocking(move || store.sessions(project.as_deref(), limit)).await
    }

    pub async fn sessions_of_kinds(&self, project: Option<&str>, kinds: &[&str], limit: usize) -> anyhow::Result<Vec<SessionRow>> {
        let (store, project, kinds) = (self.store.clone(), project.map(str::to_owned), kinds.iter().map(|k| (*k).to_owned()).collect::<Vec<_>>());
        on_blocking(move || {
            let kinds: Vec<&str> = kinds.iter().map(String::as_str).collect();
            store.sessions_of_kinds(project.as_deref(), &kinds, limit)
        })
        .await
    }

    pub async fn insert_session(&self, s: &SessionRow) -> anyhow::Result<()> {
        let (store, s) = (self.store.clone(), s.clone());
        on_blocking(move || store.insert_session(&s)).await
    }

    pub async fn end_session(&self, id: &str) -> anyhow::Result<bool> {
        let (store, id) = (self.store.clone(), id.to_owned());
        on_blocking(move || store.end_session(&id)).await
    }

    pub async fn set_session_agent_session(&self, id: &str, agent_session: &str) -> anyhow::Result<()> {
        let (store, id, agent_session) = (self.store.clone(), id.to_owned(), agent_session.to_owned());
        on_blocking(move || store.set_session_agent_session(&id, &agent_session)).await
    }

    pub async fn set_session_path(&self, id: &str, path: &str) -> anyhow::Result<()> {
        let (store, id, path) = (self.store.clone(), id.to_owned(), path.to_owned());
        on_blocking(move || store.set_session_path(&id, &path)).await
    }

    pub async fn set_session_model(&self, id: &str, model: &str) -> anyhow::Result<()> {
        let (store, id, model) = (self.store.clone(), id.to_owned(), model.to_owned());
        on_blocking(move || store.set_session_model(&id, &model)).await
    }

    pub async fn set_session_thinking(&self, id: &str, thinking: &str) -> anyhow::Result<()> {
        let (store, id, thinking) = (self.store.clone(), id.to_owned(), thinking.to_owned());
        on_blocking(move || store.set_session_thinking(&id, &thinking)).await
    }

    pub async fn set_session_permission(&self, id: &str, permission: &str) -> anyhow::Result<()> {
        let (store, id, permission) = (self.store.clone(), id.to_owned(), permission.to_owned());
        on_blocking(move || store.set_session_permission(&id, &permission)).await
    }

    pub async fn set_session_title(&self, id: &str, title: &str) -> anyhow::Result<()> {
        let (store, id, title) = (self.store.clone(), id.to_owned(), title.to_owned());
        on_blocking(move || store.set_session_title(&id, &title)).await
    }

    pub async fn open_session_titles(&self, except: Option<&str>) -> anyhow::Result<BTreeSet<String>> {
        let (store, except) = (self.store.clone(), except.map(str::to_owned));
        on_blocking(move || store.open_session_titles(except.as_deref())).await
    }

    pub async fn set_session_token(&self, id: &str, token_id: &str) -> anyhow::Result<()> {
        let (store, id, token_id) = (self.store.clone(), id.to_owned(), token_id.to_owned());
        on_blocking(move || store.set_session_token(&id, &token_id)).await
    }

    pub async fn set_session_api_token_hash(&self, id: &str, hash: &str) -> anyhow::Result<()> {
        let (store, id, hash) = (self.store.clone(), id.to_owned(), hash.to_owned());
        on_blocking(move || store.set_session_api_token_hash(&id, &hash)).await
    }

    pub async fn session_by_api_token_hash(&self, hash: &str) -> anyhow::Result<Option<SessionRow>> {
        let (store, hash) = (self.store.clone(), hash.to_owned());
        on_blocking(move || store.session_by_api_token_hash(&hash)).await
    }

    pub async fn session_task_ids(&self, session_id: &str) -> anyhow::Result<Vec<String>> {
        let (store, session_id) = (self.store.clone(), session_id.to_owned());
        on_blocking(move || store.session_task_ids(&session_id)).await
    }

    pub async fn bot_by_name(&self, project: &str, name: &str) -> anyhow::Result<Option<SessionRow>> {
        let (store, project, name) = (self.store.clone(), project.to_owned(), name.to_owned());
        on_blocking(move || store.bot_by_name(&project, &name)).await
    }

    pub async fn bots(&self, project: Option<&str>) -> anyhow::Result<Vec<SessionRow>> {
        let (store, project) = (self.store.clone(), project.map(str::to_owned));
        on_blocking(move || store.bots(project.as_deref())).await
    }

    pub async fn tasks_owned_by(&self, project: &str, name: &str) -> anyhow::Result<i64> {
        let (store, project, name) = (self.store.clone(), project.to_owned(), name.to_owned());
        on_blocking(move || store.tasks_owned_by(&project, &name)).await
    }

    pub async fn session_messages(&self, session_id: &str) -> anyhow::Result<Vec<SessionMessageRow>> {
        let (store, session_id) = (self.store.clone(), session_id.to_owned());
        on_blocking(move || store.session_messages(&session_id)).await
    }

    pub async fn session_attachment(&self, session_id: &str, id: &str) -> anyhow::Result<Option<AttachmentRow>> {
        let (store, session_id, id) = (self.store.clone(), session_id.to_owned(), id.to_owned());
        on_blocking(move || store.session_attachment(&session_id, &id)).await
    }

    pub async fn session_attachments(&self, session_id: &str) -> anyhow::Result<Vec<AttachmentRow>> {
        let (store, session_id) = (self.store.clone(), session_id.to_owned());
        on_blocking(move || store.session_attachments(&session_id)).await
    }

    pub async fn insert_session_attachment(&self, a: &AttachmentRow) -> anyhow::Result<()> {
        let (store, a) = (self.store.clone(), a.clone());
        on_blocking(move || store.insert_session_attachment(&a)).await
    }

    pub async fn delete_session_attachment(&self, session_id: &str, id: &str) -> anyhow::Result<bool> {
        let (store, session_id, id) = (self.store.clone(), session_id.to_owned(), id.to_owned());
        on_blocking(move || store.delete_session_attachment(&session_id, &id)).await
    }

    pub async fn delete_session_attachments(&self, session_id: &str) -> anyhow::Result<usize> {
        let (store, session_id) = (self.store.clone(), session_id.to_owned());
        on_blocking(move || store.delete_session_attachments(&session_id)).await
    }

    pub async fn delete_session(&self, id: &str) -> anyhow::Result<bool> {
        let (store, id) = (self.store.clone(), id.to_owned());
        on_blocking(move || store.delete_session(&id)).await
    }

    pub async fn upsert_task_transcript(&self, task: &str, project: &str, role: &str, model: &str, path: &str, agent_session: &str) -> anyhow::Result<()> {
        let (store, task, project, role, model, path, agent_session) = (self.store.clone(), task.to_owned(), project.to_owned(), role.to_owned(), model.to_owned(), path.to_owned(), agent_session.to_owned());
        on_blocking(move || store.upsert_task_transcript(&task, &project, &role, &model, &path, &agent_session)).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_task_round_transcript(&self, id: &str, task: &str, project: &str, role: &str, model: &str, kind: &str, path: &str, agent_session: &str) -> anyhow::Result<()> {
        let (store, id, task, project, role, model, kind, path, agent_session) = (self.store.clone(), id.to_owned(), task.to_owned(), project.to_owned(), role.to_owned(), model.to_owned(), kind.to_owned(), path.to_owned(), agent_session.to_owned());
        on_blocking(move || store.upsert_task_round_transcript(&id, &task, &project, &role, &model, &kind, &path, &agent_session)).await
    }

    pub async fn insert_session_message(&self, m: &SessionMessageRow) -> anyhow::Result<i64> {
        let (store, m) = (self.store.clone(), m.clone());
        on_blocking(move || store.insert_session_message(&m)).await
    }

    pub async fn update_session_message(&self, id: i64, status: &str, usage: Option<&Value>, turns: Option<i64>) -> anyhow::Result<()> {
        let (store, status, usage) = (self.store.clone(), status.to_owned(), usage.cloned());
        on_blocking(move || store.update_session_message(id, &status, usage.as_ref(), turns)).await
    }

    pub async fn subscription(&self, id: &str) -> anyhow::Result<Option<SubscriptionRow>> {
        let (store, id) = (self.store.clone(), id.to_owned());
        on_blocking(move || store.subscription(&id)).await
    }

    pub async fn subscriptions_of(&self, session_id: &str) -> anyhow::Result<Vec<SubscriptionRow>> {
        let (store, session_id) = (self.store.clone(), session_id.to_owned());
        on_blocking(move || store.subscriptions_of(&session_id)).await
    }

    pub async fn active_subscriptions(&self) -> anyhow::Result<Vec<SubscriptionRow>> {
        let store = self.store.clone();
        on_blocking(move || store.active_subscriptions()).await
    }

    pub async fn insert_subscription(&self, s: &SubscriptionRow) -> anyhow::Result<()> {
        let (store, s) = (self.store.clone(), s.clone());
        on_blocking(move || store.insert_subscription(&s)).await
    }

    pub async fn update_subscription(&self, s: &SubscriptionRow) -> anyhow::Result<()> {
        let (store, s) = (self.store.clone(), s.clone());
        on_blocking(move || store.update_subscription(&s)).await
    }

    pub async fn delete_subscription(&self, id: &str) -> anyhow::Result<bool> {
        let (store, id) = (self.store.clone(), id.to_owned());
        on_blocking(move || store.delete_subscription(&id)).await
    }

    pub async fn insert_subscription_log(&self, l: &SubscriptionLogRow) -> anyhow::Result<i64> {
        let (store, l) = (self.store.clone(), l.clone());
        on_blocking(move || store.insert_subscription_log(&l)).await
    }

    pub async fn subscriptions_of_session(&self, session_id: &str) -> anyhow::Result<Vec<SubscriptionRow>> {
        let (store, session_id) = (self.store.clone(), session_id.to_owned());
        on_blocking(move || store.subscriptions_of(&session_id)).await
    }

    pub async fn max_activity_id(&self) -> anyhow::Result<i64> {
        let store = self.store.clone();
        on_blocking(move || store.max_activity_id()).await
    }

    pub async fn task_events_after(&self, project: &str, since: i64, owned_by: Option<&str>) -> anyhow::Result<Vec<TaskEventRow>> {
        let (store, project, owned_by) = (self.store.clone(), project.to_owned(), owned_by.map(str::to_owned));
        on_blocking(move || store.task_events_after(&project, since, owned_by.as_deref())).await
    }

    pub async fn task_events_by_ids(&self, ids: &[i64], project: &str, owned_by: Option<&str>) -> anyhow::Result<Vec<TaskEventRow>> {
        let (store, ids, project, owned_by) = (self.store.clone(), ids.to_vec(), project.to_owned(), owned_by.map(str::to_owned));
        on_blocking(move || store.task_events_by_ids(&ids, &project, owned_by.as_deref())).await
    }

    pub async fn open_waits_of(&self, project: &str, bot: &str) -> anyhow::Result<Vec<TaskEventRow>> {
        let (store, project, bot) = (self.store.clone(), project.to_owned(), bot.to_owned());
        on_blocking(move || store.open_waits_of(&project, &bot)).await
    }

    pub async fn owner_waits(&self) -> anyhow::Result<Vec<OwnedWaitRow>> {
        let store = self.store.clone();
        on_blocking(move || store.owner_waits()).await
    }

    pub async fn activity_id_range(&self) -> anyhow::Result<(i64, i64)> {
        let store = self.store.clone();
        on_blocking(move || store.activity_id_range()).await
    }

    pub async fn bot_day_tokens(&self, session_id: &str, day: &str) -> anyhow::Result<u64> {
        let (store, session_id, day) = (self.store.clone(), session_id.to_owned(), day.to_owned());
        on_blocking(move || store.bot_day_tokens(&session_id, &day)).await
    }

    pub async fn add_bot_day_tokens(&self, session_id: &str, day: &str, tokens: u64) -> anyhow::Result<()> {
        let (store, session_id, day) = (self.store.clone(), session_id.to_owned(), day.to_owned());
        on_blocking(move || store.add_bot_day_tokens(&session_id, &day, tokens)).await
    }

    pub async fn set_bot_goal(&self, session_id: &str, goal: Option<&str>) -> anyhow::Result<()> {
        let (store, session_id, goal) = (self.store.clone(), session_id.to_owned(), goal.map(str::to_owned));
        on_blocking(move || store.set_bot_goal(&session_id, goal.as_deref())).await
    }

    pub async fn scheduler_meta(&self, key: &str) -> anyhow::Result<Option<String>> {
        let (store, key) = (self.store.clone(), key.to_owned());
        on_blocking(move || store.scheduler_meta(&key)).await
    }

    pub async fn set_scheduler_meta(&self, key: &str, value: Option<&str>) -> anyhow::Result<()> {
        let (store, key, value) = (self.store.clone(), key.to_owned(), value.map(str::to_owned));
        on_blocking(move || store.set_scheduler_meta(&key, value.as_deref())).await
    }

    pub async fn scheduler_meta_from(&self, prefix: &str) -> anyhow::Result<Vec<(String, String)>> {
        let (store, prefix) = (self.store.clone(), prefix.to_owned());
        on_blocking(move || store.scheduler_meta_from(&prefix)).await
    }

    pub async fn setting(&self, key: &str) -> anyhow::Result<Option<String>> {
        let (store, key) = (self.store.clone(), key.to_owned());
        on_blocking(move || store.setting(&key)).await
    }

    pub async fn set_setting(&self, key: &str, value: &str) -> anyhow::Result<()> {
        let (store, key, value) = (self.store.clone(), key.to_owned(), value.to_owned());
        on_blocking(move || store.set_setting(&key, &value)).await
    }

    pub async fn running_tasks_of(&self, project: &str, bot: &str) -> anyhow::Result<i64> {
        let (store, project, bot) = (self.store.clone(), project.to_owned(), bot.to_owned());
        on_blocking(move || store.running_tasks_of(&project, &bot)).await
    }

    pub async fn round_slot(&self, task: &str, project: &str, owner: &str, max: i64, round: i64) -> anyhow::Result<crate::types::RoundSlotOut> {
        let (store, task, project, owner) = (self.store.clone(), task.to_owned(), project.to_owned(), owner.to_owned());
        on_blocking(move || store.round_slot(&task, &project, &owner, max, round)).await
    }

    pub async fn hand_over_round_slot(&self, task: &str, project: &str, owner: &str, max: i64) -> anyhow::Result<Option<crate::types::RoundSlotOut>> {
        let (store, task, project, owner) = (self.store.clone(), task.to_owned(), project.to_owned(), owner.to_owned());
        on_blocking(move || store.hand_over_round_slot(&task, &project, &owner, max)).await
    }

    pub async fn start_round_slot(&self, task: &str, round: i64) -> anyhow::Result<crate::types::RoundSlotOut> {
        let (store, task) = (self.store.clone(), task.to_owned());
        on_blocking(move || store.start_round_slot(&task, round)).await
    }

    pub async fn move_to_front(&self, task: &str, actor: &str, max: i64) -> anyhow::Result<Option<crate::store::FrontMove>> {
        let (store, task, actor) = (self.store.clone(), task.to_owned(), actor.to_owned());
        on_blocking(move || store.move_to_front(&task, &actor, max)).await
    }

    pub async fn open_slot_reason(&self, task: &str) -> anyhow::Result<Option<String>> {
        let (store, task) = (self.store.clone(), task.to_owned());
        on_blocking(move || store.open_slot_reason(&task)).await
    }

    pub async fn close_round_slots(&self, task: &str, status: &str) -> anyhow::Result<()> {
        let (store, task, status) = (self.store.clone(), task.to_owned(), status.to_owned());
        on_blocking(move || store.close_round_slots(&task, &status)).await
    }

    pub async fn open_tasks(&self) -> anyhow::Result<Vec<TaskRow>> {
        let store = self.store.clone();
        on_blocking(move || store.open_tasks()).await
    }

    pub async fn recorded_gateway_token_ids(&self) -> anyhow::Result<Vec<String>> {
        let store = self.store.clone();
        on_blocking(move || store.recorded_gateway_token_ids()).await
    }

    pub async fn set_worktree_commit(&self, id: &str, repo: &str, commit: &str) -> anyhow::Result<()> {
        let (store, id, repo, commit) = (self.store.clone(), id.to_owned(), repo.to_owned(), commit.to_owned());
        on_blocking(move || store.set_worktree_commit(&id, &repo, &commit)).await
    }

    pub async fn set_worktree_base(&self, id: &str, repo: &str, base: &str) -> anyhow::Result<()> {
        let (store, id, repo, base) = (self.store.clone(), id.to_owned(), repo.to_owned(), base.to_owned());
        on_blocking(move || store.set_worktree_base(&id, &repo, &base)).await
    }

    pub async fn set_worktrees(&self, id: &str, worktrees: &[Value]) -> anyhow::Result<()> {
        let (store, id, worktrees) = (self.store.clone(), id.to_owned(), worktrees.to_vec());
        on_blocking(move || store.set_worktrees(&id, &worktrees)).await
    }

    pub async fn green_verifications(&self, task_id: &str, tree: &str, run_id: &str) -> anyhow::Result<Vec<ActivityRow>> {
        let (store, task_id, tree, run_id) = (self.store.clone(), task_id.to_owned(), tree.to_owned(), run_id.to_owned());
        on_blocking(move || store.green_verifications(&task_id, &tree, &run_id)).await
    }

    pub async fn not_run_verifications(&self, task_id: &str, tree: &str, run_id: &str) -> anyhow::Result<Vec<ActivityRow>> {
        let (store, task_id, tree, run_id) = (self.store.clone(), task_id.to_owned(), tree.to_owned(), run_id.to_owned());
        on_blocking(move || store.not_run_verifications(&task_id, &tree, &run_id)).await
    }

    pub async fn verification_rows(&self, task_id: &str, tree: &str, run_id: &str) -> anyhow::Result<Vec<ActivityRow>> {
        let (store, task_id, tree, run_id) = (self.store.clone(), task_id.to_owned(), tree.to_owned(), run_id.to_owned());
        on_blocking(move || store.verification_rows(&task_id, &tree, &run_id)).await
    }

    pub async fn green_verifications_on_tree(&self, item: &str, repo: &str, tree: &str) -> anyhow::Result<Vec<ActivityRow>> {
        let (store, item, repo, tree) = (self.store.clone(), item.to_owned(), repo.to_owned(), tree.to_owned());
        on_blocking(move || store.green_verifications_on_tree(&item, &repo, &tree)).await
    }

    pub async fn activity(&self, id: i64) -> anyhow::Result<Option<ActivityRow>> {
        let store = self.store.clone();
        on_blocking(move || store.activity(id)).await
    }

    pub async fn activity_with_status_exists(&self, task_id: &str, kind: &str, status: &str) -> anyhow::Result<bool> {
        let (store, task_id, kind, status) = (self.store.clone(), task_id.to_owned(), kind.to_owned(), status.to_owned());
        on_blocking(move || store.activity_with_status_exists(&task_id, &kind, &status)).await
    }

    pub async fn last_activity_of_round(&self, task_id: &str, kind: &str, round: i64) -> anyhow::Result<Option<ActivityRow>> {
        let (store, task_id, kind) = (self.store.clone(), task_id.to_owned(), kind.to_owned());
        on_blocking(move || store.last_activity_of_round(&task_id, &kind, round)).await
    }

    pub async fn sessions_without_path(&self, kind: &str) -> anyhow::Result<Vec<SessionRow>> {
        let (store, kind) = (self.store.clone(), kind.to_owned());
        on_blocking(move || store.sessions_without_path(&kind)).await
    }

    pub async fn last_session_message(&self, session_id: &str) -> anyhow::Result<Option<SessionMessageRow>> {
        let (store, session_id) = (self.store.clone(), session_id.to_owned());
        on_blocking(move || store.last_session_message(&session_id)).await
    }

    pub async fn open_sessions_of(&self, project: &str) -> anyhow::Result<Vec<SessionRow>> {
        let (store, project) = (self.store.clone(), project.to_owned());
        on_blocking(move || store.open_sessions_of(&project)).await
    }

    pub async fn active_subscription_count(&self, session_id: &str) -> anyhow::Result<i64> {
        let (store, session_id) = (self.store.clone(), session_id.to_owned());
        on_blocking(move || store.active_subscription_count(&session_id)).await
    }

    pub async fn subscription_logs_of(&self, session_id: &str) -> anyhow::Result<Vec<SubscriptionLogRow>> {
        let (store, session_id) = (self.store.clone(), session_id.to_owned());
        on_blocking(move || store.subscription_logs_of(&session_id)).await
    }
}
