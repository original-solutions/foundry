use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use crate::clock::Clock;
use crate::git_auth::GitAuth;
use crate::process;

use super::{PUSH_LIMIT, REF};

const OUTPUT_LIMIT: usize = 1024 * 1024;

pub type AuthSource = Arc<dyn Fn() -> Option<GitAuth> + Send + Sync>;

pub(super) enum Auth {
    None,
    Fixed(GitAuth),
    Source(AuthSource),
}

#[derive(Debug)]
enum Outcome {
    Exit { code: Option<i32>, stdout: String },
    TimedOut,
    NotStarted,
}

pub(super) struct Ran {
    started: Duration,
    outcome: Outcome,
}

impl Ran {
    pub(super) fn ok_raw(&self) -> Option<&str> {
        match &self.outcome {
            Outcome::Exit {
                code: Some(0),
                stdout,
            } => Some(stdout),
            _ => None,
        }
    }

    pub(super) fn ok_stdout(&self) -> Option<&str> {
        match &self.outcome {
            Outcome::Exit {
                code: Some(0),
                stdout,
            } => Some(stdout.trim()),
            _ => None,
        }
    }
}

pub(super) enum Pushed {
    Landed,
    Refused,
    Failed,
}

pub(super) enum Listed {
    Missing,
    At(String),
    Unread,
}

pub(super) struct Repo {
    url: String,
    pub(super) auth: Auth,
    pub(super) dir: PathBuf,
    pub(super) git: PathBuf,
    clock: Arc<dyn Clock>,
}

impl Repo {
    pub(super) fn new(url: String, auth: Auth, dir: PathBuf, clock: Arc<dyn Clock>) -> Repo {
        Repo {
            url,
            auth,
            dir,
            git: PathBuf::from("git"),
            clock,
        }
    }

