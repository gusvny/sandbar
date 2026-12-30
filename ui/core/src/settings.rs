use serde::Deserialize;
use serde_json::{Value, json};

pub const DEFAULT_REOPEN_AT_TOKENS: i64 = 75_000;
pub const LEAST_REOPEN_AT_TOKENS: i64 = 1;
pub const MOST_REOPEN_AT_TOKENS: i64 = 1_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub bot_auto_reopen: bool,
    #[serde(default = "default_reopen_at_tokens")]
    pub bot_reopen_at_tokens: i64,
    #[serde(default)]
    pub auto_approve_merges: bool,
}

fn default_reopen_at_tokens() -> i64 {
    DEFAULT_REOPEN_AT_TOKENS
}

impl Default for Settings {
    fn default() -> Self {
        Settings { bot_auto_reopen: false, bot_reopen_at_tokens: DEFAULT_REOPEN_AT_TOKENS, auto_approve_merges: false }
    }
}

impl Settings {
    pub fn switch_patch(on: bool) -> Value {
        json!({ "bot_auto_reopen": on })
    }

    pub fn threshold_patch(tokens: i64) -> Value {
        json!({ "bot_reopen_at_tokens": tokens })
    }

    pub fn auto_approve_patch(on: bool) -> Value {
        json!({ "auto_approve_merges": on })
    }

    pub fn threshold_text(&self) -> String {
        self.bot_reopen_at_tokens.to_string()
    }

    pub fn auto_approves(&self) -> bool {
        self.auto_approve_merges
    }
}

pub fn threshold_of(text: &str) -> Result<i64, &'static str> {
    match text.trim().parse::<i64>() {
        Ok(n) if (LEAST_REOPEN_AT_TOKENS..=MOST_REOPEN_AT_TOKENS).contains(&n) => Ok(n),
        Ok(_) => Err("settings.bots.reopen_at_range"),
        Err(_) => Err("settings.bots.reopen_at_number"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reopen {
    pub enabled: bool,
}

pub fn reopen(is_bot: bool, ended: bool, busy: bool) -> Option<Reopen> {
    (is_bot && !ended).then_some(Reopen { enabled: !busy })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_what_the_control_plane_serves_before_a_person_changes_them() {
        let served: Settings = serde_json::from_value(json!({"bot_auto_reopen": false, "bot_reopen_at_tokens": 75000, "auto_approve_merges": false})).unwrap();
        assert_eq!(served, Settings::default(), "off, and half the session budget: a merge ticket waits for a person until one turns the setting on");
        assert_eq!(Settings::default().threshold_text(), "75000");
        let older: Settings = serde_json::from_value(json!({})).unwrap();
        assert_eq!(older, Settings::default(), "a body that names no setting is the default");
        let before: Settings = serde_json::from_value(json!({"bot_auto_reopen": false, "bot_reopen_at_tokens": 75000})).unwrap();
        assert_eq!(before, Settings::default(), "a control plane from before the third setting serves none, and it reads as off");
        assert!(!Settings::default().auto_approves(), "off, the window wears no mark");
        assert!(Settings { auto_approve_merges: true, ..Settings::default() }.auto_approves(), "on, the window wears its mark");
    }

    #[test]
    fn the_switch_and_the_field_each_patch_what_they_name() {
        assert_eq!(Settings::switch_patch(true), json!({"bot_auto_reopen": true}));
        assert_eq!(Settings::switch_patch(false), json!({"bot_auto_reopen": false}));
        assert_eq!(Settings::threshold_patch(60_000), json!({"bot_reopen_at_tokens": 60000}));
        assert_eq!(Settings::auto_approve_patch(true), json!({"auto_approve_merges": true}));
        assert_eq!(Settings::auto_approve_patch(false), json!({"auto_approve_merges": false}), "the switch patches only itself");
        assert_eq!(threshold_of("60_000"), Err("settings.bots.reopen_at_number"));
        assert_eq!(threshold_of(" 87,000 "), Err("settings.bots.reopen_at_number"));
        assert_eq!(threshold_of(""), Err("settings.bots.reopen_at_number"));
        assert_eq!(threshold_of("0"), Err("settings.bots.reopen_at_range"));
        assert_eq!(threshold_of("-5"), Err("settings.bots.reopen_at_range"));
        assert_eq!(threshold_of("1000000001"), Err("settings.bots.reopen_at_range"));
        assert_eq!(threshold_of("1"), Ok(1));
        assert_eq!(threshold_of(" 75000 "), Ok(75_000));
        assert_eq!(threshold_of("100000"), Ok(100_000));
    }

    #[test]
    fn reopen_is_offered_on_a_bot_s_open_session_and_enabled_only_while_nothing_runs_in_it() {
        assert_eq!(reopen(true, false, false), Some(Reopen { enabled: true }), "a bot's session at rest");
        assert_eq!(reopen(true, false, true), Some(Reopen { enabled: false }), "the same while a turn runs: offered, disabled");
        assert_eq!(reopen(true, true, false), None, "an ended session is not reopened");
        assert_eq!(reopen(false, false, false), None, "a person's own session is not reopened in this version");
        assert_eq!(reopen(false, true, true), None);
    }
}
