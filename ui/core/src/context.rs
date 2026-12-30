//! How much of the model's context window the conversation occupies: the percentage, the
//! colour band it falls in, and the words the chat header shows ("ctx 12% · 120k of 1M").
//! The numbers come from `GET /v1/sessions/{id}` `context`: the conversation's tokens (the
//! last model call's input plus what its history summary covers) and the model's context
//! window. The band turns amber above 70% and red above 90%.
//!
//! Pure functions, no window and no socket: the view draws what these return and the tests
//! cover the arithmetic.

use serde::Deserialize;

/// The session view's `context` object.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct Context {
    /// The conversation's tokens: the last model call's input (prompt tokens including the
    /// cached ones) plus the tokens its history summary covers. The whole conversation, not
    /// only the windowed request the last call carried (261204-iS1F).
    #[serde(default)]
    pub used_tokens: u64,
    /// The model's context window (1,000,000 today).
    #[serde(default)]
    pub window_tokens: u64,
    /// The model calls the conversation has made so far.
    #[serde(default)]
    pub turns: u64,
    /// How many tokens of the conversation fell out of the session's history window and are
    /// covered by its summary: the model no longer reads them (261204-iS1F).
    #[serde(default)]
    pub summarised_tokens: u64,
}

/// The colour band the header's context line uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    /// Up to 70%: the ordinary text colour.
    Calm,
    /// Above 70%: amber.
    Amber,
    /// Above 90%: red.
    Red,
}

/// The share of the window the conversation occupies, in whole percent, 0 to 100. A window
/// of zero (the server has not said) reads zero rather than dividing by zero; a conversation
/// larger than the window still reads 100.
pub fn percent(used_tokens: u64, window_tokens: u64) -> u32 {
    if window_tokens == 0 {
        return 0;
    }
    let pct = (used_tokens as f64 / window_tokens as f64 * 100.0).round();
    pct.clamp(0.0, 100.0) as u32
}

/// The band a percentage falls in: amber strictly above 70, red strictly above 90.
pub fn band(percent: u32) -> Band {
    if percent > 90 {
        Band::Red
    } else if percent > 70 {
        Band::Amber
    } else {
        Band::Calm
    }
}

/// A token count in the header's short form: 999, 1.2k, 120k, 1M, 1.5M.
pub fn compact(tokens: u64) -> String {
    let short = |value: f64, suffix: &str| {
        let text = if value >= 100.0 {
            format!("{value:.0}")
        } else {
            let one = format!("{value:.1}");
            one.trim_end_matches(".0").to_owned()
        };
        format!("{text}{suffix}")
    };
    if tokens < 1_000 {
        tokens.to_string()
    } else if tokens < 999_500 {
        // 999,999 rounds up to "1M" rather than printing "1000k".
        short(tokens as f64 / 1_000.0, "k")
    } else if tokens < 999_500_000 {
        short(tokens as f64 / 1_000_000.0, "M")
    } else {
        short(tokens as f64 / 1_000_000_000.0, "B")
    }
}

impl Context {
    /// True when the server has said enough to show anything.
    pub fn known(&self) -> bool {
        self.window_tokens > 0 && self.used_tokens > 0
    }

    /// The percentage of the window in use.
    pub fn percent(&self) -> u32 {
        percent(self.used_tokens, self.window_tokens)
    }

    /// The colour band for the percentage.
    pub fn band(&self) -> Band {
        band(self.percent())
    }

