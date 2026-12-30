//! The sidebar's words: the session list, and a session's rename, delete and end.
//!
//! One table per surface (see `mod.rs`), so a ticket that adds sessions words touches this
//! file alone and lands without colliding with a ticket working on another surface.

/// Every sentence this surface can show, by id.
pub(crate) const TABLE: &[(&str, &str)] = &[
    ("session.untitled", "Untitled session"),
    ("session.none", "No session"),
    ("session.rename", "Rename"),
    ("session.name_needed", "Give the session a name, or press Esc to cancel."),
    ("session.name_hint", "Enter saves · Esc cancels"),
    ("session.name_taken", "That name is already in use."),
    ("session.delete", "Delete"),
    ("session.ended_rename", "This session has ended, so it cannot be renamed."),
    ("session.ended_refusal", "The server refused that: this session has ended, so it cannot be renamed."),
    ("session.deleted", "Session deleted. Its messages and files are gone for good."),
    ("session.reopened", "Session reopened. The new one that continues it is open."),
    ("sidebar.grip", "Drag to resize · Double-click resets"),
    ("sidebar.new_session", "New session"),
    ("sidebar.need_project", "Choose a project first."),
    ("sidebar.no_sessions", "No sessions yet."),
    ("session.end_title", "End this session?"),
    ("session.end_why", "The conversation stays readable. The agent stops and the session's token is withdrawn."),
    ("session.end_confirm", "End"),
    ("session.delete_title", "Delete this session?"),
    ("session.delete_why", "The conversation, its messages and its files are removed for good, in every window. A task it opened stays."),
    ("session.delete_confirm", "Delete"),
    ("session.full_access_title", "Give this session full access?"),
    ("session.full_access_why", "Commands run without the sandbox: they can touch any file on this Mac. The change applies from the next turn."),
    ("session.full_access_confirm", "Full access"),
];

/// Plural forms for this surface: none yet, so `count` has nothing of this surface to fill.
pub(crate) const PLURALS: &[(&str, &str)] = &[];
