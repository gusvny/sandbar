use super::*;


#[derive(Default)]
pub(super) struct Projects {
    loaded: std::collections::HashMap<String, Option<LoadedProject>>,
}

impl Projects {
pub(super)     async fn of(&mut self, store: &Store, project: &str) -> Option<&LoadedProject> {
        if !self.loaded.contains_key(project) {
            let name = project.to_owned();
            let loaded = store.blocking().run(move |store| load_project(store, &name)).await.ok().flatten();
            self.loaded.insert(project.to_owned(), loaded);
        }
        self.loaded.get(project).and_then(|l| l.as_ref())
    }
}

pub(super) async fn on_store_fault<T, F>(store: &Store, f: F) -> Result<T, ApiFault>
where
    F: FnOnce(&Store) -> Result<T, ApiFault> + Send + 'static,
    T: Send + 'static,
{
    let out = store.blocking().run(f).await.map_err(|e| ApiFault::new(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()))?;
    out
}

pub(super) async fn on_store_anyhow<T, F>(store: &Store, f: F) -> anyhow::Result<T>
where
    F: FnOnce(&Store) -> anyhow::Result<T> + Send + 'static,
    T: Send + 'static,
{
    store.blocking().run(f).await?
}

pub(super) fn load_project(store: &Store, project: &str) -> Option<LoadedProject> {
    let p = store.project(project).ok().flatten()?;
    project::load_workspace(Path::new(&p.workspace)).ok()
}

pub(crate) fn open_task_or_refusal(store: &Store, id: &str) -> Result<TaskRow, ApiFault> {
    let Some(t) = store.task(id).ok().flatten() else {
        return Err(ApiFault::new(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist")));
    };
    if let Some(c) = &t.close_state {
        return Err(ApiFault::new(StatusCode::CONFLICT, "task-closed", format!("task {id} is already closed ({c})")));
    }
    Ok(t)
}

pub(super) fn ctx_of(s: &Arc<ApiState>) -> crate::activities::Ctx {
    crate::activities::Ctx { store: s.store.clone(), events: s.events.clone(), gateway: s.gateway.clone(), gateway_proxy: s.gateway_proxy.clone(), data_dir: s.data_dir.clone() }
}

pub(super) fn close_input_of(t: &TaskRow, close_state: &str, reason: Option<String>, history: Value, no_checks: bool, actor: Option<String>) -> crate::types::CloseIn {
    crate::types::CloseIn {
        task: t.id.clone(), project: t.project.clone(), workspace: String::new(), title: t.title.clone(), desc: t.desc.clone(),
        spec_files: t.spec_files.as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default(),
        close_state: close_state.into(), reason, landed: Vec::new(), history, token_ids: Vec::new(), rounds: t.rounds, no_checks, actor, review_note: None,
    }
}

pub(super) fn claim(decided: &std::sync::Mutex<BTreeSet<String>>, id: &str, who: &str) -> Result<(), String> {
    let mut set = decided.lock().unwrap();
    if set.contains(id) {
        return Err(format!("an approve, reject or cancel for task {id} is already under way; wait for it to end"));
    }
    let _ = who;
    set.insert(id.to_owned());
    Ok(())
}

pub(super) fn release(decided: &std::sync::Mutex<BTreeSet<String>>, id: &str) {
    decided.lock().unwrap().remove(id);
}
