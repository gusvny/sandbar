use super::*;

fn cap_own_comment_ids(raw: &str) -> String {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(raw) else { return "[]".to_owned() };
    let start = items.len().saturating_sub(500);
    serde_json::Value::Array(items[start..].to_vec()).to_string()
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PrTrackRow {
    pub owner_kind: String,
    pub owner_id: String,
    pub repo: String,
    pub branch: String,
    pub jira: Option<String>,
    pub pr_number: i64,
    pub url: String,
    pub base_branch: String,
    pub last_head_sha: String,
    pub last_state: String,
    pub own_comment_ids: String,
    pub handled_review_ids: String,
    pub auto_rounds: i64,
    pub last_notified_key: String,
    pub updated_at: String,
    pub title: String,
    pub base_body: String,
    pub body_linked: bool,
    pub merge_commit: String,
    pub ci_state: String,
    pub review_state: String,
    pub merge_state: String,
    pub last_event_key: String,
}

const COLS: &str = "owner_kind, owner_id, repo, branch, jira, pr_number, url, base_branch, last_head_sha, last_state, own_comment_ids, handled_review_ids, auto_rounds, last_notified_key, updated_at, title, base_body, body_linked, merge_commit, ci_state, review_state, merge_state, last_event_key";

fn read_pr_track(r: &rusqlite::Row<'_>) -> rusqlite::Result<PrTrackRow> {
    Ok(PrTrackRow {
        owner_kind: r.get(0)?,
        owner_id: r.get(1)?,
        repo: r.get(2)?,
        branch: r.get(3)?,
        jira: r.get(4)?,
        pr_number: r.get(5)?,
        url: r.get(6)?,
        base_branch: r.get(7)?,
        last_head_sha: r.get(8)?,
        last_state: r.get(9)?,
        own_comment_ids: r.get(10)?,
        handled_review_ids: r.get(11)?,
        auto_rounds: r.get(12)?,
        last_notified_key: r.get(13)?,
        updated_at: r.get(14)?,
        title: r.get(15)?,
        base_body: r.get(16)?,
        body_linked: r.get::<_, i64>(17)? != 0,
        merge_commit: r.get(18)?,
        ci_state: r.get(19)?,
        review_state: r.get(20)?,
        merge_state: r.get(21)?,
        last_event_key: r.get(22)?,
    })
}

impl Store {
    pub fn data_dir(&self) -> std::path::PathBuf {
        std::path::Path::new(&self.path).parent().map(std::path::Path::to_path_buf).unwrap_or_else(|| std::path::PathBuf::from("."))
    }

    pub fn delivery_mode_of_session(&self, session_id: &str) -> anyhow::Result<String> {
        let c = self.read_conn()?;
        Ok(c.query_row("SELECT COALESCE(delivery_mode, 'off') FROM session WHERE id = ?1", params![session_id], |r| r.get(0)).optional()?.unwrap_or_else(|| "off".to_owned()))
    }

    pub fn bot_delivery_mode(&self, name: &str) -> anyhow::Result<String> {
        self.bot_delivery_mode_in(None, name)
    }

    pub fn bot_delivery_mode_in(&self, project: Option<&str>, name: &str) -> anyhow::Result<String> {
        let c = self.read_conn()?;
        let sql = match project.filter(|p| !p.trim().is_empty()) {
            Some(_) => "SELECT COALESCE(delivery_mode, 'off') FROM session WHERE kind = 'bot' AND bot_name = ?1 AND project = ?2 AND COALESCE(ended_reason, '') <> 'reopened' ORDER BY ended_at IS NOT NULL, created_at DESC LIMIT 1",
            None => "SELECT COALESCE(delivery_mode, 'off') FROM session WHERE kind = 'bot' AND (bot_name = ?1 OR name = ?1) AND COALESCE(ended_reason, '') <> 'reopened' ORDER BY ended_at IS NOT NULL, created_at DESC LIMIT 1",
        };
        let val = match project.filter(|p| !p.trim().is_empty()) {
            Some(p) => c.query_row(sql, params![name, p], |r| r.get::<_, String>(0)).optional()?,
            None => c.query_row(sql, params![name], |r| r.get::<_, String>(0)).optional()?,
        };
        Ok(val.unwrap_or_else(|| "off".to_owned()))
    }

    pub fn bot_delivery_modes(&self, project: Option<&str>) -> anyhow::Result<HashMap<(String, String), String>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(
            "SELECT project, COALESCE(bot_name, title), COALESCE(delivery_mode, 'off') FROM session
             WHERE kind = 'bot' AND (?1 IS NULL OR project = ?1) AND COALESCE(ended_reason, '') <> 'reopened'
             ORDER BY ended_at IS NOT NULL, created_at ASC",
        )?;
        let rows = st.query_map(params![project], |r| {
            Ok(((r.get::<_, String>(0)?, r.get::<_, String>(1)?), r.get::<_, String>(2)?))
        })?;
        let mut out = HashMap::new();
        for row in rows {
            let (key, mode) = row?;
            out.insert(key, mode);
        }
        Ok(out)
    }

    pub fn set_bot_delivery_mode(&self, bot_name: &str, project: Option<&str>, mode: &str) -> anyhow::Result<u64> {
        if !crate::github::valid_delivery_mode(mode) {
            bail!("invalid delivery_mode {mode:?}: expected one of off, task-pr, merge-pr");
        }
        let c = self.write_conn();
        let n = match project.filter(|p| !p.trim().is_empty()) {
            Some(p) => c.execute("UPDATE session SET delivery_mode = ?2 WHERE kind = 'bot' AND bot_name = ?1 AND project = ?3", params![bot_name, mode, p])?,
            None => c.execute("UPDATE session SET delivery_mode = ?2 WHERE kind = 'bot' AND bot_name = ?1", params![bot_name, mode])?,
        };
        Ok(n as u64)
    }

    pub fn task_jira(&self, task: &str) -> anyhow::Result<Option<String>> {
        let c = self.read_conn()?;
        Ok(c.query_row("SELECT jira FROM task WHERE id = ?1", params![task], |r| r.get::<_, Option<String>>(0)).optional()?.flatten().filter(|s| !s.trim().is_empty()))
    }

    pub fn set_task_delivery_mode(&self, task: &str, mode: &str) -> anyhow::Result<()> {
        self.write_conn().execute("UPDATE task SET delivery_mode = ?2 WHERE id = ?1", params![task, mode])?;
        Ok(())
    }

    pub fn task_delivery_mode(&self, task: &str) -> anyhow::Result<Option<String>> {
        let c = self.read_conn()?;
        Ok(c.query_row("SELECT delivery_mode FROM task WHERE id = ?1", params![task], |r| r.get::<_, Option<String>>(0))?.filter(|v| !v.trim().is_empty()))
    }

    pub fn set_task_jira(&self, task: &str, jira: Option<&str>) -> anyhow::Result<()> {
        let clean = jira.map(str::trim).filter(|s| !s.is_empty());
        let c = self.write_conn();
        c.execute("UPDATE task SET jira = ?2 WHERE id = ?1", params![task, clean])?;
        Ok(())
    }

    pub fn update_task_bases_json(&self, task: &str, bases: &serde_json::Value) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute("UPDATE task SET bases = ?2 WHERE id = ?1", params![task, bases.to_string()])?;
        Ok(())
    }

    pub fn upsert_pr_track(&self, row: &PrTrackRow) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute(
            "INSERT INTO pr_tracks (owner_kind, owner_id, repo, branch, jira, pr_number, url, base_branch, last_head_sha, last_state, own_comment_ids, handled_review_ids, auto_rounds, last_notified_key, updated_at, title, base_body, body_linked, merge_commit, ci_state, review_state, merge_state, last_event_key)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)
             ON CONFLICT(owner_kind, owner_id, repo) DO UPDATE SET
               branch = excluded.branch, jira = excluded.jira, pr_number = excluded.pr_number, url = excluded.url,
               base_branch = excluded.base_branch, last_head_sha = excluded.last_head_sha, last_state = excluded.last_state,
               own_comment_ids = excluded.own_comment_ids, handled_review_ids = excluded.handled_review_ids,
               auto_rounds = excluded.auto_rounds, last_notified_key = excluded.last_notified_key, updated_at = excluded.updated_at,
               title = excluded.title, base_body = excluded.base_body, body_linked = excluded.body_linked,
               merge_commit = excluded.merge_commit, ci_state = excluded.ci_state, review_state = excluded.review_state, merge_state = excluded.merge_state, last_event_key = excluded.last_event_key",
            params![
                row.owner_kind, row.owner_id, row.repo, row.branch, row.jira, row.pr_number, row.url, row.base_branch,
                row.last_head_sha, row.last_state, cap_own_comment_ids(&row.own_comment_ids), row.handled_review_ids, row.auto_rounds,
                row.last_notified_key, row.updated_at, row.title, row.base_body, if row.body_linked { 1 } else { 0 },
                row.merge_commit, row.ci_state, row.review_state, row.merge_state, row.last_event_key,
            ],
        )?;
        Ok(())
    }

    pub fn pr_tracks_for_tasks(&self, task_ids: &[String]) -> anyhow::Result<HashMap<String, Vec<PrTrackRow>>> {
        let mut task_rows: HashMap<String, Vec<PrTrackRow>> = HashMap::new();
        let mut merge_rows: HashMap<String, Vec<PrTrackRow>> = HashMap::new();
        for chunk in task_ids.chunks(1000) {
            if chunk.is_empty() {
                continue;
            }
            self.pr_track_queries.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let marks = std::iter::repeat("?").take(chunk.len()).collect::<Vec<_>>().join(",");
            let sql = format!("SELECT {COLS} FROM pr_tracks WHERE owner_kind IN ('task','merge') AND owner_id IN ({marks}) ORDER BY owner_id, repo, pr_number");
            let c = self.read_conn()?;
            let mut st = c.prepare(&sql)?;
            let rows = st.query_map(rusqlite::params_from_iter(chunk.iter()), read_pr_track)?.collect::<Result<Vec<_>, _>>()?;
            for r in rows {
                if r.owner_kind == "merge" {
                    merge_rows.entry(r.owner_id.clone()).or_default().push(r);
                } else {
                    task_rows.entry(r.owner_id.clone()).or_default().push(r);
                }
            }
        }
        let mut out: HashMap<String, Vec<PrTrackRow>> = HashMap::new();
        for id in task_ids {
            if let Some(rows) = task_rows.remove(id) {
                out.insert(id.clone(), rows);
            } else if let Some(rows) = merge_rows.remove(id) {
                out.insert(id.clone(), rows);
            }
        }
        Ok(out)
    }

    pub fn pr_tracks_for(&self, owner_kind: &str, owner_id: &str) -> anyhow::Result<Vec<PrTrackRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(&format!("SELECT {COLS} FROM pr_tracks WHERE owner_kind = ?1 AND owner_id = ?2 ORDER BY repo, pr_number"))?;
        let rows = st.query_map(params![owner_kind, owner_id], read_pr_track)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn pr_track_for_repo(&self, owner_kind: &str, owner_id: &str, repo: &str) -> anyhow::Result<Option<PrTrackRow>> {
        let c = self.read_conn()?;
        Ok(c.query_row(&format!("SELECT {COLS} FROM pr_tracks WHERE owner_kind = ?1 AND owner_id = ?2 AND repo = ?3"), params![owner_kind, owner_id, repo], read_pr_track).optional()?)
    }
}
