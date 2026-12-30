use super::*;

pub(crate) fn gate_options_for(timeout_s: u64) -> ActivityOptions {
    let start_to_close = timeout_s.saturating_add(120).max(600);
    ActivityOptions::with_start_to_close_timeout(Duration::from_secs(start_to_close))
        .heartbeat_timeout(Duration::from_secs(crate::types::HEARTBEAT_TIMEOUT_S))
        .retry_policy(RetryPolicy::builder().maximum_attempts(1).build())
        .build()
}

fn gate_options() -> ActivityOptions {
    gate_options_for(crate::types::DEFAULT_VERIFY_TIMEOUT_S)
}

pub(crate) const UNBOUNDED_ACTIVITY_S: u64 = 10 * 365 * 24 * 60 * 60;

pub(crate) fn agent_options_for(timeout_s: Option<u64>) -> ActivityOptions {
    let start_to_close = timeout_s.map(|t| t.saturating_add(120).max(600)).unwrap_or(UNBOUNDED_ACTIVITY_S);
    ActivityOptions::with_start_to_close_timeout(Duration::from_secs(start_to_close))
        .heartbeat_timeout(Duration::from_secs(crate::types::HEARTBEAT_TIMEOUT_S))
        .retry_policy(RetryPolicy::builder().maximum_attempts(1).build())
        .build()
}

pub(crate) fn agent_options() -> ActivityOptions {
    agent_options_for(None)
}

pub(crate) fn review_options_for(timeout_s: Option<u64>) -> ActivityOptions {
    let start_to_close = timeout_s.map(|t| t.saturating_add(120).max(600)).unwrap_or(UNBOUNDED_ACTIVITY_S);
    ActivityOptions::with_start_to_close_timeout(Duration::from_secs(start_to_close))
        .heartbeat_timeout(Duration::from_secs(crate::types::HEARTBEAT_TIMEOUT_S))
        .retry_policy(RetryPolicy::builder().maximum_attempts(1).build())
        .build()
}

pub(crate) fn review_options() -> ActivityOptions {
    review_options_for(None)
}

pub(crate) fn quick_options() -> ActivityOptions {
    ActivityOptions::with_start_to_close_timeout(Duration::from_secs(120))
        .retry_policy(RetryPolicy::builder().maximum_attempts(3).build())
        .build()
}

pub(crate) fn slot_wait_options() -> ActivityOptions {
    ActivityOptions::with_start_to_close_timeout(Duration::from_secs(UNBOUNDED_ACTIVITY_S))
        .heartbeat_timeout(Duration::from_secs(crate::types::HEARTBEAT_TIMEOUT_S))
        .retry_policy(
            RetryPolicy::builder()
                .initial_interval(Duration::from_secs(1))
                .maximum_interval(Duration::from_secs(30))
                .non_retryable_error_types([crate::activities::slot_wait::SLOT_WAIT_REFUSED])
                .build(),
        )
        .build()
}

pub(crate) fn land_options() -> ActivityOptions {
    ActivityOptions::with_start_to_close_timeout(Duration::from_secs(120))
        .retry_policy(
            RetryPolicy::builder()
                .maximum_attempts(3)
                .non_retryable_error_types([crate::activities::LAND_REFUSED])
                .build(),
        )
        .build()
}

pub(crate) fn land_only_options() -> ActivityOptions {
    let wait = crate::activities::land_only::TURN_WAIT_LIMIT_S;
    ActivityOptions::with_start_to_close_timeout(Duration::from_secs(wait.saturating_add(120)))
        .retry_policy(RetryPolicy::builder().maximum_attempts(3).build())
        .build()
}

pub(crate) fn close_options() -> ActivityOptions {
    ActivityOptions::with_start_to_close_timeout(Duration::from_secs(120))
        .retry_policy(RetryPolicy::builder().maximum_attempts(1).build())
        .cancellation_type(temporalio_sdk::ActivityCancellationType::WaitCancellationCompleted)
        .build()
}

pub const ACTIVITY_POLICIES: &[(&str, fn() -> ActivityOptions)] = &[
    ("run_agent", agent_options),
    ("review", review_options),
    ("preserve_wip", quick_options),
    ("round_interrupted", quick_options),
    ("round_slot", quick_options),
    ("round_slot_wait", slot_wait_options),
    ("slot_queue", quick_options),
    ("slot_release", quick_options),
    ("verify", gate_options),
    ("measured", quick_options),
    ("rebase", quick_options),
    ("rebase_conflict", quick_options),
    ("land", land_options),
    ("close (completed or canceled)", quick_options),
    ("close (after a cancellation)", close_options),
    ("approval_required", quick_options),
    ("approval_decided", quick_options),
    ("bot_signing", quick_options),
    ("land_only", land_only_options),
    ("merge_fix", quick_options),
    ("merge_fix_state", quick_options),
    ("merge_ticket_wait", quick_options),
    ("merge_auto_approve", quick_options),
];
