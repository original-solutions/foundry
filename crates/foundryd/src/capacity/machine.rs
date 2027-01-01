use std::io;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use nix::libc;

const STAND_IN: &str = "FOUNDRY_HOLD_MACHINE";
const STAND_IN_SCORE: &str = "FOUNDRY_HOLD_SCORE";
const SCORE: &str = "/proc/self/oom_score_adj";
const KB: u64 = 1024;

pub(crate) trait Machine {
    fn total(&self) -> io::Result<u64>;
    fn available(&self) -> io::Result<u64>;
    fn used(&self, compiler: u32) -> u64;
    fn can_raise(&self) -> bool;
    fn raise(&self, compiler: &mut Command);
}

pub(crate) fn of_this_machine() -> Option<Box<dyn Machine>> {
    if let Some(folder) = std::env::var_os(STAND_IN) {
        return Some(Box::new(StandIn(folder.into())));
    }
    if cfg!(target_os = "linux") {
        return Some(Box::new(Linux));
    }
    None
}

struct Linux;

impl Machine for Linux {
    fn total(&self) -> io::Result<u64> {
        meminfo("MemTotal:")
    }

    fn available(&self) -> io::Result<u64> {
        meminfo("MemAvailable:")
    }

    fn used(&self, compiler: u32) -> u64 {
        let mut used = 0;
        let mut left = vec![compiler];
        let mut counted = std::collections::HashSet::new();
        while let Some(process) = left.pop() {
            if counted.insert(process) {
                used += own_memory(process);
                left.extend(children(process));
            }
        }
        used
    }

    fn can_raise(&self) -> bool {
        std::fs::read_to_string(SCORE).is_ok_and(|score| std::fs::write(SCORE, score).is_ok())
    }

    fn raise(&self, compiler: &mut Command) {
        // SAFETY: between fork and exec the closure only opens, writes and closes one file, by
        // calls that may be made there, and it allocates nothing.
        unsafe {
            compiler.pre_exec(|| {
                let file = libc::open(c"/proc/self/oom_score_adj".as_ptr(), libc::O_WRONLY);
                if file >= 0 {
                    libc::write(file, b"1000".as_ptr().cast(), 4);
                    libc::close(file);
                }
                Ok(())
            });
        }
    }
}

fn meminfo(field: &str) -> io::Result<u64> {
    let text = std::fs::read_to_string("/proc/meminfo")?;
    kilobytes(&text, field).ok_or_else(|| io::Error::other(format!("/proc/meminfo has no {field}")))
}

fn kilobytes(text: &str, field: &str) -> Option<u64> {
    let line = text.lines().find_map(|line| line.strip_prefix(field))?;
    line.split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()
        .map(|found| found.saturating_mul(KB))
}

fn own_memory(process: u32) -> u64 {
    let Ok(status) = std::fs::read_to_string(format!("/proc/{process}/status")) else {
        return 0;
    };
    ["RssAnon:", "RssShmem:", "VmSwap:"]
        .iter()
        .filter_map(|field| kilobytes(&status, field))
        .sum()
}

fn children(process: u32) -> Vec<u32> {
    let Ok(threads) = std::fs::read_dir(format!("/proc/{process}/task")) else {
        return Vec::new();
    };
    threads
        .flatten()
        .filter_map(|thread| std::fs::read_to_string(thread.path().join("children")).ok())
        .flat_map(|children| {
            children
                .split_whitespace()
                .filter_map(|child| child.parse().ok())
                .collect::<Vec<u32>>()
        })
        .collect()
}

struct StandIn(PathBuf);

impl StandIn {
    fn number(&self, name: &str) -> io::Result<u64> {
        read_number(&self.0.join(name))
    }
}

fn read_number(path: &Path) -> io::Result<u64> {
    std::fs::read_to_string(path)?
        .trim()
        .parse()
        .map_err(io::Error::other)
}

impl Machine for StandIn {
    fn total(&self) -> io::Result<u64> {
        self.number("total")
    }

    fn available(&self) -> io::Result<u64> {
        self.number("available")
    }

    fn used(&self, compiler: u32) -> u64 {
        self.number(&format!("used.{compiler}")).unwrap_or(0)
    }

    fn can_raise(&self) -> bool {
        !self.0.join("no-score").exists()
    }

    fn raise(&self, compiler: &mut Command) {
        compiler.env(STAND_IN_SCORE, "1000");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_is_read_in_bytes_and_a_missing_one_is_none() {
        let text = "MemTotal:       32 kB\nMemAvailable:    7 kB\n";
        assert_eq!(kilobytes(text, "MemAvailable:"), Some(7 * 1024));
        assert_eq!(kilobytes(text, "MemFree:"), None);
    }

    #[test]
    fn what_a_compiler_and_all_it_started_hold_is_counted() {
        if !cfg!(target_os = "linux") {
            return;
        }
        let script = "a=$(head -c 30000000 /dev/zero | tr '\\0' x); (b=$(head -c 30000000 /dev/zero | tr '\\0' y); echo ready; read -r _; :) ; :";
        let mut child = Command::new("bash")
            .args(["-c", script])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = [0; 6];
        io::Read::read_exact(child.stdout.as_mut().unwrap(), &mut ready).unwrap();
        let (own, all) = (own_memory(child.id()), Linux.used(child.id()));
        drop(child.stdin.take());
        child.wait().unwrap();
        assert!(own >= 30_000_000, "{own}");
        assert!(all >= own + 30_000_000, "{all} with {own} its own");
        assert!(Linux.available().unwrap() < Linux.total().unwrap());
    }

    #[test]
    fn a_raised_compiler_has_the_highest_score_from_its_start() {
        if !cfg!(target_os = "linux") {
            return;
        }
        let mut compiler = Command::new("cat");
        compiler.arg(SCORE);
        Linux.raise(&mut compiler);
        assert_eq!(compiler.output().unwrap().stdout, b"1000\n");
        assert!(Linux.can_raise());
    }
}
