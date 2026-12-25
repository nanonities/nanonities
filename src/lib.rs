//! nanonities: a tree of short LLM agent sessions, one subject each.
//!
//! The layers, from the inside out: `domain`, `store`, `harness`, `app`, `ui`,
//! and the binary in `cli/`. Each uses only itself and the ones before it
//! (`tests/layers.rs`).

pub mod app;
pub mod domain;
pub mod harness;
pub mod store;
pub mod ui;

#[cfg(test)]
#[path = "../tests/common/environment.rs"]
mod environment;
