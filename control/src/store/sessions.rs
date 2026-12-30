use super::*;

impl Store {
    pub fn insert_session(&self, s: &SessionRow) -> anyhow::Result<()> {
        let c = self.write_conn();
        insert_session_row(&c, s)?;
        Ok(())
    }

    pub fn session(&self, id: &str) -> anyhow::Result<Option<SessionRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(&format!("SELECT {SESSION_COLS} FROM session WHERE id = ?1"))?;
        let mut rows = st.query([&id])?;
        Ok(match rows.next()? { Some(r) => Some(session_row(r)?), None => None })
    }

    pub fn sessions(&self, project: Option<&str>, limit: usize) -> anyhow::Result<Vec<SessionRow>> {
        let c = self.read_conn()?;
        let mut sql = format!("SELECT {SESSION_COLS} FROM session");
        let mut p: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        if let Some(pr) = project {
            sql.push_str(" WHERE project = ?1");
            p.push(Box::new(pr.to_owned()));
        }
        sql.push_str(&format!(" ORDER BY created_at DESC, id DESC LIMIT {}", limit.min(1000)));
        let mut st = c.prepare(&sql)?;
        let refs: Vec<&dyn rusqlite::ToSql> = p.iter().map(|b| b.as_ref()).collect();
        let rows = st.query_map(refs.as_slice(), session_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn sessions_of_kinds(&self, project: Option<&str>, kinds: &[&str], limit: usize) -> anyhow::Result<Vec<SessionRow>> {
        if kinds.is_empty() {
            return Ok(Vec::new());
        }
        let c = self.read_conn()?;
        let mut sql = format!("SELECT {SESSION_COLS} FROM session WHERE kind IN (");
        let mut p: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        for (i, k) in kinds.iter().enumerate() {
            if i > 0 {
                sql.push(',');
            }
            sql.push('?');
            p.push(Box::new((*k).to_owned()));
        }
        sql.push(')');
        if let Some(pr) = project {
            sql.push_str(" AND project = ?");
            p.push(Box::new(pr.to_owned()));
        }
        sql.push_str(&format!(" ORDER BY created_at DESC, id DESC LIMIT {}", limit.min(1000)));
        let mut st = c.prepare(&sql)?;
        let refs: Vec<&dyn rusqlite::ToSql> = p.iter().map(|b| b.as_ref()).collect();
        let rows = st.query_map(refs.as_slice(), session_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn reopen_session(&self, old: &str, successor: &SessionRow, at: &str) -> anyhow::Result<()> {
        let c = self.write_conn();
        let tx = c.unchecked_transaction()?;
        let closed = tx.execute(
            "UPDATE session SET ended_at = ?2, ended_reason = 'reopened', reopened_as = ?3, gateway_token_id = NULL WHERE id = ?1 AND ended_at IS NULL",
            params![old, at, successor.id],
        )?;
        if closed == 0 {
            anyhow::bail!("session {old} is already closed; it cannot be reopened");
        }
        insert_session_row(&tx, successor)?;
        tx.execute("UPDATE subscription SET session_id = ?2 WHERE session_id = ?1", params![old, successor.id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn end_session(&self, id: &str) -> anyhow::Result<bool> {
        let c = self.write_conn();
        let n = c.execute("UPDATE session SET ended_at = ?2, gateway_token_id = NULL WHERE id = ?1 AND ended_at IS NULL", params![id, now()])?;
        if n > 0 {
            c.execute("UPDATE subscription SET active = 0, state = 'closed' WHERE session_id = ?1 AND active = 1", [id])?;
        }
        Ok(n > 0)
    }

    pub fn set_session_agent_session(&self, id: &str, agent_session: &str) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute("UPDATE session SET agent_session = ?2 WHERE id = ?1", params![id, agent_session])?;
        Ok(())
    }

    pub fn upsert_task_transcript(&self, task: &str, project: &str, role: &str, model: &str, path: &str, agent_session: &str) -> anyhow::Result<()> {
        self.upsert_task_round_transcript(task, task, project, role, model, "task", path, agent_session)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_task_round_transcript(&self, id: &str, task: &str, project: &str, role: &str, model: &str, kind: &str, path: &str, agent_session: &str) -> anyhow::Result<()> {
        let c = self.write_conn();
        let now = now();
        c.execute(
            "INSERT INTO session(id, project, role, title, model, thinking, permission, created_at, ended_at, agent_session, gateway_token_id, api_token_hash, kind, path)
             VALUES (?1,?2,?3,?4,?5,'medium','workspace-write',?6,?6,?7,NULL,NULL,?8,?9)
             ON CONFLICT(id) DO UPDATE SET project=excluded.project, role=excluded.role, model=excluded.model,
                 agent_session=excluded.agent_session, kind=excluded.kind, path=excluded.path
             WHERE session.kind = excluded.kind",
            params![id, project, role, task, model, now, agent_session, kind, path],
        )?;
        Ok(())
    }

    pub fn set_session_path(&self, id: &str, path: &str) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute("UPDATE session SET path = ?2 WHERE id = ?1", params![id, path])?;
        Ok(())
    }

    pub fn sessions_without_path(&self, kind: &str) -> anyhow::Result<Vec<SessionRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(&format!("SELECT {SESSION_COLS} FROM session WHERE kind = ?1 AND path IS NULL ORDER BY created_at, id"))?;
        let rows = st.query_map([kind], session_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn set_session_model(&self, id: &str, model: &str) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute("UPDATE session SET model = ?2 WHERE id = ?1", params![id, model])?;
        Ok(())
    }

    pub fn set_session_thinking(&self, id: &str, thinking: &str) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute("UPDATE session SET thinking = ?2 WHERE id = ?1", params![id, thinking])?;
        Ok(())
    }

    pub fn set_session_permission(&self, id: &str, permission: &str) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute("UPDATE session SET permission = ?2 WHERE id = ?1", params![id, permission])?;
        Ok(())
    }

    pub fn set_session_title(&self, id: &str, title: &str) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute("UPDATE session SET title = ?2 WHERE id = ?1", params![id, title])?;
        Ok(())
    }

    pub fn open_session_titles(&self, except: Option<&str>) -> anyhow::Result<BTreeSet<String>> {
        let c = self.read_conn()?;
        let mut st = c.prepare("SELECT title FROM session WHERE ended_at IS NULL AND (?1 IS NULL OR id != ?1)")?;
        let rows = st.query_map([&except], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<Result<BTreeSet<_>, _>>()?)
    }

    pub fn set_session_token(&self, id: &str, token_id: &str) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute("UPDATE session SET gateway_token_id = ?2 WHERE id = ?1", params![id, token_id])?;
        Ok(())
    }

    pub fn set_session_api_token_hash(&self, id: &str, hash: &str) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute("UPDATE session SET api_token_hash = ?2 WHERE id = ?1", params![id, hash])?;
        Ok(())
    }

    pub fn session_by_api_token_hash(&self, hash: &str) -> anyhow::Result<Option<SessionRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(&format!("SELECT {SESSION_COLS} FROM session WHERE api_token_hash = ?1"))?;
        let mut rows = st.query([&hash])?;
        Ok(match rows.next()? { Some(r) => Some(session_row(r)?), None => None })
    }

    pub fn session_task_ids(&self, session_id: &str) -> anyhow::Result<Vec<String>> {
        let c = self.read_conn()?;
        let by = format!("session:{session_id}");
        let mut st = c.prepare("SELECT id FROM task WHERE created_by = ?1 ORDER BY created_at DESC, id DESC")?;
        let rows = st.query_map([&by], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn open_sessions_of(&self, project: &str) -> anyhow::Result<Vec<SessionRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(&format!("SELECT {SESSION_COLS} FROM session WHERE project = ?1 AND ended_at IS NULL ORDER BY created_at"))?;
        let rows = st.query_map([&project], session_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn bot_by_name(&self, project: &str, name: &str) -> anyhow::Result<Option<SessionRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(&format!("SELECT {SESSION_COLS} FROM session WHERE project = ?1 AND kind = 'bot' AND bot_name = ?2 AND COALESCE(ended_reason, '') <> 'reopened' ORDER BY ended_at IS NOT NULL, created_at DESC LIMIT 1"))?;
        let mut rows = st.query(params![project, name])?;
        Ok(match rows.next()? { Some(r) => Some(session_row(r)?), None => None })
    }

    pub fn bots(&self, project: Option<&str>) -> anyhow::Result<Vec<SessionRow>> {
        let c = self.read_conn()?;
        let mut sql = format!("SELECT {SESSION_COLS} FROM session WHERE kind = 'bot' AND COALESCE(ended_reason, '') <> 'reopened'");
        let mut p: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        if let Some(pr) = project {
            sql.push_str(" AND project = ?1");
            p.push(Box::new(pr.to_owned()));
        }
        sql.push_str(" ORDER BY created_at DESC, id DESC");
        let mut st = c.prepare(&sql)?;
        let refs: Vec<&dyn rusqlite::ToSql> = p.iter().map(|b| b.as_ref()).collect();
        let rows = st.query_map(refs.as_slice(), session_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn tasks_owned_by(&self, project: &str, name: &str) -> anyhow::Result<i64> {
        let c = self.read_conn()?;
        Ok(c.query_row("SELECT COUNT(*) FROM task WHERE project = ?1 AND owner = ?2", params![project, name], |r| r.get(0))?)
    }

    pub fn insert_session_message(&self, m: &SessionMessageRow) -> anyhow::Result<i64> {
        let c = self.write_conn();
        c.execute(
            "INSERT INTO session_message(session_id, at, role, text, source, model, status, usage, turns, context, history_cap, history_dropped, attachments) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![m.session_id, m.at, m.role, m.text, m.source.as_ref().map(|v| v.to_string()), m.model, m.status, m.usage.as_ref().map(|v| v.to_string()), m.turns, m.context, m.history_cap, m.history_dropped, m.attachments.as_ref().map(|a| serde_json::to_string(a).unwrap_or_else(|_| "[]".into()))],
        )?;
        Ok(c.last_insert_rowid())
    }

    pub fn update_session_message(&self, id: i64, status: &str, usage: Option<&Value>, turns: Option<i64>) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute("UPDATE session_message SET status = ?2, usage = ?3, turns = COALESCE(?4, turns) WHERE id = ?1", params![id, status, usage.map(|v| v.to_string()), turns])?;
        Ok(())
    }

    pub fn session_messages(&self, session_id: &str) -> anyhow::Result<Vec<SessionMessageRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare("SELECT id, session_id, at, role, text, source, model, status, usage, turns, context, history_cap, history_dropped, attachments FROM session_message WHERE session_id = ?1 ORDER BY id")?;
        let rows = st.query_map([&session_id], message_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn last_session_message(&self, session_id: &str) -> anyhow::Result<Option<SessionMessageRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare("SELECT id, session_id, at, role, text, source, model, status, usage, turns, context, history_cap, history_dropped, attachments FROM session_message WHERE session_id = ?1 ORDER BY id DESC LIMIT 1")?;
        let mut rows = st.query([&session_id])?;
        Ok(match rows.next()? { Some(r) => Some(message_row(r)?), None => None })
    }


    pub fn insert_session_attachment(&self, a: &AttachmentRow) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute(
            "INSERT INTO session_attachment(id, session_id, name, media_type, bytes, created_at, from_side, note, source) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![a.id, a.session_id, a.name, a.media_type, a.bytes, a.created_at, a.from, a.note, a.source],
        )?;
        Ok(())
    }

    pub fn session_attachment(&self, session_id: &str, id: &str) -> anyhow::Result<Option<AttachmentRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare("SELECT id, session_id, name, media_type, bytes, created_at, from_side, note, source FROM session_attachment WHERE session_id = ?1 AND id = ?2")?;
        let mut rows = st.query(params![session_id, id])?;
        Ok(match rows.next()? { Some(r) => Some(attachment_row(r)?), None => None })
    }

    pub fn session_attachments(&self, session_id: &str) -> anyhow::Result<Vec<AttachmentRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare("SELECT id, session_id, name, media_type, bytes, created_at, from_side, note, source FROM session_attachment WHERE session_id = ?1 ORDER BY created_at, id")?;
        let rows = st.query_map([&session_id], attachment_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn delete_session_attachment(&self, session_id: &str, id: &str) -> anyhow::Result<bool> {
        let c = self.write_conn();
        let n = c.execute("DELETE FROM session_attachment WHERE session_id = ?1 AND id = ?2", params![session_id, id])?;
        Ok(n > 0)
    }

    pub fn delete_session_attachments(&self, session_id: &str) -> anyhow::Result<usize> {
        let c = self.write_conn();
        Ok(c.execute("DELETE FROM session_attachment WHERE session_id = ?1", [session_id])?)
    }

    pub fn delete_session(&self, id: &str) -> anyhow::Result<bool> {
        let c = self.write_conn();
        let tx = c.unchecked_transaction()?;
        for table in ["session_message", "session_attachment", "subscription_log", "subscription", "bot_day"] {
            tx.execute(&format!("DELETE FROM {table} WHERE session_id = ?1"), [id])?;
        }
        let gone = tx.execute("DELETE FROM session WHERE id = ?1", [id])? > 0;
        tx.commit()?;
        Ok(gone)
    }
}

fn insert_session_row(c: &Connection, s: &SessionRow) -> anyhow::Result<()> {
    c.execute(
        "INSERT INTO session(id, project, role, title, model, thinking, permission, created_at, ended_at, agent_session, gateway_token_id, api_token_hash, kind, path, bot_name, bot_goal, history_window, history_refresh, ended_reason, reopened_as, handover, bot_goal_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22)",
        params![s.id, s.project, s.role, s.title, s.model, s.thinking, s.permission, s.created_at, s.ended_at, s.agent_session, s.gateway_token_id, s.api_token_hash, s.kind, s.path, s.bot_name, s.bot_goal, s.history_window, s.history_refresh, s.ended_reason, s.reopened_as, s.handover.as_ref().map(serde_json::to_string).transpose()?, s.bot_goal_at],
    )?;
    Ok(())
}

fn session_row(r: &rusqlite::Row) -> rusqlite::Result<SessionRow> {
    Ok(SessionRow {
        id: r.get(0)?,
        project: r.get(1)?,
        role: r.get(2)?,
        title: r.get(3)?,
        model: r.get(4)?,
        thinking: r.get(5)?,
        permission: r.get(6)?,
        created_at: r.get(7)?,
        ended_at: r.get(8)?,
        agent_session: r.get(9)?,
        gateway_token_id: r.get(10)?,
        api_token_hash: r.get(11)?,
        kind: r.get(12)?,
        path: r.get(13)?,
        bot_name: r.get(14)?,
        bot_goal: r.get(15)?,
        history_window: r.get(16)?,
        history_refresh: r.get(17)?,
        ended_reason: r.get(18)?,
        reopened_as: r.get(19)?,
        handover: r
            .get::<_, Option<String>>(20)?
            .as_deref()
            .map(serde_json::from_str::<Handover>)
            .transpose()
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(20, rusqlite::types::Type::Text, Box::new(e)))?,
        bot_goal_at: r.get(21)?,
    })
}

