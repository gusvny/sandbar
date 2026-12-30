//! The platform-independent part of the sandbar front-end: the typed API client, the plain
//! model types, the state reducers and the string table. Views, GPUI and the window live in
//! the `sandbar-ui` crate; everything here builds and is tested on Linux.

pub mod api;
pub mod attach;
pub mod bot;
pub mod botlook;
pub mod composer;
pub mod context;
pub mod cost;
pub mod copy;
pub mod diff;
pub mod model;
pub mod markdown;
pub mod knowledge;
pub mod live;
pub mod livehtml;
pub mod models;
pub mod names;
pub mod permission;
pub mod pictures;
pub mod previews;
pub mod scroll;
pub mod selection;
pub mod sent;
pub mod settings;
pub mod state;
pub mod toolrow;
pub mod viewport;
pub mod turn;
pub mod usage;
pub mod strings;
pub mod taskactions;
pub mod taskpane;
pub mod tasklist;
pub mod timeline;
pub mod trace;
pub mod filetree;
pub mod gateway;
pub mod projectfile;
pub mod quit;
pub mod review;
pub mod railgrip;
pub mod sessionlist;
pub mod sidebar;
pub mod statusbar;
pub mod viewer;

#[cfg(any(test, feature = "fixtures"))]
pub mod testsupport;
/// The fake control plane the real-event tests of the front-end run against. Built only
/// when the `fixtures` feature is on (the `ui-tests` feature of the ui crate).
#[cfg(feature = "fixtures")]
pub mod fixtures;
