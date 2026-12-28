//! What the user sees: the panes, the popups and the map.

pub mod band;
pub mod compose;
pub mod feedback_popup;
pub mod home;
pub mod keys;
pub mod login_popup;
pub mod map;
pub(crate) mod markdown;
pub mod menu;
pub mod pane;
pub mod sidebar;
pub mod slash;
pub mod stats;
pub mod stats_box;
pub mod timeline;
pub mod view;

/// How long a loop waits for one more event of those already queued. Not zero:
/// crossterm's `use-dev-tty` reads nothing then.
pub const QUEUED: std::time::Duration = std::time::Duration::from_millis(1);
