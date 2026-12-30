#![allow(unreachable_pub)]

use crate::store::Store;
use serde_json::{Value, json};

pub const BOT_AUTO_REOPEN: &str = "bot_auto_reopen";
pub const BOT_REOPEN_AT_TOKENS: &str = "bot_reopen_at_tokens";
pub const AUTO_APPROVE_MERGES: &str = "auto_approve_merges";

pub fn setting_keys() -> String {
    format!("{BOT_AUTO_REOPEN}, {BOT_REOPEN_AT_TOKENS} and {AUTO_APPROVE_MERGES}")
}

pub const DEFAULT_REOPEN_AT_TOKENS: i64 = sandbar_agent::budget::SESSION_BUDGET_TOKENS as i64 / 2;
pub const LEAST_REOPEN_AT_TOKENS: i64 = 1;
pub const MOST_REOPEN_AT_TOKENS: i64 = 1_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub bot_auto_reopen: bool,
    pub bot_reopen_at_tokens: i64,
    pub auto_approve_merges: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { bot_auto_reopen: false, bot_reopen_at_tokens: DEFAULT_REOPEN_AT_TOKENS, auto_approve_merges: false }
    }
}

impl Settings {
    pub fn load(store: &Store) -> Settings {
        Settings {
            bot_auto_reopen: store.setting(BOT_AUTO_REOPEN).ok().flatten().is_some_and(|v| v == "true"),
            bot_reopen_at_tokens: store.setting(BOT_REOPEN_AT_TOKENS).ok().flatten().and_then(|v| v.parse::<i64>().ok()).filter(|n| (LEAST_REOPEN_AT_TOKENS..=MOST_REOPEN_AT_TOKENS).contains(n)).unwrap_or(DEFAULT_REOPEN_AT_TOKENS),
            auto_approve_merges: store.setting(AUTO_APPROVE_MERGES).ok().flatten().is_some_and(|v| v == "true"),
        }
    }

    pub async fn load_async(store: &Store) -> Settings {
        store.blocking().run(Self::load).await.unwrap_or_default()
    }

    pub fn view(&self) -> Value {
        json!({ BOT_AUTO_REOPEN: self.bot_auto_reopen, BOT_REOPEN_AT_TOKENS: self.bot_reopen_at_tokens, AUTO_APPROVE_MERGES: self.auto_approve_merges })
    }

    pub fn keep(&self, store: &Store) -> anyhow::Result<()> {
        store.set_setting(BOT_AUTO_REOPEN, if self.bot_auto_reopen { "true" } else { "false" })?;
        store.set_setting(BOT_REOPEN_AT_TOKENS, &self.bot_reopen_at_tokens.to_string())?;
        store.set_setting(AUTO_APPROVE_MERGES, if self.auto_approve_merges { "true" } else { "false" })
    }

    pub fn problem(&self) -> Option<String> {
        if (LEAST_REOPEN_AT_TOKENS..=MOST_REOPEN_AT_TOKENS).contains(&self.bot_reopen_at_tokens) {
            None
        } else {
            Some(format!("{BOT_REOPEN_AT_TOKENS} must be an integer from {LEAST_REOPEN_AT_TOKENS} to {MOST_REOPEN_AT_TOKENS}, not {}", self.bot_reopen_at_tokens))
        }
    }

