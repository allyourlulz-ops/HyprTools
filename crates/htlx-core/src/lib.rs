//! Shared model for the HTLX suite.
//!
//! Everything the three processes must agree on lives here: where things are on
//! disk ([`paths`]), which utilities exist ([`module`]), how they are configured
//! ([`config`]), and how `htlx`/`htlx-settings` talk to `htlxd` ([`protocol`],
//! [`ipc`]).

pub mod config;
pub mod ipc;
pub mod module;
pub mod paths;
pub mod protocol;
pub mod schedule;
pub mod util;

pub use config::{Config, General, ModuleConfig};
pub use module::{find as find_module, Maturity, ModuleInfo, MODULES};
pub use protocol::{Request, Response};

#[cfg(test)]
mod fuzz_tests;
