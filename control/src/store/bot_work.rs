use super::*;

#[derive(Debug, Clone, PartialEq)]
pub struct BotWorkTask {
    pub id: String,
    pub title: String,
    pub owner: Option<String>,
    pub close_state: Option<String>,
    pub worktrees: Value,
}

impl Store {
    pub fn bot_work_tasks(&self, project: &str) -> anyhow::Result<Vec<BotWorkTask>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(
            "SELECT id, title, owner, close_state, worktrees FROM task
             WHERE project = ?1 AND ((close_state IS NULL AND owner IS NOT NULL) OR instr(worktrees, '\"bot/') > 0)
             ORDER BY created_at DESC, id DESC",
        )?;
        let rows = st.query_map(params![project], |r| {
            let worktrees: String = r.get(4)?;
            Ok(BotWorkTask {
                id: r.get(0)?,
                title: r.get(1)?,
                owner: r.get(2)?,
                close_state: r.get(3)?,
                worktrees: serde_json::from_str(&worktrees).unwrap_or(Value::Null),
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn bot_red_land_commits(&self, project: &str) -> anyhow::Result<HashMap<String, Vec<(String, String)>>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(
            "SELECT a.task_id, json_extract(a.result, '$.repo'), json_extract(a.result, '$.commit')
             FROM task t CROSS JOIN activity a ON a.task_id = t.id
             WHERE t.project = ?1 AND (t.close_state IS NULL OR instr(t.worktrees, '\"bot/') > 0)
               AND a.kind = 'land' AND a.status = 'red'
             ORDER BY a.task_id, a.id",
        )?;
        let rows = st.query_map(params![project], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?))
        })?;
        let mut out: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for row in rows {
            let (task_id, repo, commit) = row?;
            if let (Some(repo), Some(commit)) = (repo, commit) {
                out.entry(task_id).or_default().push((repo, commit));
            }
        }
        Ok(out)
    }

    pub fn tasks_owned_counts(&self, project: Option<&str>) -> anyhow::Result<HashMap<(String, String), i64>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(
            "SELECT project, owner, COUNT(*) FROM task
             WHERE owner IS NOT NULL AND (?1 IS NULL OR project = ?1)
             GROUP BY project, owner",
        )?;
        let rows = st.query_map(params![project], |r| {
            Ok(((r.get::<_, String>(0)?, r.get::<_, String>(1)?), r.get::<_, i64>(2)?))
        })?;
        let mut out = HashMap::new();
        for row in rows {
            let (key, count) = row?;
            out.insert(key, count);
        }
        Ok(out)
    }
}