    /// The header's words: "ctx 12% · 120k of 1M", and — once the model's history is windowed
    /// — "· 254k summarised".
    pub fn words(&self) -> String {
        let mut words = format!("ctx {}% · {} of {}", self.percent(), compact(self.used_tokens), compact(self.window_tokens));
        if self.summarised_tokens > 0 {
            words.push_str(&format!(" · {} summarised", compact(self.summarised_tokens)));
        }
        words
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(used: u64, window: u64) -> Context {
        Context { used_tokens: used, window_tokens: window, turns: 3, summarised_tokens: 0 }
    }

    #[test]
    fn the_percentage_is_the_share_of_the_window_and_never_over_a_hundred() {
        assert_eq!(percent(120_000, 1_000_000), 12);
        assert_eq!(percent(0, 1_000_000), 0);
        assert_eq!(percent(1_000_000, 1_000_000), 100);
        assert_eq!(percent(1_500_000, 1_000_000), 100, "past the window still reads 100");
        assert_eq!(percent(5_000, 0), 0, "an unknown window reads zero rather than dividing by zero");
        assert_eq!(percent(704, 1_000), 70, "70.4 rounds to 70");
        assert_eq!(percent(706, 1_000), 71);
    }

    #[test]
    fn the_band_turns_amber_above_seventy_and_red_above_ninety() {
        assert_eq!(band(0), Band::Calm);
        assert_eq!(band(70), Band::Calm, "70 is still calm: the band starts above it");
        assert_eq!(band(71), Band::Amber);
        assert_eq!(band(90), Band::Amber, "90 is still amber: red starts above it");
        assert_eq!(band(91), Band::Red);
        assert_eq!(band(100), Band::Red);
        assert_eq!(ctx(705_000, 1_000_000).band(), Band::Amber);
        assert_eq!(ctx(910_000, 1_000_000).band(), Band::Red);
    }

    #[test]
    fn the_header_says_the_percentage_and_the_short_token_counts() {
        assert_eq!(ctx(120_000, 1_000_000).words(), "ctx 12% · 120k of 1M");
        assert_eq!(ctx(1_000, 1_000_000).words(), "ctx 0% · 1k of 1M");
        assert_eq!(ctx(12_345, 200_000).words(), "ctx 6% · 12.3k of 200k");
        assert_eq!(ctx(1_500_000, 2_000_000).words(), "ctx 75% · 1.5M of 2M");
    }

    #[test]
    fn token_counts_are_short_and_readable() {
        assert_eq!(compact(0), "0");
        assert_eq!(compact(999), "999");
        assert_eq!(compact(1_000), "1k");
        assert_eq!(compact(1_200), "1.2k");
        assert_eq!(compact(120_000), "120k");
        assert_eq!(compact(999_999), "1M", "999.999k rounds to 1M");
        assert_eq!(compact(1_000_000), "1M");
        assert_eq!(compact(1_050_000), "1.1M");
        assert_eq!(compact(2_000_000), "2M");
    }

    #[test]
    fn a_context_is_known_only_when_there_is_a_window_and_use() {
        assert!(ctx(1, 1_000_000).known());
        assert!(!ctx(0, 1_000_000).known());
        assert!(!ctx(1, 0).known(), "a session whose server said nothing shows no line");
        assert!(!Context::default().known());
    }

    #[test]
    fn the_header_says_how_much_of_the_conversation_was_summarised() {
        let windowed = Context { used_tokens: 404_000, window_tokens: 1_000_000, turns: 12, summarised_tokens: 254_000 };
        assert_eq!(windowed.words(), "ctx 40% · 404k of 1M · 254k summarised");
        assert_eq!(ctx(404_000, 1_000_000).words(), "ctx 40% · 404k of 1M", "nothing summarised, nothing said");
        let c: Context = serde_json::from_value(serde_json::json!({
            "used_tokens": 404_000, "window_tokens": 1_000_000, "turns": 12, "summarised_tokens": 254_000
        })).unwrap();
        assert_eq!(c.summarised_tokens, 254_000);
    }

    #[test]
    fn the_session_view_s_context_object_deserializes_and_ignores_extra_fields() {
        let c: Context = serde_json::from_value(serde_json::json!({
            "used_tokens": 120_000, "window_tokens": 1_000_000, "turns": 4, "note": "later"
        })).unwrap();
        assert_eq!(c, Context { used_tokens: 120_000, window_tokens: 1_000_000, turns: 4, summarised_tokens: 0 });
        let missing: Context = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(missing, Context::default());
    }
}
