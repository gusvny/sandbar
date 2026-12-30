use crate::strings;
use serde::Deserialize;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct Figures {
    pub calls: i64,
    pub prompt: i64,
    pub cached: i64,
    pub uncached: i64,
    pub completion: i64,
    pub max_prompt: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Bucket {
    pub step: String,
    pub round: Option<i64>,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(flatten)]
    pub figures: Figures,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub over_cap: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TaskUsage {
    pub task: String,
    pub cap: i64,
    pub now: String,
    #[serde(default)]
    pub buckets: Vec<Bucket>,
    pub total: Figures,
}

impl TaskUsage {
    pub fn is_empty(&self) -> bool {
        self.buckets.is_empty()
    }

    pub fn total_words(&self) -> String {
        strings::tf("usage.total", &[("line", &figures_words(&self.total))])
    }
}

impl Bucket {
    pub fn is_other(&self) -> bool {
        self.step == "other"
    }

    pub fn label(&self) -> String {
        match self.round {
            Some(n) if self.step == "review" => strings::tf("usage.review_round", &[("n", &n.to_string())]),
            Some(n) => strings::tf("usage.round", &[("n", &n.to_string()), ("step", &self.step)]),
            None => strings::t("usage.other").to_owned(),
        }
    }

    pub fn words(&self) -> String {
        let mut words = format!("{} · {}", self.label(), figures_words_or_none(&self.figures));
        if self.running {
            words.push_str(" · ");
            words.push_str(strings::t("usage.so_far"));
        }
        if self.over_cap {
            words.push_str(" · ");
            words.push_str(strings::t("usage.over_cap"));
        }
        words
    }
}

pub fn figures_words(f: &Figures) -> String {
    let cached_percent = if f.prompt > 0 { (f.cached as f64 / f.prompt as f64 * 100.0).round().clamp(0.0, 100.0) as i64 } else { 0 };
    let said = strings::tf("usage.cached_percent", &[("p", &cached_percent.to_string())]);
    let args = [("calls", f.calls.to_string()), ("in", strings::big(f.prompt.max(0) as u64)), ("cached", said), ("uncached", strings::big(f.uncached.max(0) as u64)), ("out", strings::big(f.completion.max(0) as u64))];
    let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
    match f.max_prompt {
        Some(max) => strings::tf("usage.line", &[args[0], args[1], args[2], args[3], args[4], ("max", &strings::big(max.max(0) as u64))]),
        None => strings::tf("usage.line_no_max", &args),
    }
}

fn figures_words_or_none(f: &Figures) -> String {
    if f.calls == 0 { strings::t("usage.no_calls").to_owned() } else { figures_words(f) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn figures(calls: i64, prompt: i64, cached: i64, completion: i64, max_prompt: Option<i64>) -> Figures {
        Figures { calls, prompt, cached, uncached: prompt - cached, completion, max_prompt }
    }

    #[test]
    fn a_bucket_is_one_line_with_the_cached_share_the_uncached_figure_and_the_largest_context() {
        let b = Bucket { step: "agent".into(), round: Some(2), models: vec!["zai-a/glm-5.4".into()], figures: figures(252, 30_200_000, 29_294_000, 125_000, Some(174_000)), started_at: None, ended_at: None, running: false, over_cap: false };
        assert_eq!(b.words(), "Round 2 · agent · 252 calls · 30.20M in (97% cached, 906.0k uncached) · 125.0k out · max 174.0k");
        let review = Bucket { step: "review".into(), round: Some(1), models: vec![], figures: figures(3, 900_000, 1_000, 2_000, None), ..b.clone() };
        assert_eq!(review.words(), "Review round 1 · 3 calls · 900.0k in (0% cached, 899.0k uncached) · 2.0k out", "no call reported a context: the line ends at the output");
        let other = Bucket { step: "other".into(), round: None, running: false, over_cap: true, ..review.clone() };
        assert!(other.is_other() && !review.is_other());
        assert_eq!(other.words(), "Outside the rounds · 3 calls · 900.0k in (0% cached, 899.0k uncached) · 2.0k out · over the cap", "a bucket over the cap is marked in plain words");
        let running = Bucket { running: true, ..b.clone() };
        assert!(running.words().ends_with(" · so far"), "a running round says its figures are so far: {}", running.words());
        let quiet = Bucket { figures: Figures::default(), ..b.clone() };
        assert_eq!(quiet.words(), "Round 2 · agent · no calls yet");
        let usage = TaskUsage { task: "t".into(), cap: 20_000_000, now: String::new(), buckets: vec![b.clone(), other.clone()], total: figures(255, 31_100_000, 29_300_000, 127_000, Some(174_000)) };
        assert_eq!(usage.total_words(), "Total · 255 calls · 31.10M in (94% cached, 1.80M uncached) · 127.0k out · max 174.0k");
        assert!(!usage.is_empty() && TaskUsage { buckets: vec![], ..usage }.is_empty(), "a task with no round has nothing to draw");
    }
}
