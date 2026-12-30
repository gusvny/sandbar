use super::*;

impl Store {
    pub fn insert_subscription(&self, s: &SubscriptionRow) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute(
            "INSERT INTO subscription(id, session_id, source, condition, prompt, created_by, created_at, expires_at, once, active, next_due_at, last_event_id, open_event_ids, coalesced, coalesced_text, state, last_fired_at, looked_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
            params![
                s.id, s.session_id, j(s.source.clone()), j(s.condition.clone()), s.prompt, s.created_by, s.created_at, s.expires_at,
                if s.once { 1 } else { 0 }, if s.active { 1 } else { 0 }, s.next_due_at, s.last_event_id, open_ids_text(&s.open_event_ids), s.coalesced, s.coalesced_text, s.state, s.last_fired_at, s.looked_at
            ],
        )?;
        Ok(())
    }

    pub fn subscription(&self, id: &str) -> anyhow::Result<Option<SubscriptionRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare("SELECT id, session_id, source, condition, prompt, created_by, created_at, expires_at, once, active, next_due_at, last_event_id, coalesced, coalesced_text, state, last_fired_at, open_event_ids, looked_at FROM subscription WHERE id = ?1")?;
        let mut rows = st.query([&id])?;
        Ok(match rows.next()? { Some(r) => Some(row_to_subscription(r)?), None => None })
    }

    pub fn subscriptions_of(&self, session_id: &str) -> anyhow::Result<Vec<SubscriptionRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare("SELECT id, session_id, source, condition, prompt, created_by, created_at, expires_at, once, active, next_due_at, last_event_id, coalesced, coalesced_text, state, last_fired_at, open_event_ids, looked_at FROM subscription WHERE session_id = ?1 ORDER BY active DESC, created_at, id")?;
        let rows = st.query_map([&session_id], row_to_subscription)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn active_subscriptions(&self) -> anyhow::Result<Vec<SubscriptionRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare("SELECT id, session_id, source, condition, prompt, created_by, created_at, expires_at, once, active, next_due_at, last_event_id, coalesced, coalesced_text, state, last_fired_at, open_event_ids, looked_at FROM subscription WHERE active = 1 ORDER BY created_at, id")?;
        let rows = st.query_map([], row_to_subscription)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn update_subscription(&self, s: &SubscriptionRow) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute(
            "UPDATE subscription SET active = ?2, next_due_at = ?3, last_event_id = ?4, coalesced = ?5, coalesced_text = ?6, state = ?7, last_fired_at = ?8, expires_at = ?9, open_event_ids = ?10, looked_at = ?11 WHERE id = ?1",
            params![s.id, if s.active { 1 } else { 0 }, s.next_due_at, s.last_event_id, s.coalesced, s.coalesced_text, s.state, s.last_fired_at, s.expires_at, open_ids_text(&s.open_event_ids), s.looked_at],
        )?;
        Ok(())
    }

    pub fn delete_subscription(&self, id: &str) -> anyhow::Result<bool> {
        let c = self.write_conn();
        Ok(c.execute("DELETE FROM subscription WHERE id = ?1", [id])? > 0)
    }

    pub fn active_subscription_count(&self, session_id: &str) -> anyhow::Result<i64> {
        let c = self.read_conn()?;
        Ok(c.query_row("SELECT COUNT(*) FROM subscription WHERE session_id = ?1 AND active = 1", [session_id], |r| r.get(0))?)
    }

    pub fn insert_subscription_log(&self, l: &SubscriptionLogRow) -> anyhow::Result<i64> {
        let c = self.write_conn();
        c.execute(
            "INSERT INTO subscription_log(subscription_id, session_id, at, outcome, detail) VALUES (?1,?2,?3,?4,?5)",
            params![l.subscription_id, l.session_id, l.at, l.outcome, l.detail],
        )?;
        Ok(c.last_insert_rowid())
    }

    pub fn subscription_logs_of(&self, session_id: &str) -> anyhow::Result<Vec<SubscriptionLogRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare("SELECT id, subscription_id, session_id, at, outcome, detail FROM subscription_log WHERE session_id = ?1 ORDER BY id")?;
        let rows = st.query_map([&session_id], |r| Ok(SubscriptionLogRow { id: r.get(0)?, subscription_id: r.get(1)?, session_id: r.get(2)?, at: r.get(3)?, outcome: r.get(4)?, detail: r.get(5)? }))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
}

fn row_to_subscription(r: &rusqlite::Row) -> rusqlite::Result<SubscriptionRow> {
    Ok(SubscriptionRow {
        id: r.get(0)?,
        session_id: r.get(1)?,
        source: pj(r.get(2)?),
        condition: pj(r.get(3)?),
        prompt: r.get(4)?,
        created_by: r.get(5)?,
        created_at: r.get(6)?,
        expires_at: r.get(7)?,
        once: r.get::<_, i64>(8)? != 0,
        active: r.get::<_, i64>(9)? != 0,
        next_due_at: r.get(10)?,
        last_event_id: r.get(11)?,
        coalesced: r.get(12)?,
        coalesced_text: r.get(13)?,
        state: r.get(14)?,
        last_fired_at: r.get(15)?,
        open_event_ids: parse_open_ids(&r.get::<_, String>(16)?),
        looked_at: r.get(17)?,
    })
}

fn open_ids_text(ids: &[i64]) -> String {
    if ids.is_empty() {
        String::new()
    } else {
        serde_json::to_string(ids).unwrap_or_default()
    }
}

fn parse_open_ids(s: &str) -> Vec<i64> {
    serde_json::from_str::<Vec<i64>>(s).unwrap_or_default()
}
