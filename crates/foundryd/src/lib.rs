//! The Foundry daemon. Each module has one job; `main.rs` is only the command line.

use std::process::ExitCode;

pub mod accounts;
pub mod antigravity;
pub mod api;
pub mod attention;
pub mod base64;
pub mod capacity;
pub mod checks;
pub mod claude_auth;
pub mod cli_install;
pub mod cli_update;
mod cli_version;
pub mod clock;
pub mod codex_auth;
mod codex_models;
pub mod coordinator;
pub mod daemon;
pub mod dashboard;
pub mod digest;
pub mod factory;
pub mod file_stamp;
pub mod gateway;
pub mod git_auth;
mod git_copy;
pub mod github_http;
pub mod github_sign_in;
pub mod grok_auth;
pub mod home;
mod interfaces;
pub mod join;
pub mod lessons;
mod link_walk;
pub mod lister;
pub mod lock;
pub mod machine;
pub mod placement;
pub mod plain_file;
mod private_folder;
pub mod process;
pub mod public_event;
pub mod raise;
pub mod redraw;
pub mod removal;
pub mod review_gate;
pub mod review_personas;
pub mod sandbox;
pub mod schedule;
pub mod scripts;
mod seats;
pub mod secrets;
pub mod service;
pub mod session_keys;
pub mod sessions;
pub mod sign_in_terminal;
pub mod skills;
pub mod status;
pub mod storage;
pub mod store;
pub mod sync;
mod tail;
pub mod tailscale;
pub mod terminals;
#[cfg(test)]
mod test_env;
#[cfg(test)]
mod test_holder;
#[cfg(test)]
mod test_log;
#[cfg(test)]
mod test_peer;
#[cfg(test)]
mod test_ports;
#[cfg(test)]
mod test_temp;
pub mod update;
pub mod usage;
pub mod wall;
#[cfg(test)]
mod web_gate_steps;
#[cfg(test)]
mod web_limits;
#[cfg(test)]
mod web_types;
pub mod workspaces;

/// Says `command` is not built yet and returns exit code 2. A command's stub returns this until
/// the plan task that owns it replaces the stub.
pub fn not_built(command: &str) -> ExitCode {
    eprintln!("foundryd {command}: not built yet");
    ExitCode::from(2)
}
