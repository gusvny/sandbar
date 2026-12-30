use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontMove {
    pub activity: i64,
    pub priority: i64,
    pub place: i64,
    pub passed: Vec<String>,
}

const IN_QUEUE: &str = "a.kind = 'slot' AND a.status IS NULL AND t.project = ?1 AND t.owner = ?2 AND t.close_state IS NULL";

impl Store {
    pub fn move_to_front(&self, task: &str, actor: &str, max: i64) -> anyhow::Result<Option<FrontMove>> {
        let c = self.write_conn();
        let tx = c.unchecked_transaction()?;
        let (project, owner): (String, String) = tx
            .query_row("SELECT project, COALESCE(owner, '') FROM task WHERE id = ?1", [task], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .with_context(|| format!("task {task} not found"))?;
        let existing: Option<(i64, i64, Option<String>)> = tx
            .query_row(
                "SELECT id, COALESCE(priority, 0), result FROM activity WHERE task_id = ?1 AND kind = 'slot' AND status IS NULL ORDER BY id DESC LIMIT 1",
                [task],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((id, was, result)) = existing else { return Ok(None) };
        let running = running_tasks_at(&tx, &project, &owner, "")?;
        let top: i64 = tx.query_row(&format!("SELECT COALESCE(MAX(a.priority), 0) FROM activity a JOIN task t ON t.id = a.task_id WHERE {IN_QUEUE}"), params![project, owner], |r| r.get(0))?;
        let priority = top.max(was) + 1;
        let passed: Vec<String> = {
            let mut st = tx.prepare(&format!(
                "SELECT a.task_id FROM activity a JOIN task t ON t.id = a.task_id WHERE {IN_QUEUE} AND a.task_id <> ?3 AND (a.priority > ?4 OR (a.priority = ?4 AND a.id < ?5)) ORDER BY a.priority DESC, a.id"
            ))?;
            let rows = st.query_map(params![project, owner, task, was, id], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let mut v = result.as_deref().map(str::to_owned).map(pj).filter(Value::is_object).unwrap_or_else(|| serde_json::json!({}));
        let mut moves = front_of(result.as_deref()).unwrap_or_else(|| Value::Array(Vec::new()));
        if let Some(list) = moves.as_array_mut() {
            list.push(serde_json::json!({"by": actor, "at": now(), "from": passed.len() as i64 + 1}));
        }
        v["front"] = moves;
        tx.execute("UPDATE activity SET priority = ?2, result = ?3 WHERE id = ?1", params![id, priority, j(v)])?;
        refresh_queue(&tx, &project, &owner, running, max)?;
        tx.commit()?;
        Ok(Some(FrontMove { activity: id, priority, place: 1, passed }))
    }
}

fn refresh_queue(c: &Connection, project: &str, owner: &str, running: i64, max: i64) -> anyhow::Result<()> {
    let rows: Vec<(i64, i64, String, Option<String>)> = {
        let mut st = c.prepare(&format!("SELECT a.id, COALESCE(a.round, 0), a.started_at, a.result FROM activity a JOIN task t ON t.id = a.task_id WHERE {IN_QUEUE} ORDER BY a.priority DESC, a.id"))?;
        let rows = st.query_map(params![project, owner], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for (i, (id, round, since, result)) in rows.into_iter().enumerate() {
        let place = i as i64 + 1;
        c.execute(
            "UPDATE activity SET reason = ?2, result = ?3 WHERE id = ?1",
            params![id, queue_reason(place, running, max, &since), queue_result(round, running, max, place, &since, front_of(result.as_deref()))],
        )?;
    }
    Ok(())
}
