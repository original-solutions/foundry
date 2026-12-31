use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use uuid::Uuid;

use crate::clock::Clock;
use crate::lock::lock;

use super::repo::{Auth, AuthSource, Listing, Pushed, Repo};
use super::{ISSUES_REF, LEASES, Others};

const SUBJECT: &str = "foundry issues";

const LONGEST: usize = 500;

const NOT_READ: &str = "refs/factory/issues could not be read";

const NOT_PUSHED: &str = "refs/factory/issues could not be pushed";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackerIssues {
    address: String,
    scope: String,
}

impl TrackerIssues {
    pub fn new(address: &str, scope: &str) -> Option<TrackerIssues> {
        let address = address.trim().trim_end_matches('/');
        let scope = scope.trim();
        let writable = |value: &str| {
            !value.is_empty() && value.len() <= LONGEST && !value.chars().any(char::is_control)
        };
        let after_scheme = address.split_once("://").map_or(address, |(_, rest)| rest);
        let names_a_login = after_scheme
            .split(['/', '?', '#'])
            .next()
            .is_some_and(|host| host.contains('@'));
        (writable(address) && writable(scope) && !names_a_login).then(|| TrackerIssues {
            address: address.to_owned(),
            scope: scope.to_owned(),
        })
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn scope(&self) -> &str {
        &self.scope
    }

    fn message(&self) -> String {
        format!(
            "{SUBJECT}\n\ntracker: {}\nscope: {}\nmade: {}\n",
            self.address,
            self.scope,
            Uuid::new_v4()
        )
    }

    fn from_message(message: &str) -> Option<TrackerIssues> {
        let (subject, body) = message.split_once("\n\n")?;
        if subject.trim() != SUBJECT {
            return None;
        }
        let field = |name: &str| {
            body.lines()
                .find_map(|line| line.strip_prefix(name)?.strip_prefix(": "))
        };
        TrackerIssues::new(field("tracker")?, field("scope")?)
    }
}

impl fmt::Display for TrackerIssues {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}, scope {}", self.address, self.scope)
    }
}

pub(super) fn read(repo: &Repo, sha: &str) -> Option<Option<TrackerIssues>> {
    if !repo.fetch(ISSUES_REF, sha) {
        return None;
    }
    repo.message(sha)
        .map(|message| TrackerIssues::from_message(&message))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Joined {
    Made,
    Same,
    Another { says: Option<TrackerIssues> },
    Failed { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Removed {
    Removed,
    Gone,
    Fresh { leases: Vec<String> },
    Failed { reason: String },
}

pub struct IssuesRef {
    repo: Repo,
    leases: Mutex<Others>,
}

impl fmt::Debug for IssuesRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IssuesRef")
            .field("dir", &self.repo.dir)
            .finish_non_exhaustive()
    }
}

impl IssuesRef {
    pub fn new(
        remote_url: impl Into<String>,
        source: AuthSource,
        clock: Arc<dyn Clock>,
        dir: impl Into<PathBuf>,
    ) -> IssuesRef {
        IssuesRef {
            repo: Repo::new(remote_url.into(), Auth::Source(source), dir.into(), clock),
            leases: Mutex::default(),
        }
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(super) fn with_git(mut self, program: impl Into<PathBuf>) -> Self {
        self.repo.git = program.into();
        self
    }

    pub fn join(&self, issues: &TrackerIssues) -> Joined {
        let _one_at_a_time = lock(&self.leases);
        self.repo
            .throwaway("join", |repo| Some(join(repo, issues)))
            .unwrap_or_else(|| Joined::Failed {
                reason: NOT_READ.to_owned(),
            })
    }

    pub fn remove(&self) -> Removed {
        let mut leases = lock(&self.leases);
        self.repo
            .throwaway("remove", |repo| Some(remove(repo, &mut leases)))
            .unwrap_or_else(|| Removed::Failed {
                reason: NOT_READ.to_owned(),
            })
    }
}

fn compare(repo: &Repo, listing: &Listing, issues: &TrackerIssues) -> Option<Joined> {
    let sha = listing.sha(ISSUES_REF)?;
    Some(match read(repo, sha) {
        None => Joined::Failed {
            reason: NOT_READ.to_owned(),
        },
        Some(Some(says)) if says == *issues => Joined::Same,
        Some(says) => Joined::Another { says },
    })
}

fn join(repo: &Repo, issues: &TrackerIssues) -> Joined {
    let failed = |reason: &str| Joined::Failed {
        reason: reason.to_owned(),
    };
    let Some(listing) = repo.list(&[ISSUES_REF]) else {
        return failed(NOT_READ);
    };
    if let Some(joined) = compare(repo, &listing, issues) {
        return joined;
    }
    let Some(commit) = repo.commit(&issues.message()) else {
        return failed(NOT_PUSHED);
    };
    match repo.push(ISSUES_REF, Some(&commit), None).1 {
        Pushed::Landed => Joined::Made,
        Pushed::Failed => failed(NOT_PUSHED),
        Pushed::Refused => repo
            .list(&[ISSUES_REF])
            .and_then(|listing| compare(repo, &listing, issues))
            .unwrap_or_else(|| failed(NOT_PUSHED)),
    }
}

fn remove(repo: &Repo, leases: &mut Others) -> Removed {
    let failed = |reason: &str| Removed::Failed {
        reason: reason.to_owned(),
    };
    let all = format!("{LEASES}*");
    let Some(listing) = repo.list(&[ISSUES_REF, &all]) else {
        return failed(NOT_READ);
    };
    leases.see(&listing.under(LEASES), repo.clock.now());
    let Some(sha) = listing.sha(ISSUES_REF) else {
        return Removed::Gone;
    };
    let fresh = leases.fresh(listing.started);
    if !fresh.is_empty() {
        return Removed::Fresh { leases: fresh };
    }
    match repo.push(ISSUES_REF, None, Some(sha)).1 {
        Pushed::Landed => Removed::Removed,
        Pushed::Refused | Pushed::Failed => failed(NOT_PUSHED),
    }
}
