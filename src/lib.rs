//! Local web interface to watch a Haldir fleet.

use std::io::Write as _;

pub mod actions;
pub mod api;
mod assets;
pub mod browser;
pub mod config;
pub mod kernel;
pub mod keys;
pub mod letters;
pub mod lookup;
pub mod model;
pub mod nodes;
pub mod parse;
pub mod query;
pub mod session;
pub mod setup;
pub mod source;
pub mod state;
pub mod trapped;
pub mod watch;

/// For whoever started the program. Unlike `println!` it does not end it when nobody listens any
/// more or the disk is full.
pub fn say(text: &str) {
    let _ = writeln!(std::io::stdout(), "{text}");
}

pub fn complain(text: &str) {
    let _ = writeln!(std::io::stderr(), "haldir-dashboard: {text}");
}
