//! The Foundry daemon. Each module has one job; `main.rs` is only the command line.

use std::process::ExitCode;

pub mod api;
pub mod attention;
pub mod base64;
pub mod clock;
pub mod coordinator;
pub mod daemon;
pub mod dashboard;
pub mod factory;
pub mod gateway;
pub mod git_auth;
pub mod home;
pub mod join;
pub mod lister;
pub mod machine;
pub mod placement;
pub mod process;
pub mod schedule;
pub mod secrets;
pub mod service;
pub mod sessions;
pub mod skills;
pub mod status;
pub mod store;
pub mod sync;
pub mod tailscale;
pub mod terminals;
#[cfg(test)]
mod test_env;
#[cfg(test)]
mod test_log;
pub mod update;
pub mod usage;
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

#[cfg(all(test, not(debug_assertions)))]
mod red_check_canary {
    #[test]
    fn fails_in_release_cfg_only() {
        panic!("the red-check canary for #424: deliberately red in release-cfg");
    }
}
