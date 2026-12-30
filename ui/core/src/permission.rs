//! A session's permission as the front-end speaks of it: the words of the session vocabulary,
//! which one is full access (no sandbox), and the string-table id each word shows as.

/// The permission a session's commands run under (the control plane's vocabulary).
pub const SESSION_PERMISSIONS: &[&str] = &["read-only", "workspace-write", "full-access"];

/// The permission that runs a session's commands without the sandbox, in the host's own
/// environment. The header shows it as a badge in the warning colour, and the first switch
/// to it in a session asks for a confirmation.
pub const FULL_ACCESS: &str = "full-access";

/// Whether the word is one of the session permissions.
pub fn is_permission(word: &str) -> bool {
    SESSION_PERMISSIONS.contains(&word)
}

/// The string-table id of the word a permission shows as (`Full access`, `Workspace write`,
/// `Read only`).
pub fn word_id(permission: &str) -> &'static str {
    match permission {
        FULL_ACCESS => "permission.full-access",
        "read-only" => "permission.read-only",
        _ => "permission.workspace-write",
    }
}

/// The word a permission shows as.
pub fn word(permission: &str) -> &'static str {
    crate::strings::t(word_id(permission))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_session_permission_has_its_word_and_full_access_is_recognised() {
        assert_eq!(word("full-access"), "Full access");
        assert_eq!(word("workspace-write"), "Workspace write");
        assert_eq!(word("read-only"), "Read only");
        assert!(is_permission(FULL_ACCESS) && !is_permission("extended") && !is_permission(""));
    }
}
