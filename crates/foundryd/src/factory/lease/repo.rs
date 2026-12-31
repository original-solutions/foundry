use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use crate::clock::Clock;
use crate::git_auth::GitAuth;
use crate::process;

use super::PUSH_LIMIT;

const OUTPUT_LIMIT: usize = 1024 * 1024;

pub type AuthSource = Arc<dyn Fn() -> Option<GitAuth> + Send + Sync>;

pub(super) enum Auth {
    None,
    Fixed(GitAuth),
    Source(AuthSource),
}

#[derive(Debug)]
pub(super) enum Outcome {
    Exit { code: Option<i32>, stdout: String },
    TimedOut,
    NotStarted,
}

pub(super) struct Ran {
    pub(super) started: Duration,
    pub(super) outcome: Outcome,
    truncated: bool,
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

pub(super) struct Listing {
    pub(super) started: Duration,
    refs: Vec<(String, String)>,
}

impl Listing {
    pub(super) fn sha(&self, name: &str) -> Option<&str> {
        self.refs
            .iter()
            .find(|(listed, _)| listed == name)
            .map(|(_, sha)| sha.as_str())
    }

    pub(super) fn under(&self, prefix: &str) -> Vec<(String, String)> {
        self.refs
            .iter()
            .filter(|(name, _)| name.starts_with(prefix))
            .cloned()
            .collect()
    }
}

pub(super) struct Written<'a> {
    body: &'a str,
}

impl<'a> Written<'a> {
    pub(super) fn under(subject: &str, message: &'a str) -> Option<Written<'a>> {
        let (first, body) = message.split_once("\n\n")?;
        (first.trim() == subject).then_some(Written { body })
    }

    pub(super) fn field(&self, name: &str) -> Option<&'a str> {
        self.body
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(": "))
            .map(str::trim)
    }
}

pub(super) struct Repo {
    pub(super) url: String,
    pub(super) auth: Arc<Auth>,
    pub(super) dir: PathBuf,
    pub(super) git: PathBuf,
    pub(super) clock: Arc<dyn Clock>,
}

impl Repo {
    pub(super) fn new(url: String, auth: Auth, dir: PathBuf, clock: Arc<dyn Clock>) -> Repo {
        Repo {
            url,
            auth: Arc::new(auth),
            dir,
            git: PathBuf::from("git"),
            clock,
        }
    }

    pub(super) fn throwaway<T>(
        &self,
        name: &str,
        run: impl FnOnce(&Repo) -> Option<T>,
    ) -> Option<T> {
        let repo = Repo {
            url: self.url.clone(),
            auth: self.auth.clone(),
            dir: self.dir.join(name),
            git: self.git.clone(),
            clock: self.clock.clone(),
        };
        let _ = std::fs::remove_dir_all(&repo.dir);
        let made = repo.prepare().then(|| run(&repo)).flatten();
        let _ = std::fs::remove_dir_all(&repo.dir);
        made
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

    pub(super) fn list(&self, patterns: &[&str]) -> Option<Listing> {
        let mut args = vec!["ls-remote", "--exit-code", "--", &self.url];
        args.extend(patterns);
        let ran = self.git(&args, true);
        let stdout = match &ran.outcome {
            Outcome::Exit { code: Some(2), .. } => "",
            Outcome::Exit {
                code: Some(0),
                stdout,
            } if !ran.truncated => stdout,
            _ => return None,
        };
        let wanted = |name: &str| {
            patterns
                .iter()
                .any(|pattern| match pattern.strip_suffix('*') {
                    Some(prefix) => name.starts_with(prefix),
                    None => name == *pattern,
                })
        };
        let mut refs = Vec::new();
        for line in stdout.lines() {
            let mut parts = line.split_whitespace();
            let (Some(sha), Some(name)) = (parts.next(), parts.next()) else {
                continue;
            };
            if !wanted(name) {
                continue;
            }
            if sha.len() < 40 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            refs.push((name.to_owned(), sha.to_owned()));
        }
        refs.sort();
        Some(Listing {
            started: ran.started,
            refs,
        })
    }

    pub(super) fn fetch(&self, name: &str, sha: &str) -> bool {
        let refspec = format!("+{name}:{name}");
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
                .git(&["rev-parse", "--verify", "--quiet", name], true)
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

    pub(super) fn push(
        &self,
        name: &str,
        commit: Option<&str>,
        expect: Option<&str>,
    ) -> (Duration, Pushed) {
        let lease = format!("--force-with-lease={name}:{}", expect.unwrap_or(""));
        let target = format!("{}:{name}", commit.unwrap_or(""));
        let ran = self.git(
            &["push", "--porcelain", &lease, "--", &self.url, &target],
            true,
        );
        (ran.started, pushed(&ran.outcome, name))
    }

    pub(super) fn git(&self, args: &[&str], in_repo: bool) -> Ran {
        let mut command = Command::new(&self.git);
        match self.auth.as_ref() {
            Auth::None => {
                return Ran {
                    started: self.clock.now(),
                    outcome: Outcome::NotStarted,
                    truncated: false,
                };
            }
            Auth::Fixed(auth) => auth.apply(&mut command),
            Auth::Source(source) => match source() {
                Some(auth) => auth.apply(&mut command),
                None => {
                    return Ran {
                        started: self.clock.now(),
                        outcome: Outcome::NotStarted,
                        truncated: false,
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
        let ended = |outcome, truncated| Ran {
            started,
            outcome,
            truncated,
        };
        match process::run_bounded(&mut command, PUSH_LIMIT, OUTPUT_LIMIT, clock.as_ref(), None) {
            process::Ran::Exit {
                code,
                stdout,
                stdout_cut,
                stderr_cut,
                ..
            } => ended(
                Outcome::Exit {
                    code,
                    stdout: String::from_utf8_lossy(&stdout).into_owned(),
                },
                stdout_cut || stderr_cut,
            ),
            process::Ran::TimedOut => ended(Outcome::TimedOut, false),
            process::Ran::NotStarted(_) => ended(Outcome::NotStarted, false),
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

fn pushed(outcome: &Outcome, name: &str) -> Pushed {
    let Outcome::Exit { code, stdout } = outcome else {
        return Pushed::Failed;
    };
    let flag = stdout.lines().find_map(|line| {
        let mut parts = line.split('\t');
        let flag = parts.next()?;
        let (_, to) = parts.next()?.rsplit_once(':')?;
        (to == name && flag.chars().count() == 1).then(|| flag.chars().next())?
    });
    match (code, flag) {
        (Some(0), Some('*' | '+' | ' ' | '=' | '-')) => Pushed::Landed,
        (_, Some('!')) => Pushed::Refused,
        _ => Pushed::Failed,
    }
}
