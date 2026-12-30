//! The shell's own words, and the words more than one surface draws: the tab strip and the
//! centre, the health banner, the status bar, the notices, the copy control, the chips and a
//! relative age, and the sheets that add or remove a project (the first run among them).
//!
//! One table per surface (see `mod.rs`), so a ticket that adds shell words touches this file
//! alone and lands without colliding with a ticket working on another surface.

/// Every sentence this surface can show, by id.
pub(crate) const TABLE: &[(&str, &str)] = &[
    // heading
    ("app.name", "sandbar"),
    ("app.quit", "Quit sandbar"),
    ("quit.title", "Quit sandbar?"),
    ("quit.why", "Quitting stops the worker and control plane, the gateway and the temporal server. Anything running is interrupted, and it resumes at the next launch."),
    ("quit.confirm", "Quit"),
    ("quit.in_flight_tasks", "Still running: {tasks}: {names}"),
    ("quit.in_flight_sessions", "Still running: {sessions}: {names}"),
    ("quit.in_flight_both", "Still running: {tasks}: {task_names} · {sessions}: {session_names}"),
    ("quit.task", "{title} · {id}"),
    ("quit.more", "and {n} more"),
    ("tab.more", "More"),
    ("tab.add", "Add a project"),
    ("tab.menu.project_file", "Project file"),
    ("tab.menu.repositories", "Repositories"),
    ("tab.menu.repositories_none", "No repositories"),
    ("tab.menu.remove_project", "Remove project…"),
    ("tab.badge.needs_you", "Waiting for your decision"),

    ("start.title", "Starting sandbar…"),
    ("start.failed", "sandbar up failed (exit {code})"),
    ("start.not_started", "sandbar up could not start."),
    ("start.unanswered", "sandbar up finished, but sandbar is not answering right now."),
    ("start.retry", "Retry"),

    // health
    ("health.unreachable", "sandbar is not answering right now, so nothing will update."),
    ("health.degraded", "Part of sandbar is not answering right now, so tasks may not run."),
    ("health.try_again", "Try again"),
    ("health.details", "Details"),
    ("health.hide_details", "Hide details"),
    ("health.fix", "Run sandbar up, or check that sandbar is running."),

    // centre
    ("centre.close_tab", "Close tab"),
    ("centre.empty", "Nothing is open here yet."),
    ("copy.copy", "Copy"),
    ("copy.copied", "Copied"),
    ("copy.markdown", "Copy as Markdown"),

    // the status bar at the foot of the rail
    ("status.idle", "Idle"),
    ("status.session", "Chat is working"),
    ("status.working", "Working on {n} {noun}"),
    ("status.need_you", "{n} need you"),
    ("status.need_you_running", "{n} need you · {m} running"),
    ("status.need_you_session", "{n} need you · chat working"),
    ("status.need_you_running_session", "{n} need you · {m} running · chat working"),
    ("status.working_session", "Working on {n} {noun} · chat working"),
    ("status.version_build", "{build} · {version}"),
    ("status.unknown_version", "version unknown"),

    // chips
    ("chip.done", "Done"),
    ("chip.waiting", "Waiting for you"),
    ("chip.working", "Working"),
    ("chip.queued", "Queued"),
    ("chip.stopped", "Stopped"),

    // notices
    ("notice.refused", "sandbar refused that."),
    ("notice.failed", "That did not work."),
    ("notice.dismiss", "Dismiss"),
    ("notice.projects_too_old", "This control plane is too old to list projects, so sandbar should be upgraded."),

    // first run and the add project sheet
    ("add.title", "Add a project"),
    ("add.path", "Folder"),
    ("add.choose", "Choose a folder…"),
    ("add.confirm", "Add project"),
    ("add.hint", "The folder that holds sandbar.project."),
    ("add.refused", "sandbar could not add that folder"),
    ("add.no_repository", "That folder has no git repository, so there is nothing sandbar can work on yet. Put at least one repository in it, then try again."),
    ("add.missing_title", "No sandbar.project in that folder."),
    ("add.missing_why", "sandbar can write a minimal one: the folder's name, one repository per git subdirectory, and a developer role."),
    ("add.create", "Create one here"),
    ("add.create_confirm_title", "This will be written"),
    ("add.create_where", "Into the first repository, linked from the folder: {file}"),
    ("add.create_confirm", "Create and add project"),
    ("add.back", "Back"),
    ("add.no_commits", "{repo} has no commit yet and is left out."),

    // the remove project confirmation
    ("remove.title", "Remove project?"),
    ("remove.why", "This removes the project from sandbar. The folders and their files stay on disk."),
    ("remove.project", "Project: {project}"),
    ("remove.open_tasks", "Open tasks: {tasks}"),
    ("remove.no_open_tasks", "This project has no open tasks."),
    ("remove.force", "also close its open tasks without history"),
    ("remove.confirm", "Remove project"),
    ("first.title", "sandbar works on one project at a time."),
    ("first.what", "A project is a folder with the project's repositories and a file named sandbar.project (or a link to one)."),
    ("first.hint", "Choose the folder to start."),
    ("first.existing", "Pick a project above to continue."),
];

/// This surface's plural forms: `count` picks the noun and fills `{n}` and `{noun}`.
pub(crate) const PLURALS: &[(&str, &str)] = &[
    ("n.files_changed", "{n} {noun} changed"),
    ("n.rounds", "{n} {noun}"),
    ("n.repositories", "{n} {noun}"),
    ("n.files", "{n} {noun}"),
    ("n.tasks", "{n} {noun}"),
    ("n.sessions", "{n} {noun}"),
    ("n.steps", "{n} {noun}"),
    ("n.questions", "{n} {noun}"),
    ("n.matches", "{n} {noun}"),
];
