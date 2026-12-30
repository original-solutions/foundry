use std::path::PathBuf;
use std::process::Command;

use crate::clock::Clock;
use crate::process::ran;

pub const SANDBOX_REASON: &str =
    "the sandbox cannot start on this machine: it needs bwrap, socat and user namespaces";

pub const LISTING_REASON: &str =
    "the folders a Codex build may read could not be listed on this machine";

pub const CREDENTIALS_REASON: &str = "a build may be able to read a credential on this machine";

#[derive(Clone, Debug)]
pub struct SandboxCheck {
    pub bwrap: PathBuf,
    pub socat: PathBuf,
}

impl SandboxCheck {
    pub fn of_this_machine() -> Option<Self> {
        cfg!(target_os = "linux").then(|| Self {
            bwrap: PathBuf::from("bwrap"),
            socat: PathBuf::from("socat"),
        })
    }

    pub(crate) fn run(&self, clock: &dyn Clock) -> Result<(), String> {
        ran(
            "a user namespace inside bwrap",
            Command::new(&self.bwrap).args([
                "--unshare-user",
                "--unshare-pid",
                "--dev-bind",
                "/",
                "/",
                "--proc",
                "/proc",
                "unshare",
                "-Ur",
                "true",
            ]),
            clock,
        )?;
        ran("socat -V", Command::new(&self.socat).arg("-V"), clock)?;
        Ok(())
    }
}
