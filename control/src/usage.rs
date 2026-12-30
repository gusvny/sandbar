use crate::store::ActivityRow;
use chrono::{DateTime, SecondsFormat};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, OnceLock};

pub const USAGE_ROUND_CAP_TOKENS: i64 = 20_000_000;

pub const OTHER: &str = "other";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UsageRow {
    pub created_at: i64,
    pub model: String,
    pub provider: String,
    pub prompt_tokens: Option<i64>,
    pub cache_read_tokens: Option<i64>,
    pub completion_tokens: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Figures {
    pub calls: i64,
    pub prompt: i64,
    pub cached: i64,
    pub uncached: i64,
    pub completion: i64,
    pub max_prompt: Option<i64>,
}

impl Figures {
    fn add(&mut self, row: &UsageRow) {
        self.calls += 1;
        self.prompt += row.prompt_tokens.unwrap_or(0);
        self.cached += row.cache_read_tokens.unwrap_or(0);
        self.completion += row.completion_tokens.unwrap_or(0);
        if let Some(p) = row.prompt_tokens {
            self.max_prompt = Some(self.max_prompt.map_or(p, |m| m.max(p)));
        }
    }

    fn absorb(&mut self, other: &Figures) {
        self.calls += other.calls;
        self.prompt += other.prompt;
        self.cached += other.cached;
        self.uncached += other.uncached;
        self.completion += other.completion;
        self.max_prompt = match (self.max_prompt, other.max_prompt) {
            (None, p) => p,
            (Some(m), Some(p)) => Some(m.max(p)),
            (Some(m), None) => Some(m),
        };
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Bucket {
    pub step: String,
    pub round: Option<i64>,
    pub models: Vec<String>,
    #[serde(flatten)]
    pub figures: Figures,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub running: bool,
    pub over_cap: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    pub task: String,
    pub cap: i64,
    pub now: String,
    pub buckets: Vec<Bucket>,
    pub total: Figures,
}

fn seconds(started_at: &str) -> i64 {
    DateTime::parse_from_rfc3339(started_at).map(|t| t.timestamp()).unwrap_or(0)
}

pub fn report(task_id: &str, activity: &[ActivityRow], rows: &[UsageRow], now: i64) -> Report {
    let cap = USAGE_ROUND_CAP_TOKENS;
    let now_text = DateTime::<chrono::Utc>::from_timestamp(now, 0).map(|t| t.to_rfc3339_opts(SecondsFormat::Secs, true)).unwrap_or_default();
    let mut rounds: Vec<&ActivityRow> = activity.iter().filter(|a| matches!(a.kind.as_str(), "agent" | "review")).collect();
    rounds.sort_by_key(|a| (seconds(&a.started_at), a.id));
    let starts: Vec<i64> = rounds.iter().map(|a| seconds(&a.started_at)).collect();
    let window_of = |at: i64| if at > now { None } else { starts.partition_point(|s| *s <= at).checked_sub(1) };
    let mut groups: BTreeMap<(String, Option<i64>), (Vec<usize>, Figures, BTreeSet<String>)> = BTreeMap::new();
    for (i, a) in rounds.iter().enumerate() {
        groups.entry((a.kind.clone(), a.round)).or_default().0.push(i);
    }
    let mut other = (Figures::default(), BTreeSet::new());
    for row in rows {
        let model = format!("{}/{}", row.provider, row.model);
        match window_of(row.created_at) {
            Some(i) => {
                let (_, figures, models) = groups.get_mut(&(rounds[i].kind.clone(), rounds[i].round)).expect("every round row made its group");
                figures.add(row);
                models.insert(model);
            }
            None => {
                other.0.add(row);
                other.1.insert(model);
            }
        }
    }
    let mut buckets: Vec<Bucket> = groups
        .into_iter()
        .map(|((step, round), (windows, mut figures, models))| {
            let (first, last) = (windows[0], *windows.last().expect("a group holds the window that put it there"));
            figures.uncached = figures.prompt - figures.cached;
            Bucket {
                step,
                round,
                models: models.into_iter().collect(),
                over_cap: figures.prompt > cap,
                started_at: Some(rounds[first].started_at.clone()),
                ended_at: Some(rounds.get(last + 1).map(|next| next.started_at.clone()).unwrap_or_else(|| now_text.clone())),
                running: rounds[last].status.is_none(),
                figures,
            }
        })
        .collect();
    buckets.sort_by_key(|b| seconds(b.started_at.as_deref().unwrap_or_default()));
    let mut total = Figures::default();
    for bucket in &buckets {
        total.absorb(&bucket.figures);
    }
    let (mut figures, models) = other;
    if figures.calls > 0 {
        figures.uncached = figures.prompt - figures.cached;
        total.absorb(&figures);
        buckets.push(Bucket { step: OTHER.to_owned(), round: None, models: models.into_iter().collect(), over_cap: figures.prompt > cap, started_at: None, ended_at: None, running: false, figures });
    }
    Report { task: task_id.to_owned(), cap, now: now_text, buckets, total }
}

pub fn announce(task_id: &str, buckets: &[Bucket], cap: i64) -> Vec<String> {
    static SAID: OnceLock<Mutex<BTreeSet<(String, String, i64)>>> = OnceLock::new();
    let mut said = SAID.get_or_init(|| Mutex::new(BTreeSet::new())).lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    buckets
        .iter()
        .filter(|b| b.over_cap)
        .filter_map(|b| b.round.map(|n| (b.step.clone(), n)))
        .filter(|(step, n)| said.insert((task_id.to_owned(), step.clone(), *n)))
        .map(|(step, n)| {
            let line = format!("[usage] task {task_id} round {n} {step} passed {cap} prompt tokens");
            eprintln!("{line}");
            line
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn activity(id: i64, kind: &str, round: i64, started_at: &str, status: Option<&str>) -> ActivityRow {
        ActivityRow {
            id,
            task_id: "t".into(),
            kind: kind.into(),
            round: Some(round),
            started_at: started_at.into(),
            elapsed_s: Some(0.0),
            tokens: None,
            turns: None,
            status: status.map(str::to_owned),
            result: None,
            attempts: None,
            reason: None,
            attempt: Some(1),
        }
    }

    fn row(created_at: i64, model: &str, prompt: Option<i64>, cache_read: Option<i64>, completion: Option<i64>) -> UsageRow {
        UsageRow { created_at, model: model.into(), provider: "zai-a".into(), prompt_tokens: prompt, cache_read_tokens: cache_read, completion_tokens: completion }
    }

    fn at(text: &str) -> i64 {
        seconds(text)
    }

    #[test]
    fn the_rows_fall_into_their_round_windows_and_the_rest_into_other() {
        let activity = vec![
            activity(1, "verify:control-tests:app", 1, "2026-12-22T10:00:30Z", Some("green")),
            activity(2, "agent", 1, "2026-12-22T10:00:00Z", Some("done")),
            activity(3, "review", 1, "2026-12-22T10:05:00Z", Some("done")),
            activity(4, "agent", 2, "2026-12-22T10:20:00Z", None),
        ];
        let t = |m: i64| at("2026-12-22T10:00:00Z") + m * 60;
        let rows = vec![
            row(t(0) - 1, "glm-5.4", Some(1000), Some(1000), Some(1)),
            row(t(0), "glm-5.4", Some(100), Some(90), Some(7)),
            row(t(4), "glm-5.4", Some(200), Some(150), Some(9)),
            row(t(5), "glm-5.3-flash", Some(300), Some(0), None),
            row(t(19), "glm-5.3-flash", Some(400), Some(400), Some(3)),
            row(t(20), "glm-5.4", Some(500), Some(250), Some(5)),
            row(t(21), "glm-5.4", None, None, None),
            row(t(30) + 1, "glm-5.4", Some(600), Some(600), Some(6)),
        ];
        let r = report("t", &activity, &rows, t(30));
        assert_eq!(
            r,
            Report {
                task: "t".into(),
                cap: USAGE_ROUND_CAP_TOKENS,
                now: "2026-12-22T10:30:00Z".into(),
                buckets: vec![
                    Bucket {
                        step: "agent".into(),
                        round: Some(1),
                        models: vec!["zai-a/glm-5.4".into()],
                        figures: Figures { calls: 2, prompt: 300, cached: 240, uncached: 60, completion: 16, max_prompt: Some(200) },
                        started_at: Some("2026-12-22T10:00:00Z".into()),
                        ended_at: Some("2026-12-22T10:05:00Z".into()),
                        running: false,
                        over_cap: false,
                    },
                    Bucket {
                        step: "review".into(),
                        round: Some(1),
                        models: vec!["zai-a/glm-5.3-flash".into()],
                        figures: Figures { calls: 2, prompt: 700, cached: 400, uncached: 300, completion: 3, max_prompt: Some(400) },
                        started_at: Some("2026-12-22T10:05:00Z".into()),
                        ended_at: Some("2026-12-22T10:20:00Z".into()),
                        running: false,
                        over_cap: false,
                    },
                    Bucket {
                        step: "agent".into(),
                        round: Some(2),
                        models: vec!["zai-a/glm-5.4".into()],
                        figures: Figures { calls: 2, prompt: 500, cached: 250, uncached: 250, completion: 5, max_prompt: Some(500) },
                        started_at: Some("2026-12-22T10:20:00Z".into()),
                        ended_at: Some("2026-12-22T10:30:00Z".into()),
                        running: true,
                        over_cap: false,
                    },
                    Bucket {
                        step: "other".into(),
                        round: None,
                        models: vec!["zai-a/glm-5.4".into()],
                        figures: Figures { calls: 2, prompt: 1600, cached: 1600, uncached: 0, completion: 7, max_prompt: Some(1000) },
                        started_at: None,
                        ended_at: None,
                        running: false,
                        over_cap: false,
                    },
                ],
                total: Figures { calls: 8, prompt: 3100, cached: 2490, uncached: 610, completion: 31, max_prompt: Some(1000) },
            },
            "{r:#?}"
        );
    }

    #[test]
    fn a_round_over_the_cap_is_flagged_in_the_answer_and_logged_once() {
        let activity = vec![
            activity(1, "agent", 1, "2026-12-22T11:00:00Z", Some("done")),
            activity(2, "agent", 1, "2026-12-22T11:10:00Z", Some("done")),
            activity(3, "review", 1, "2026-12-22T11:30:00Z", None),
            activity(4, "approval", 1, "2026-12-22T11:40:00Z", None),
        ];
        let t = at("2026-12-22T11:00:00Z");
        let rows = vec![
            row(t + 60, "glm-5.4", Some(USAGE_ROUND_CAP_TOKENS), Some(0), Some(1)),
            row(t + 11 * 60, "glm-5.4", Some(1), Some(0), Some(1)),
            row(t + 31 * 60, "glm-5.3-flash", Some(5), Some(5), Some(1)),
        ];
        let r = report("t-cap", &activity, &rows, t + 40 * 60);
        let agent = &r.buckets[0];
        assert_eq!((agent.step.as_str(), agent.round, agent.figures.calls, agent.figures.prompt, agent.over_cap, agent.started_at.as_deref(), agent.ended_at.as_deref()), ("agent", Some(1), 2, USAGE_ROUND_CAP_TOKENS + 1, true, Some("2026-12-22T11:00:00Z"), Some("2026-12-22T11:30:00Z")), "a resumed round's two rows are one round, its window spanning both attempts: {agent:#?}");
        let review = &r.buckets[1];
        assert_eq!((review.step.as_str(), review.running, review.over_cap, review.figures.calls), ("review", true, false, 1), "the running round shows its figures so far: {review:#?}");
        assert!(r.buckets.iter().all(|b| b.step != OTHER), "no rows outside a window: no other bucket");

        let lines = announce("t-cap", &r.buckets, r.cap);
        assert_eq!(lines, vec![format!("[usage] task t-cap round 1 agent passed {USAGE_ROUND_CAP_TOKENS} prompt tokens")], "one line per round over the cap, not per call");
        assert!(announce("t-cap", &r.buckets, r.cap).is_empty(), "the same round is not logged twice however often the answer is read");
        let again = announce("t-cap-2", &r.buckets, r.cap);
        assert_eq!(again.len(), 1, "another task's round is its own line: {again:?}");
    }

    #[test]
    fn a_task_without_rounds_or_rows_answers_nothing_but_the_shape() {
        let r = report("t-empty", &[], &[], 1_700_000_000);
        assert_eq!(r.buckets, vec![], "{r:#?}");
        assert_eq!(r.total, Figures::default());
        let with_round = report("t", &[activity(1, "agent", 1, "2026-12-22T12:00:00Z", None)], &[], 1_700_000_000);
        assert_eq!(with_round.buckets.len(), 1, "a round with no call yet is a round: {with_round:#?}");
        assert_eq!((with_round.buckets[0].figures.calls, with_round.buckets[0].running, with_round.buckets[0].started_at.as_deref()), (0, true, Some("2026-12-22T12:00:00Z")));
    }
}
