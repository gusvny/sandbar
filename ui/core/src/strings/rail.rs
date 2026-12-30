//! The rail's words: the tasks list and the files list, a file's text when it cannot be
//! shown, and how an age reads on a task row.
//!
//! One table per surface (see `mod.rs`), so a ticket that adds rail words touches this file
//! alone and lands without colliding with a ticket working on another surface.

/// Every sentence this surface can show, by id.
pub(crate) const TABLE: &[(&str, &str)] = &[
    // rail
    ("rail.tasks", "Tasks"),
    ("rail.files", "Files"),
    ("rail.in_progress", "In progress"),
    ("rail.queued", "Queued"),
    ("rail.waiting", "Waiting for you"),
    ("rail.done", "Done"),
    ("rail.today", "Today"),
    ("rail.yesterday", "Yesterday"),
    ("rail.earlier", "Earlier"),
    ("rail.show_more", "Show more"),
    ("rail.folded", "×{n}"),
    ("rail.oldest", "oldest {t}"),
    ("rail.detail", "{id} · {what} · this turn {time}"),
    ("rail.detail_plain", "{id} · {what}"),
    ("rail.queue_place", "{place} in line"),
    ("rail.queue_holding", "{running} running, at most {max}"),
    ("rail.queue_since", "queued since {time}"),
    ("rail.wait.stopped", "stopped"),
    ("rail.wait.merge", "merge"),
    ("rail.wait.answer", "answer"),
    ("rail.no_tasks", "No tasks yet."),
    ("rail.repos", "main checkouts"),
    ("rail.project_root", "Project root"),
    ("rail.binary", "Binary file, not shown"),
    ("rail.too_large", "This file is too large to show."),
    ("rail.unreadable", "This file could not be read."),
    ("rail.folder_unreadable", "This folder could not be listed."),
    ("file.preview_too_large", "No preview: {size} is above the {cap} limit."),
    ("rail.loading", "Loading…"),
    ("file.reload", "Show again"),
    ("file.project_root", "Project root"),
    ("file.close", "Close"),
    ("file.reset_view", "Reset view"),
    ("file.wireframe", "Wireframe"),
    ("file.solid", "Solid"),
    ("file.page", "{n} / {of}"),
    ("file.not_shown", "This file could not be displayed."),
    ("file.kind.svg", "SVG image"),
    ("file.kind.3mf", "3D model (3MF)"),
    ("file.kind.stl", "3D model (STL)"),
    ("file.kind.obj", "3D model (OBJ)"),
    ("file.kind.glb", "3D model (glTF binary)"),
    ("file.kind.gltf", "3D model (glTF)"),
    ("file.kind.pdf", "PDF document"),
    ("file.kind.docx", "Word document"),
    ("file.kind.xlsx", "Excel workbook"),
    ("file.kind.pptx", "PowerPoint presentation"),
    ("file.kind.csv", "CSV table"),
    ("file.kind.markdown", "Markdown document"),
    ("rail.changed_only", "Changed only"),
    ("rail.tasks_keys", "↑ ↓ move · Enter opens"),
    ("rail.files_keys", "↑ ↓ move · → expands · ← folds · Enter opens"),
    ("rail.grip", "Drag to resize · Double-click resets"),

    ("file.open", "Open"),
    ("file.open_external", "Open externally"),
    ("file.reveal", "Reveal in Finder"),
    ("file.copy_path", "Copy path"),
    ("file.save_as", "Save as…"),
    ("file.save_title", "Save a copy"),
    ("file.saved", "Saved a copy to {path}."),
    ("file.not_saved", "The copy could not be saved to {path}: {error}"),
    ("file.no_viewer", "This kind of file has no viewer here yet. Open it in its own application."),
    ("file.picture_close", "Close"),
    ("file.picture_failed", "This picture could not be shown."),
    ("file.picture_open", "Open the picture"),

    // the Knowledge segment of the rail and the reader tab
    ("rail.knowledge", "Knowledge"),

    // relative time on a task row
    ("time.just_now", "just now"),
    ("time.min_ago", "{n} min ago"),
    ("time.h_ago", "{n} h ago"),
    ("time.d_ago", "{n} d ago"),
];

pub(crate) const PLURALS: &[(&str, &str)] = &[("file.text_cut", "… ({n} more {noun})"), ("file.rows_shown", "first {n} {noun} of {of}")];
