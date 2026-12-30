//! The knowledge's words: a document's category, the list's filters, the statuses and the
//! reader.
//!
//! One table per surface (see `mod.rs`), so a ticket that adds knowledge words touches this
//! file alone and lands without colliding with a ticket working on another surface.

/// Every sentence this surface can show, by id.
pub(crate) const TABLE: &[(&str, &str)] = &[
    ("know.cat.constitution", "Constitution"),
    ("know.cat.spec", "Specs"),
    ("know.cat.design", "Design"),
    ("know.cat.contract", "Contracts"),
    ("know.cat.role", "Roles"),
    ("know.cat.note", "Notes"),
    ("know.cat.history", "History"),
    ("know.cat.other", "Other"),
    ("know.filter.all", "All"),
    ("know.filter.specs", "Specs"),
    ("know.filter.design", "Design"),
    ("know.filter.history", "History"),
    ("know.search", "Filter by title, tag or body"),
    ("know.none", "This project has no knowledge yet."),
    ("know.nothing_in_filter", "Nothing matches this filter."),
    ("know.unreadable", "The knowledge list could not be read."),
    ("know.too_old", "This control plane does not list knowledge yet, so sandbar should be upgraded."),
    ("know.keys", "↑ ↓ move · Enter opens"),
    ("know.keys.tree", "↑ ↓ move · → expands · ← folds · Enter opens"),
    ("know.status.final", "Final"),
    ("know.status.draft", "Draft"),
    ("know.status.discussion", "Discussion"),
    ("know.status.retired", "Retired"),
    ("know.status.completed", "Completed"),
    ("know.status.canceled", "Canceled"),
    ("know.updated", "Updated {date}"),
    ("know.task", "Task {id}"),
    ("know.open_task", "Open the task"),
    ("know.body_unreadable", "This document could not be read."),
    ("know.body_loading", "Loading…"),
    ("know.show_again", "Reload"),
];

/// Plural forms for this surface: none yet, so `count` has nothing of this surface to fill.
pub(crate) const PLURALS: &[(&str, &str)] = &[];
