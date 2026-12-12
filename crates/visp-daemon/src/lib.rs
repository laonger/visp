//! visp-daemon library crate.
//!
//! Library target that makes the crate's public API available to
//! integration tests and potential downstream users.  Re-exports the
//! config module.
//!
//! The daemon binary (`main.rs`) is a separate target.

pub mod bus;
pub mod compaction_trigger;
pub mod compactor;
pub mod config;
pub mod hook_map;
pub mod hook_runtime;
pub mod in_turn_compactor;
pub mod prompt_snapshot;
pub mod pruning_assembly;
pub mod reload;
pub mod turn_start_hook;
pub mod watch;

#[cfg(test)]
mod compaction_integration_tests;
#[cfg(test)]
mod in_turn_wiring_tests;