fn message_row(r: &rusqlite::Row) -> rusqlite::Result<SessionMessageRow> {
    Ok(SessionMessageRow {
        meter: None,
        id: r.get(0)?,
        session_id: r.get(1)?,
        at: r.get(2)?,
        role: r.get(3)?,
        text: r.get(4)?,
        source: r.get::<_, Option<String>>(5)?.and_then(|s| serde_json::from_str(&s).ok()),
        model: r.get(6)?,
        status: r.get(7)?,
        usage: r.get::<_, Option<String>>(8)?.map(pj),
        turns: r.get(9)?,
        context: r.get(10)?,
        history_cap: r.get(11)?,
        history_dropped: r.get(12)?,
        attachments: r.get::<_, Option<String>>(13)?.and_then(|s| serde_json::from_str(&s).ok()),
        tool_calls: None,
        permission: None,
    })
}

fn attachment_row(r: &rusqlite::Row) -> rusqlite::Result<AttachmentRow> {
    let from: String = r.get(6)?;
    Ok(AttachmentRow {
        id: r.get(0)?,
        session_id: r.get(1)?,
        name: r.get(2)?,
        media_type: r.get(3)?,
        bytes: r.get(4)?,
        created_at: r.get(5)?,
        from: if from.is_empty() { crate::attachments::PERSON.to_owned() } else { from },
        note: r.get(7)?,
        source: r.get(8)?,
    })
}
