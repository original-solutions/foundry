use std::process::Command;

use foundry_proto::ids::TerminalId;
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;

pub(crate) fn holder_of(terminal: TerminalId) -> Pid {
    let out = Command::new("pgrep")
        .args(["-f", &format!("{terminal}.sock")])
        .output()
        .unwrap();
    let pids: Vec<i32> = String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .map(|pid| pid.parse().unwrap())
        .collect();
    assert_eq!(pids.len(), 1, "one holder serves {terminal}: {pids:?}");
    Pid::from_raw(pids[0])
}

pub(crate) struct HolderStopped(Pid);

impl HolderStopped {
    pub(crate) fn of(terminal: TerminalId) -> HolderStopped {
        let pid = holder_of(terminal);
        kill(pid, Signal::SIGSTOP).unwrap();
        HolderStopped(pid)
    }
}

impl Drop for HolderStopped {
    fn drop(&mut self) {
        let _ = kill(self.0, Signal::SIGCONT);
    }
}
