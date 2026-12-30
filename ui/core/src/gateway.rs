use crate::state::{AppState, Health, HealthState};
use crate::strings;
use serde::Deserialize;

pub const WINDOW_S: i64 = 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    Source,
    Model,
    Class,
    Project,
    Task,
    Bot,
    Session,
}

impl Cut {
    pub const ALL: [Cut; 7] = [Cut::Source, Cut::Model, Cut::Class, Cut::Project, Cut::Task, Cut::Bot, Cut::Session];

    pub fn name(self) -> &'static str {
        match self {
            Cut::Source => "source",
            Cut::Model => "model",
            Cut::Class => "class",
            Cut::Project => "project",
            Cut::Task => "task",
            Cut::Bot => "bot",
            Cut::Session => "session",
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Cut::Source => strings::t("settings.gateway.cut_source"),
            Cut::Model => strings::t("settings.gateway.cut_model"),
            Cut::Class => strings::t("settings.gateway.cut_class"),
            Cut::Project => strings::t("settings.gateway.cut_project"),
            Cut::Task => strings::t("settings.gateway.cut_task"),
            Cut::Bot => strings::t("settings.gateway.cut_bot"),
            Cut::Session => strings::t("settings.gateway.cut_session"),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct RouteEvent {
    #[serde(default)]
    pub class: String,
    #[serde(default)]
    pub status: i64,
    #[serde(default)]
    pub at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct RouteHealth {
    #[serde(default)]
    pub route: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub marked_until: Option<i64>,
    #[serde(default)]
    pub last_call: Option<RouteEvent>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct SourceHealth {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub routes: Vec<RouteHealth>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct HealthReport {
    #[serde(default)]
    pub now: i64,
    #[serde(default)]
    pub sources: Vec<SourceHealth>,
}

impl HealthReport {
    pub fn routes(&self) -> impl Iterator<Item = &RouteHealth> {
        self.sources.iter().flat_map(|s| s.routes.iter())
    }

    pub fn same_picture(&self, other: &HealthReport) -> bool {
        self.sources == other.sources
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct UsageBucket {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub calls: i64,
    #[serde(default)]
    pub prompt_tokens: Option<i64>,
    #[serde(default)]
    pub completion_tokens: Option<i64>,
    #[serde(default)]
    pub cache_read_tokens: Option<i64>,
    #[serde(default)]
    pub cache_write_tokens: Option<i64>,
    #[serde(default)]
    pub total_tokens: Option<i64>,
    #[serde(default)]
    pub moved_calls: i64,
    #[serde(default)]
    pub moves: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct UsageReport {
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub since: i64,
    #[serde(default)]
    pub until: i64,
    #[serde(default)]
    pub buckets: Vec<UsageBucket>,
}

impl UsageReport {
    pub fn same_picture(&self, other: &UsageReport) -> bool {
        self.buckets == other.buckets
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Figures {
    #[serde(default)]
    pub p50: Option<f64>,
    #[serde(default)]
    pub p90: Option<f64>,
    #[serde(default)]
    pub p99: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct LatencyBucket {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub calls: i64,
    #[serde(default)]
    pub crossed_stall: i64,
    #[serde(default)]
    pub crossed_share: f64,
    #[serde(default)]
    pub first_byte_ms: Figures,
    #[serde(default)]
    pub latency_ms: Figures,
    #[serde(default)]
    pub longest_silence_ms: Figures,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct LatencyReport {
    #[serde(default)]
    pub stall_s: u64,
    #[serde(default)]
    pub since: i64,
    #[serde(default)]
    pub until: i64,
    #[serde(default)]
    pub buckets: Vec<LatencyBucket>,
}

impl LatencyReport {
    pub fn same_picture(&self, other: &LatencyReport) -> bool {
        self.stall_s == other.stall_s && self.buckets == other.buckets
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Report<T> {
    Unread,
    Reading,
    Read(T),
    Failed(String),
}

impl<T> Default for Report<T> {
    fn default() -> Self {
        Report::Unread
    }
}

impl<T> Report<T> {
    pub fn asking(&mut self) {
        if self.is_unread() {
            *self = Report::Reading;
        }
    }

    pub fn is_unread(&self) -> bool {
        matches!(self, Report::Unread)
    }

    pub fn read(&self) -> Option<&T> {
        match self {
            Report::Read(report) => Some(report),
            _ => None,
        }
    }

    pub fn failed(&self) -> Option<&str> {
        match self {
            Report::Failed(words) => Some(words),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GatewayState {
    pub cut: Cut,
    pub health: Report<HealthReport>,
    pub usage: Report<UsageReport>,
    pub latency: Report<LatencyReport>,
}

impl Default for GatewayState {
    fn default() -> Self {
        GatewayState { cut: Cut::Source, health: Report::Unread, usage: Report::Unread, latency: Report::Unread }
    }
}

impl GatewayState {
    pub fn asking(&mut self) {
        self.health.asking();
        self.usage.asking();
        self.latency.asking();
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Machine {
    pub health: String,
    pub sentence: Option<String>,
    pub version: String,
    pub retry: bool,
    pub advice: Option<String>,
    pub raw: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableKind {
    Sources,
    Usage,
    Latency,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub span: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub kind: TableKind,
    pub groups: Vec<Group>,
    pub head: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    Reading,
    Empty,
    Failed(String),
    Table(Table),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub heading: String,
    pub body: Body,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub machine: Machine,
    pub sources: Block,
    pub usage: Block,
    pub latency: Block,
}

impl Section {
    pub fn blocks(&self) -> impl Iterator<Item = &Block> {
        [&self.sources, &self.usage, &self.latency].into_iter()
    }
}

pub fn dash() -> String {
    strings::t("settings.gateway.dash").to_owned()
}

pub fn section(state: &AppState, now_ms: i64) -> Section {
    let gateway = &state.gateway;
    Section {
        machine: machine(&state.health, &state.version, &state.version_build),
        sources: block("settings.gateway.sources", None, &gateway.health, |r| sources(r, now_ms)),
        usage: block("settings.gateway.usage", None, &gateway.usage, usage),
        latency: block(
            "settings.gateway.latency",
            gateway.latency.read().map(|r| strings::tf("settings.gateway.latency_bound", &[("s", &r.stall_s.to_string())])),
            &gateway.latency,
            latency,
        ),
    }
}

pub fn machine(health: &HealthState, version: &str, build: &str) -> Machine {
    let (word, sentence, retry) = match &health.health {
        Health::Unknown => ("settings.gateway.health_unknown", None, false),
        Health::Ok => ("settings.gateway.health_ok", None, false),
        Health::Degraded(_) => ("settings.gateway.health_degraded", Some(strings::t("health.degraded")), true),
        Health::Unreachable(_) => ("settings.gateway.health_unreachable", Some(strings::t("health.unreachable")), true),
    };
    let (advice, raw) = if health.show_details { (retry.then(|| strings::t("health.fix").to_owned()), (!health.raw.is_empty()).then(|| health.raw.clone())) } else { (None, None) };
    Machine { health: strings::t(word).to_owned(), sentence: sentence.map(str::to_owned), version: crate::statusbar::version_chip(build, version), retry, advice, raw }
}

fn block<T>(heading: &str, bound: Option<String>, report: &Report<T>, table: impl FnOnce(&T) -> Table) -> Block {
    let body = match report {
        Report::Unread | Report::Reading => Body::Reading,
        Report::Failed(words) => Body::Failed(words.clone()),
        Report::Read(report) => {
            let table = table(report);
            if table.rows.is_empty() { Body::Empty } else { Body::Table(table) }
        }
    };
    Block { heading: bound.unwrap_or_else(|| strings::t(heading).to_owned()), body }
}

pub fn sources(report: &HealthReport, now_ms: i64) -> Table {
    let head = ["settings.gateway.col_route", "settings.gateway.col_state", "settings.gateway.col_until", "settings.gateway.col_last_call"].iter().map(|id| strings::t(id).to_owned()).collect::<Vec<_>>();
    let rows = report
        .routes()
        .map(|r| vec![r.route.clone(), r.state.clone(), until_cell(r, now_ms), r.last_call.as_ref().map(last_call_cell).unwrap_or_else(dash)])
        .collect();
    Table { kind: TableKind::Sources, groups: Vec::new(), head: head.to_vec(), rows }
}

pub fn until_cell(route: &RouteHealth, now_ms: i64) -> String {
    let Some(secs) = route.marked_until else { return dash() };
    let time = strings::clock_secs(secs);
    let left = secs - now_ms.div_euclid(1000);
    if left > 0 { strings::tf("settings.gateway.until_in", &[("time", &time), ("left", &left_text(left))]) } else { time }
}

pub fn left_text(secs: i64) -> String {
    if secs < 60 {
        strings::tf("settings.gateway.in_s", &[("n", &secs.to_string())])
    } else {
        strings::tf("settings.gateway.in_min", &[("n", &(secs / 60).to_string())])
    }
}

pub fn last_call_cell(call: &RouteEvent) -> String {
    strings::tf("settings.gateway.last_call", &[("class", &call.class), ("time", &strings::clock_secs(call.at))])
}

pub fn usage(report: &UsageReport) -> Table {
    let head = [
        "settings.gateway.col_key",
        "settings.gateway.col_calls",
        "settings.gateway.col_prompt",
        "settings.gateway.col_completion",
        "settings.gateway.col_cached",
        "settings.gateway.col_written",
        "settings.gateway.col_total",
        "settings.gateway.col_moved_calls",
        "settings.gateway.col_moves",
    ]
    .iter().map(|id| strings::t(id).to_owned()).collect::<Vec<_>>();
    let rows = report
        .buckets
        .iter()
        .map(|b| {
            vec![
                b.key.clone(),
                b.calls.to_string(),
                sum(b.prompt_tokens),
                sum(b.completion_tokens),
                sum(b.cache_read_tokens),
                sum(b.cache_write_tokens),
                sum(b.total_tokens),
                b.moved_calls.to_string(),
                b.moves.to_string(),
            ]
        })
        .collect();
    Table { kind: TableKind::Usage, groups: Vec::new(), head: head.to_vec(), rows }
}

pub fn sum(tokens: Option<i64>) -> String {
    match tokens {
        Some(n) if n >= 0 => strings::big(n as u64),
        Some(n) => n.to_string(),
        None => dash(),
    }
}

pub fn latency(report: &LatencyReport) -> Table {
    let groups = [("settings.gateway.col_route_model", 1), ("settings.gateway.col_calls", 1), ("settings.gateway.group_first_byte", 3), ("settings.gateway.group_whole", 3), ("settings.gateway.group_silence", 1), ("settings.gateway.group_crossed", 1)]
        .map(|(id, span)| Group { name: strings::t(id).to_owned(), span });
    let head = [
        "",
        "",
        "settings.gateway.p50",
        "settings.gateway.p90",
        "settings.gateway.p99",
        "settings.gateway.p50",
        "settings.gateway.p90",
        "settings.gateway.p99",
        "settings.gateway.p99",
        "settings.gateway.col_crossed",
    ]
    .iter().map(|id| if id.is_empty() { String::new() } else { strings::t(id).to_owned() }).collect::<Vec<_>>();
    let rows = report
        .buckets
        .iter()
        .map(|b| {
            vec![
                strings::tf("settings.gateway.route_of", &[("source", &b.source), ("model", &b.model)]),
                b.calls.to_string(),
                figure(b.first_byte_ms.p50),
                figure(b.first_byte_ms.p90),
                figure(b.first_byte_ms.p99),
                figure(b.latency_ms.p50),
                figure(b.latency_ms.p90),
                figure(b.latency_ms.p99),
                figure(b.longest_silence_ms.p99),
                strings::tf("settings.gateway.crossed", &[("calls", &b.crossed_stall.to_string()), ("share", &percent(b.crossed_share))]),
            ]
        })
        .collect();
    Table { kind: TableKind::Latency, groups: groups.to_vec(), head: head.to_vec(), rows }
}

pub fn figure(ms: Option<f64>) -> String {
    match ms {
        Some(ms) => latency_text(ms),
        None => dash(),
    }
}

pub fn latency_text(ms: f64) -> String {
    if !ms.is_finite() || ms < 0.0 {
        return dash();
    }
    let secs = ms / 1000.0;
    if secs < 1.0 {
        strings::tf("settings.gateway.ms", &[("n", &number(ms))])
    } else if secs < 60.0 {
        strings::tf("settings.gateway.s", &[("n", &number(secs))])
    } else if secs < 3600.0 {
        strings::tf("settings.gateway.m", &[("n", &(secs / 60.0).floor().to_string())])
    } else {
        strings::tf("settings.gateway.h", &[("n", &(secs / 3600.0).floor().to_string())])
    }
}

pub fn number(value: f64) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    if rounded.fract() == 0.0 {
        format!("{}", rounded as i64)
    } else {
        let s = format!("{rounded:.3}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

pub fn percent(fraction: f64) -> String {
    if !fraction.is_finite() {
        return dash();
    }
    let p = (fraction * 1000.0).round() / 10.0;
    let n = if p.fract() == 0.0 { format!("{}", p as i64) } else { format!("{p:.1}") };
    strings::tf("settings.gateway.percent", &[("p", &n)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(route: &str, state: &str, marked_until: Option<i64>, last_call: Option<&str>) -> RouteHealth {
        RouteHealth {
            route: route.into(),
            state: state.into(),
            marked_until,
            last_call: last_call.map(|class| RouteEvent { class: class.into(), status: 200, at: 1_797_229_000 }),
        }
    }

    #[test]
    fn the_figures_are_said_in_one_unit_and_a_null_is_a_dash() {
        assert_eq!(latency_text(410.0), "410 ms");
        assert_eq!(latency_text(6.8), "6.8 ms");
        assert_eq!(latency_text(6.98), "6.98 ms");
        assert_eq!(latency_text(2200.0), "2.2 s");
        assert_eq!(latency_text(6000.0), "6 s");
        assert_eq!(latency_text(300_000.0), "5 m");
        assert_eq!(latency_text(3_720_000.0), "1 h");
        assert_eq!(figure(None), "–", "a null percentile is the dash, never a zero");
        assert_eq!(percent(0.167), "16.7%");
        assert_eq!(percent(0.0), "0%");
        assert_eq!(percent(0.5), "50%");
        assert_eq!(sum(None), "–");
        assert_eq!(sum(Some(150)), "150");
        assert_eq!(sum(Some(1_190_000)), "1.19M");
        assert_eq!(number(1.2345), "1.235");
        assert_eq!(number(0.0), "0");
    }

    #[test]
    fn a_mark_says_when_it_ends_and_for_how_long_it_stands() {
        let now = 1_797_230_000 * 1000;
        let until = route("zai-b/glm-5.4", "marked", Some(1_797_230_045), None);
        assert_eq!(until_cell(&until, now), format!("{} · in 45 s", strings::clock_secs(1_797_230_045)));
        assert_eq!(until_cell(&route("zai-a/glm-5.4", "marked", Some(1_797_230_120), None), now), format!("{} · in 2 min", strings::clock_secs(1_797_230_120)));
        assert_eq!(until_cell(&route("zai-c/only-probing", "probing", Some(1_797_229_000), None), now), strings::clock_secs(1_797_229_000), "a lapsed mark names its time alone");
        assert_eq!(until_cell(&route("zai-a/mini", "healthy", None, None), now), "–");
        assert_eq!(last_call_cell(&RouteEvent { class: "succeeded".into(), status: 200, at: 1_797_229_000 }), format!("succeeded · {}", strings::clock_secs(1_797_229_000)));
    }

    #[test]
    fn a_time_is_the_clock_today_and_names_its_day_otherwise() {
        let now = chrono::Local::now().timestamp();
        let today = strings::clock_secs(now);
        assert_eq!(today.len(), 5, "today is the clock alone: {today}");
        assert!(today.contains(':'), "{today}");
        let before = strings::clock_secs(now - 10 * 86_400);
        assert!(before.len() > 5 && before.ends_with(&today[2..]), "another day names its day before the clock: {before}");
        assert_eq!(strings::clock_secs(i64::MAX), i64::MAX.to_string(), "a time out of the calendar is shown as it came");
    }

    #[test]
    fn the_seven_cuts_are_named_as_the_gateway_names_them() {
        assert_eq!(Cut::ALL.map(Cut::name), ["source", "model", "class", "project", "task", "bot", "session"]);
        assert_eq!(Cut::ALL.map(Cut::word), ["Source", "Model", "Class", "Project", "Task", "Bot", "Session"]);
    }

    #[test]
    fn the_reports_read_the_gateway_s_shapes() {
        let health: HealthReport = serde_json::from_str(r#"{"now":1797230000,"sources":[{"source":"zai-a","routes":[{"route":"zai-a/glm-5.4","state":"healthy","marked_until":null,"failures_in_window":0,"last_call":{"class":"succeeded","status":200,"at":1797229000},"last_probe":null}]}]}"#).unwrap();
        assert_eq!(health.routes().count(), 1);
        assert_eq!(health.sources[0].routes[0].last_call.as_ref().map(|c| c.class.as_str()), Some("succeeded"));
        let usage: UsageReport = serde_json::from_str(r#"{"by":"source","since":1,"until":2,"buckets":[{"key":"zai-a","calls":3,"classes":{"succeeded":2},"prompt_tokens":120,"completion_tokens":30,"cache_read_tokens":null,"cache_write_tokens":null,"total_tokens":150,"moved_calls":1,"moves":2}]}"#).unwrap();
        assert_eq!((usage.buckets[0].calls, usage.buckets[0].cache_read_tokens, usage.buckets[0].moves), (3, None, 2));
        let latency: LatencyReport = serde_json::from_str(r#"{"stall_s":300,"since":1,"until":2,"buckets":[{"source":"zai-a","model":"glm-5.4","calls":3,"streamed_calls":2,"crossed_stall":1,"crossed_share":0.333,"first_byte_ms":{"n":2,"p50":410,"p90":2200,"p99":2200,"max":2200},"latency_ms":{"n":3,"p50":1500,"p90":6.8,"p99":6.98,"max":6.98},"longest_silence_ms":{"n":0,"p50":null,"p90":null,"p99":null,"max":null}}]}"#).unwrap();
        assert_eq!(latency.buckets[0].first_byte_ms.p99, Some(2200.0));
        assert_eq!(latency.buckets[0].latency_ms.p99, Some(6.98));
        assert_eq!(latency.buckets[0].longest_silence_ms.p99, None);
        assert_eq!(latency.buckets[0].crossed_share, 0.333);
    }
}
