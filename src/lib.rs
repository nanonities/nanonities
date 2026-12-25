//! nanonities: a tree of short LLM agent sessions, one subject each.

pub mod approve;
pub mod classify;
pub mod clock;
pub mod closing;
pub mod compose;
pub mod config;
pub mod config_file;
pub mod conversation;
pub mod create;
pub mod drive;
pub mod drive_claude;
pub mod drive_pi;
pub mod driver;
pub mod embedding;
pub mod entry;
pub mod feedback;
pub mod flow;
pub mod harness;
pub mod headless;
pub mod held;
pub mod home;
pub mod hooks;
pub mod idle;
pub mod kind;
pub mod lock;
pub mod map;
pub mod mode;
pub mod moves;
pub mod net;
pub mod nitty;
pub mod note;
pub mod notice;
pub mod pane;
pub mod prompt;
pub mod relay;
pub mod run;
pub mod search;
pub mod selected;
pub mod shift;
pub mod sidebar;
pub mod split;
pub mod stats;
pub mod store;
pub mod text;
pub mod thread;
pub mod timeline;
pub mod tmux;
pub mod topics;
pub mod turn;
pub mod usage;
pub mod view;

#[cfg(test)]
#[path = "../tests/common/environment.rs"]
mod environment;