    pub fn patched(&self, patch: &Value) -> Result<Settings, String> {
        let Some(fields) = patch.as_object() else { return Err(format!("the body must be an object naming {}, not {patch}", setting_keys())) };
        let mut next = Settings { bot_auto_reopen: self.bot_auto_reopen, bot_reopen_at_tokens: self.bot_reopen_at_tokens, auto_approve_merges: self.auto_approve_merges };
        for (key, value) in fields {
            match key.as_str() {
                BOT_AUTO_REOPEN => match value.as_bool() {
                    Some(on) => next.bot_auto_reopen = on,
                    None => return Err(format!("{BOT_AUTO_REOPEN} must be true or false, not {value}")),
                },
                BOT_REOPEN_AT_TOKENS => match value.as_i64() {
                    Some(n) => next.bot_reopen_at_tokens = n,
                    None => return Err(format!("{BOT_REOPEN_AT_TOKENS} must be an integer from {LEAST_REOPEN_AT_TOKENS} to {MOST_REOPEN_AT_TOKENS}, not {value}")),
                },
                AUTO_APPROVE_MERGES => match value.as_bool() {
                    Some(on) => next.auto_approve_merges = on,
                    None => return Err(format!("{AUTO_APPROVE_MERGES} must be true or false, not {value}")),
                },
                other => return Err(format!("unknown setting {other:?}: the settings are {}", setting_keys())),
            }
        }
        match next.problem() {
            Some(problem) => Err(problem),
            None => Ok(next),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        let dir = crate::test_dir("settings");
        std::fs::create_dir_all(&dir).unwrap();
        Store::open(&dir).unwrap()
    }

    #[test]
    fn the_defaults_are_off_and_half_the_session_budget() {
        assert!(!Settings::default().bot_auto_reopen);
        assert!(!Settings::default().auto_approve_merges, "a merge ticket waits for a person until one turns the setting on");
        assert_eq!(Settings::default().bot_reopen_at_tokens, 75_000);
        assert_eq!(Settings::default().bot_reopen_at_tokens * 2, sandbar_agent::budget::SESSION_BUDGET_TOKENS as i64);
        let s = store();
        assert_eq!(Settings::load(&s), Settings::default(), "a fresh store keeps the defaults");
        assert_eq!(s.setting(AUTO_APPROVE_MERGES).unwrap(), None, "and keeps no row for the setting: a store from before it reads as off");
    }

    #[test]
    fn what_is_kept_is_served_again_and_a_broken_row_falls_back_to_its_default() {
        let s = store();
        Settings { bot_auto_reopen: true, bot_reopen_at_tokens: 60_000, auto_approve_merges: true }.keep(&s).unwrap();
        assert_eq!(Settings::load(&s), Settings { bot_auto_reopen: true, bot_reopen_at_tokens: 60_000, auto_approve_merges: true }, "the setting is kept in the store and read again from it");
        s.set_setting(BOT_AUTO_REOPEN, "yes").unwrap();
        s.set_setting(BOT_REOPEN_AT_TOKENS, "many").unwrap();
        s.set_setting(AUTO_APPROVE_MERGES, "on").unwrap();
        assert_eq!(Settings::load(&s), Settings::default(), "a value that does not parse is the default");
        s.set_setting(BOT_REOPEN_AT_TOKENS, "0").unwrap();
        assert_eq!(Settings::load(&s).bot_reopen_at_tokens, DEFAULT_REOPEN_AT_TOKENS, "a threshold out of range is the default");
        assert_eq!(Settings { bot_auto_reopen: true, bot_reopen_at_tokens: 60_000, auto_approve_merges: true }.view(), json!({"bot_auto_reopen": true, "bot_reopen_at_tokens": 60000, "auto_approve_merges": true}), "GET /v1/settings serves the third setting beside the other two");
    }

    #[test]
    fn a_patch_changes_what_it_names_and_refuses_what_it_cannot_hold() {
        let current = Settings::default();
        assert_eq!(current.patched(&json!({"bot_auto_reopen": true})), Ok(Settings { bot_auto_reopen: true, ..Settings::default() }));
        assert_eq!(current.patched(&json!({"bot_reopen_at_tokens": 87_000})), Ok(Settings { bot_reopen_at_tokens: 87_000, ..Settings::default() }));
        assert_eq!(current.patched(&json!({"auto_approve_merges": true})), Ok(Settings { auto_approve_merges: true, ..Settings::default() }), "the setting is kept as a bool, and as nothing else");
        assert_eq!(current.patched(&json!({})), Ok(current), "an empty patch changes nothing");
        for (patch, refuse) in [
            (json!({"bot_auto_reopen": "true"}), "must be true or false"),
            (json!({"bot_auto_reopen": null}), "must be true or false"),
            (json!({"bot_reopen_at_tokens": "75000"}), "must be an integer"),
            (json!({"bot_reopen_at_tokens": 75_000.5}), "must be an integer"),
            (json!({"bot_reopen_at_tokens": 0}), "must be an integer from 1 to"),
            (json!({"bot_reopen_at_tokens": -5}), "must be an integer from 1 to"),
            (json!({"auto_approve_merges": "true"}), "auto_approve_merges must be true or false"),
            (json!({"auto_approve_merges": 1}), "auto_approve_merges must be true or false"),
            (json!({"auto_approve_merges": null}), "auto_approve_merges must be true or false"),
            (json!({"bot_reopen": true}), "unknown setting"),
            (json!(true), "must be an object"),
        ] {
            let refused = current.patched(&patch).expect_err(&format!("{patch} is refused"));
            assert!(refused.contains(refuse), "{patch}: {refused}");
        }
        for refused in [current.patched(&json!({"bot_reopen": true})).unwrap_err(), current.patched(&json!(true)).unwrap_err()] {
            for key in [BOT_AUTO_REOPEN, BOT_REOPEN_AT_TOKENS, AUTO_APPROVE_MERGES] {
                assert!(refused.contains(key), "the refusal names every setting, {key} among them: {refused}");
            }
        }
    }
}
