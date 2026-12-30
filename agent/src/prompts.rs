//! The default role prompts: the text sandbar gives a developer, a reviewer or an assistant
//! when the project file names no `prompt` file for the role.
//!
//! The prompts moved here with the agent runtime, because they are what a round hands the
//! model. The project file's role table is validated in the control plane
//! (`control::roles::validate_roles`), which owns the project file; it asks this module for
//! the default text of a known role id and refuses any other id without a prompt file.
#![allow(unreachable_pub)]

/// The developer round's prompt: the role a quickdev task runs as.
pub const DEFAULT_DEVELOPER_PROMPT: &str = include_str!("../roles/default/developer.md");
/// The reviewer round's prompt.
pub const DEFAULT_REVIEWER_PROMPT: &str = include_str!("../roles/default/reviewer.md");
/// The assistant session's prompt.
pub const DEFAULT_ASSISTANT_PROMPT: &str = include_str!("../roles/default/assistant.md");
pub const DEFAULT_BOT_PROMPT: &str = include_str!("../roles/default/bot.md");

/// The default prompt shipped for a role id, if sandbar has one.
pub fn default_prompt(role_id: &str) -> Option<&'static str> {
    match role_id {
        "developer" => Some(DEFAULT_DEVELOPER_PROMPT),
        "reviewer" => Some(DEFAULT_REVIEWER_PROMPT),
        "assistant" => Some(DEFAULT_ASSISTANT_PROMPT),
        "bot" => Some(DEFAULT_BOT_PROMPT),
        _ => None,
    }
}
