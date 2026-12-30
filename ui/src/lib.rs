//! The sandbar front-end as a library: the window's views (`ui`), the scenario runner
//! (`headless`) and, for the real-event tests, the harness that opens the same window on
//! GPUI's test platform (`harness`, behind the `ui-tests` feature).
//!
//! The platform-independent logic lives in `ui/core`; re-export it under the names the views
//! and the headless scenarios use.
pub use sandbar_ui_core::{api, attach, bot, botlook, composer, context, copy, cost, diff, filetree, gateway, knowledge, live, livehtml, markdown, model, models, names, permission, pictures, previews, projectfile, quit, railgrip, review, scroll, selection, sent, sessionlist, settings, sidebar, state, statusbar, strings, taskactions, tasklist, taskpane, timeline, toolrow, trace, turn, usage, viewer, viewport};
pub mod headless;
pub mod panic_log;
pub mod ui;

/// The real-event harness: GPUI's test platform, the window of the real application, a fake
/// control plane, and input a test can drive (a click, a drag, a wheel, a key).
#[cfg(feature = "ui-tests")]
pub mod harness;