    pub(super) fn prepare(&self) -> bool {
        remove_stale(&self.dir);
        if self.dir.join("HEAD").exists() {
            return true;
        }
        let init = self.git(
            &[
                "init",
                "--bare",
                "--quiet",
                "--template=",
                &self.dir.to_string_lossy(),
            ],
            false,
        );
        let made = init.ok_stdout().is_some() && self.configure();
        if !made {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
        made
    }

    fn configure(&self) -> bool {
        let settings = [
            ("core.repositoryformatversion", "1"),
            ("extensions.partialClone", "lease"),
            ("remote.lease.promisor", "true"),
            ("remote.lease.partialclonefilter", "tree:0"),
        ];
        settings.iter().all(|(key, value)| {
            self.git(&["config", key, value], true)
                .ok_stdout()
                .is_some()
        })
    }

    pub(super) fn list(&self) -> Listed {
        let ran = self.git(&["ls-remote", "--exit-code", "--", &self.url, REF], true);
        let stdout = match &ran.outcome {
            Outcome::Exit { code: Some(2), .. } => return Listed::Missing,
            Outcome::Exit {
                code: Some(0),
                stdout,
            } => stdout,
            _ => return Listed::Unread,
        };
        let named = stdout.lines().find_map(|line| {
            let mut parts = line.split_whitespace();
            let sha = parts.next()?;
            (parts.next()? == REF).then_some(sha)
        });
        match named {
            Some(sha) if sha.len() >= 40 && sha.chars().all(|c| c.is_ascii_hexdigit()) => {
                Listed::At(sha.to_owned())
            }
            Some(_) => Listed::Unread,
            None => Listed::Missing,
        }
    }

    pub(super) fn fetch(&self, sha: &str) -> bool {
        let refspec = format!("+{REF}:{REF}");
        let fetch = self.git(
            &[
                "-c",
                &format!("remote.lease.url={}", self.url),
                "fetch",
                "--no-tags",
                "--no-auto-gc",
                "--depth=1",
                "--filter=tree:0",
                "--quiet",
                "--",
                "lease",
                &refspec,
            ],
            true,
        );
        fetch.ok_stdout().is_some()
            && self
                .git(&["rev-parse", "--verify", "--quiet", REF], true)
                .ok_stdout()
                == Some(sha)
    }

    pub(super) fn message(&self, sha: &str) -> Option<String> {
        let ran = self.git(&["cat-file", "commit", sha], true);
        let commit = ran.ok_raw()?;
        Some(
            commit
                .split_once("\n\n")
                .map_or("", |(_, message)| message)
                .to_owned(),
        )
    }

    pub(super) fn commit(&self, message: &str) -> Option<String> {
        let tree = self.git(&["hash-object", "-t", "tree", "-w", "--stdin"], true);
        let commit = self.git(&["commit-tree", tree.ok_stdout()?, "-m", message], true);
        commit.ok_stdout().map(str::to_owned)
    }

    pub(super) fn push(&self, commit: &str, expect: Option<&str>) -> (Duration, Pushed) {
        let lease = format!("--force-with-lease={REF}:{}", expect.unwrap_or(""));
        let target = format!("{commit}:{REF}");
        let ran = self.git(
            &["push", "--porcelain", &lease, "--", &self.url, &target],
            true,
        );
        (ran.started, pushed(&ran.outcome))
    }

    pub(super) fn git(&self, args: &[&str], in_repo: bool) -> Ran {
        let mut command = Command::new(&self.git);
        match &self.auth {
            Auth::None => {
                return Ran {
                    started: self.clock.now(),
                    outcome: Outcome::NotStarted,
                };
            }
            Auth::Fixed(auth) => auth.apply(&mut command),
            Auth::Source(source) => match source() {
                Some(auth) => auth.apply(&mut command),
                None => {
                    return Ran {
                        started: self.clock.now(),
                        outcome: Outcome::NotStarted,
                    };
                }
            },
        }
        if in_repo {
            crate::git_auth::in_repo(&mut command, &self.dir);
            command.current_dir(&self.dir);
        }
        crate::git_auth::allow_local_remote(&mut command, &self.url);
        command
            .args(args)
            .env("GIT_AUTHOR_NAME", "foundryd")
            .env("GIT_AUTHOR_EMAIL", "foundryd@localhost")
            .env("GIT_COMMITTER_NAME", "foundryd")
            .env("GIT_COMMITTER_EMAIL", "foundryd@localhost")
            .env("GIT_TERMINAL_PROMPT", "0");
        let clock = &self.clock;
        let started = clock.now();
        let ended = |outcome| Ran { started, outcome };
        match process::run_bounded(&mut command, PUSH_LIMIT, OUTPUT_LIMIT, clock.as_ref(), None) {
            process::Ran::Exit { code, stdout, .. } => ended(Outcome::Exit {
                code,
                stdout: String::from_utf8_lossy(&stdout).into_owned(),
            }),
            process::Ran::TimedOut => ended(Outcome::TimedOut),
            process::Ran::NotStarted(_) => ended(Outcome::NotStarted),
        }
    }
}

pub(super) fn remove_promisor_marks(dir: &Path) {
    if let Ok(packs) = std::fs::read_dir(dir.join("objects/pack")) {
        for pack in packs.flatten() {
            if pack.path().extension().is_some_and(|ext| ext == "promisor") {
                let _ = std::fs::remove_file(pack.path());
            }
        }
    }
}

fn remove_stale(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if kind.is_dir() {
            let bucket = dir.ends_with("objects")
                && name.len() == 2
                && name.chars().all(|c| c.is_ascii_hexdigit());
            if !bucket {
                remove_stale(&path);
            }
        } else if kind.is_file()
            && (name.ends_with(".lock")
                || (name.starts_with("tmp_") && dir.ends_with("objects/pack")))
        {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn pushed(outcome: &Outcome) -> Pushed {
    let Outcome::Exit { code, stdout } = outcome else {
        return Pushed::Failed;
    };
    let flag = stdout.lines().find_map(|line| {
        let mut parts = line.split('\t');
        let flag = parts.next()?;
        let (_, to) = parts.next()?.rsplit_once(':')?;
        (to == REF && flag.chars().count() == 1).then(|| flag.chars().next())?
    });
    match (code, flag) {
        (Some(0), Some('*' | '+' | ' ' | '=')) => Pushed::Landed,
        (_, Some('!')) => Pushed::Refused,
        _ => Pushed::Failed,
    }
}
