//! The bot's words: the sheet that makes one, the button that opens it, a bot's row in the
//! sidebar, the mark its task carries wherever it is named, the menu that hands a task to it
//! or takes one back, and how two bots' open tasks merge into one.
//!
//! One table per surface (see `mod.rs`), so a ticket that adds bot words touches this file
//! alone and lands without colliding with a ticket working on another surface.

/// Every sentence this surface can show, by id.
pub(crate) const TABLE: &[(&str, &str)] = &[
    // the sheet that makes one: its title, the form's labels, and what the form refuses
    ("bot.new_title", "New bot"),
    ("bot.new_hint", "The bot starts on its own branch, bot/<name>, and owns the tasks it opens."),
    ("bot.create", "Create bot"),
    ("bot.role", "Role"),
    ("bot.role_hint", "A bot is created with the bot role."),
    ("bot.role_source_builtin", "The built-in bot role."),
    ("bot.role_source_project", "Declared by {file}."),
    ("bot.model", "Model"),
    ("bot.no_models", "No model could be read from the gateway; the role's own model is used."),
    ("bot.goal", "Goal"),
    ("bot.goal_hint", "One line: what this bot is pushing toward."),
    ("bot.goal_heading", "Goal"),
    ("bot.delivery_mode", "Delivery mode"),
    ("bot.reopen", "Reopen"),
    ("bot.reopening", "Reopening…"),
    ("bot.clear_goal", "Clear goal"),
    ("bot.name", "Name"),
    ("bot.name_hint", "Its branch is bot/<name>, and the name must be unique in this project."),
    ("bot.name.empty", "A bot needs a name."),
    ("bot.name.host", "“host” is a person's name, so it cannot be a bot's."),
    ("bot.name.shape", "A bot is named for its branch, bot/<name>: no spaces or ~ ^ : ? * [ \\ , and no dot at either end."),
    ("bot.role_needed", "Choose one of the project's roles."),

    // the button that opens it, in the sidebar
    ("bot.new", "New bot"),

    // a bot's row: what it is pushing toward (when it has a goal), its branch, and how it stands.
    // A bot without a goal draws the branch alone, with no separator and no placeholder word.
    ("bot.header", "{goal} · {branch}"),
    ("bot.header_goal_landings", "{goal} · {branch} · {n} landings"),
    ("bot.header_branch", "{branch}"),
    ("bot.header_branch_ahead", "{branch} +{n}"),
    ("bot.header_branch_landings", "{branch} · {n} landings"),
    ("bot.wake.none", "this bot only runs when a person talks to it"),
    ("bot.wake.heading", "Wakes"),
    ("bot.wake.group.time", "Time"),
    ("bot.wake.group.task", "Task"),
    ("bot.wake.group.message", "Message"),
    ("bot.wake.group.other", "Other"),
    ("bot.wake.line", "{condition} · {when}"),
    ("bot.wake.line_inactive", "{condition} · {when} · not active"),
    ("bot.wake.due", "due now"),
    ("bot.wake.next", "next {time}"),
    ("bot.wake.last", "last {time}"),
    ("bot.wake.never", "not fired yet"),
    ("bot.wake.unknown_condition", "no condition given"),
    ("bot.wake.every_second", "every second"),
    ("bot.wake.every_seconds", "every {n} seconds"),
    ("bot.wake.every_minute", "every minute"),
    ("bot.wake.every_minutes", "every {n} minutes"),
    ("bot.wake.every_hour", "every hour"),
    ("bot.wake.every_hours", "every {n} hours"),
    ("bot.wake.every_day", "every day"),
    ("bot.wake.every_days", "every {n} days"),
    ("bot.wake.round", "woken by {kind} · {condition}"),
    ("bot.wake.round_fires", "woken by {kind} · {condition} · {n} fires"),
    ("bot.status.working", "working"),
    ("bot.status.idle", "idle"),
    ("bot.status.ended", "ended"),
    ("bot.status.reopened", "reopened"),
    ("bot.no_bots", "This project has no bots yet."),
    ("bot.row.running", "{n} running"),
    ("bot.row.queued", "{n} queued"),
    ("bot.queue.head", "{n} waiting for a slot"),

    // the mark a bot's task carries wherever it is named, and the hand-over menu
    ("bot.mark_name", "{name}"),
    ("bot.rail_prefix", "{name} · "),
    ("bot.hand_to", "Hand to bot…"),
    ("bot.take_back", "Take back"),
    ("bot.owner_unsupported", "This control plane cannot hand a task to a bot yet."),
    ("bot.took_task", "{name} took this task, {time}"),
    ("bot.took_back", "{name} took this task back, {time}"),
    ("bot.gave_back", "{name} gave this task back, {time}"),
    ("bot.a_person", "A person"),
    ("bot.just_now", "just now"),

    ("bot.work.repo", "{repo}  ↑{ahead}"),
    ("bot.work.repo_behind", "{repo}  ↑{ahead}  behind {behind}"),
    ("bot.work.task", "{title} · {id}"),
    ("bot.work.task_red", "{title} · {id}  ⚠"),
    ("bot.work.no_tasks", "nothing ahead of main"),
    ("bot.work.no_named_task", "{n} ahead on the branch, no task named"),
    ("bot.work.uncommitted", "{n} uncommitted"),
    ("bot.work.uncommitted_task", "{n} uncommitted in {task}"),
    ("bot.work.as_of", "as of {time}"),

    // two bots' open tasks merging into one
    ("bot.merge_into", "{n} commits into {target}"),
    ("bot.merge_into_one", "1 commit into {target}"),
    ("bot.merge_into_repos", "{n} commits into {target} ({repos})"),
    ("bot.merge_repo", "{repo} {n}"),
];

pub(crate) const PLURALS: &[(&str, &str)] = &[("bot.wake.summary", "{n} {noun}")];
