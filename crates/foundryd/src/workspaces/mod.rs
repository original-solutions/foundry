//! Bare clones, worktrees, setup commands and archiving.
//!
//! A machine keeps one bare clone per project at `<data dir>/clones/<project>.git`, made the
//! first time it hosts a workspace of that project, with `origin` set to the project's repo.
//! A workspace is a worktree of that clone at `<data dir>/worktrees/<project>/<workspace id>`,
//! made in one of three ways ([`Checkout`]): on a new branch from `origin/<base>`,
//! on an existing branch of `origin`, where a local branch of that name is moved to `origin`'s,
//! or detached at one commit, with no branch. A branch the caller gives is used exactly, `/`
//! kept, once [`branch_refused`] lets it through; one made from the workspace's name is
//! [`safe_branch`]. Folders made before workspaces were named by id, at
//! `worktrees/<project>/<branch>`, stay where they are: the folder of a workspace is its id's,
//! or the old one when only that is there, and sweep and archive find either.
//!
//! Its setup ([`Setup`]) runs in a terminal of the workspace: the `factory.provision` list in
//! the worktree's own `.dw/config.yml`, a list of commands the caller gives, each stopped when
//! it runs past its limit, less its wait for memory, or past twice that limit, or none. A setup
//! that fails leaves the workspace as it is: the terminal shows what failed and exits with the
//! failing command's code, or 124 for a command that was stopped for running too long.
//!
//! A workspace made for the factory carries a [`FactoryTag`]. It is marked in a file beside its
//! folder, `<workspace id>.factory`, so a create with the same tag and name answers with the
//! workspace already made and makes nothing new: no fetch, no branch. The marker holds what the
//! first create's setup was due to run, the command line it resolved or none, and is written
//! before the record and before the setup starts. A same-tag create ignores its own setup and
//! finds one of three states, and never adopts a terminal: the record names a setup terminal,
//! and the answer is the id; the record names none and the marker holds no command line, so the
//! first create had no setup due, and the answer is the id with nothing written and nothing
//! started; or the record names none and the marker holds a command line, which is started and
//! recorded as a create does. One case this does not cover: a daemon that stops between
//! starting a setup terminal and recording it leaves that terminal running unrecorded, and a
//! retry starts the setup again beside it. The record names only the new one, so the factory
//! reads only the new one's exit. A marker that cannot be parsed is skipped and logged; a
//! folder or the store that cannot be read fails the create, so it never makes a second
//! workspace for a tag that may have one.
//! Its setup terminal gets no token in its environment and has git's credential helpers turned
//! off ([`crate::git_auth::helpers_off_env`]). That is the environment only. The terminal runs
//! as the daemon's user, so code in it can read what that user can, the machine's secret store
//! among it: this is no boundary against code running as the daemon's user.
//!
//! Which project a workspace was made for is answered from memory by
//! [`Workspaces::factory_project`]: the markers on disk are read once as the workspaces start,
//! a create adds the one it writes, and a marker an archive or a failed create removes no
//! longer answers. A marker that cannot be read or parsed at the start, or one in a folder that
//! cannot be listed, answers none and is warned of once; it is not read again until the
//! workspaces start again.
//!
//! The fetch uses a login's token ([`crate::git_auth::GitAuth`]): none carried, the factory's
//! while it is on, else the project's own login when its token is held here, else git runs as it
//! does here; one carried, while the factory or host naming it is on, any other refused. It must read no config, objects or refs other code can write. The clone, shared with every worktree, never gets the token. A create's token fetch, under the project's lock, writes an
//! empty bare repo at `<data dir>/fetches/<project>.git` (no hook, a fixed `config`), runs git
//! with `GIT_DIR` and `GIT_COMMON_DIR` set to it after the token's hardening, and `ls-remote`s:
//! when the clone has refs and each equals the listed one, it downloads nothing. Else it downloads
//! the branches whole by explicit refspecs; the clone fetches from it tokenless; it is removed.
//!
//! A create never touches what it did not make, with one exception the spec asks for: a
//! [`Checkout::Branch`] moves a local branch of that name to `origin`'s, and logs the commits
//! on it that no remote branch has first, so they can be found. Any other create refuses a name
//! whose branch or folder is already there, makes the branch itself, and when it fails takes
//! back only that branch, while it still points where it was made, or puts a moved branch back,
//! and the worktree in a folder that was not there before.
//! It reads the project's repo from the shared settings at the start and checks they still
//! hold the project as it writes the record, so a project removed while its clone, fetch and
//! worktree were made fails the create, which takes back what it made.
//!
//! Archiving refuses while there is uncommitted or unpushed work, unless forced. Uncommitted work
//! is a changed, deleted or new file that git does not ignore; ignored files, such as build output,
//! go with the worktree. Unpushed work is a commit on the branch, or on whatever the worktree has
//! checked out, that no remote branch has. A checked-out submodule is refused too, as its own work
//! cannot be checked from here. An unforced archive given the factory sessions that run
//! ([`Workspaces::archive_unless_running`]) refuses too while one of them runs in the workspace, so
//! a build session that sits idle is not closed under the factory. An archive checks, closes the
//! workspace's terminals, checks again for what they wrote as they were hung up, removes the
//! worktree and keeps the branch. A refusal at the first check changes nothing; a refusal at the
//! second leaves the terminals closed and the worktree as it is. Only a forced archive passes
//! `--force` to git. The removal does not wait for the worktree's files to go: its folder is moved
//! to `<data dir>/removing/<workspace id>`, git forgets the worktree, the record is stored as
//! archived, and the folder is renamed and deleted in the background. With the folder moved, git no longer reads it, so the second check is the last
//! one; it reads what git's own check reads and refuses any checked-out submodule. A refusal from
//! git, such as of a locked worktree, puts the folder back. A folder left in `removing/`, by a
//! daemon that stopped before the delete ended or before the record said archived, or by a delete
//! that failed, is deleted by the next start or tidy only when its workspace's record is archived
//! or gone; a live workspace's folder is put back where its worktree belongs. A start removes a
//! folder of `files/`, the files sent to a workspace, that an archive left, when its workspace's
//! record is archived; one whose workspace has no record is left, as a store made again holds none.
//!
//! A create that dies after making its worktree and before writing its record leaves a worktree
//! no record names. At start, [`Workspaces::sweep`] removes each worktree no live record names,
//! whatever left it, that an unforced archive would remove and that holds nothing git ignores,
//! so git can give back all of it, keeping its branch, and leaves and logs any other. It stops at
//! one deadline, and what it did not reach waits for the next start.
//!
//! A start of a shell or session in a workspace goes through [`Workspaces::start_in`], which
//! holds the workspace's lifecycle lock for its whole work, as an archive does. So a start never
//! lands between an archive's listing of the workspace's terminals and its delete: it runs
//! before the archive, whose close then takes its terminal, or after it, and finds the workspace
//! gone. The lock is per workspace, apart from the per-project lock, which a create holds across
//! its setup's start: a start must not wait for a fetch of another workspace of the project.
//!
//! A branch the workspace's name makes is [`safe_branch`], a branch the caller gives is checked
//! by [`branch_refused`] before git runs, and every path and name reaches git after `--` or as
//! the value of an option, so a name as typed never reads as an option and never leaves the
//! project's folder of worktrees.

use foundry_proto::factory::{IssueKey, RunId};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fmt;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::{AnyRecord, Record, Workspace};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};

use self::access::{Access, Credential};
use crate::capacity::Place;
use crate::capacity::terminal::{self, Terminal, Turn};
use crate::clock::Clock;
use crate::git_auth::NoToken;
use crate::lock::lock;
use crate::review_prompts::Prompts;
use crate::secrets::Secrets;
use crate::store::{SharedStore, Store, StoreError};
use crate::terminals::{TerminalError, Terminals};

mod access;
mod archive;
pub mod built_in;
mod changes;
mod cleanups;
mod create;
mod download;
mod git;
mod merge_base;
mod pr;
mod restore;
mod settle;
mod storage;
mod sweep;
#[cfg(test)]
mod tests;
pub mod tidy;
mod writable;

pub(crate) use access::{manual_login, used_stored_token};
pub use changes::{Changes, Commit, FileChange, FileStatus};
pub(crate) use merge_base::CLOSED_FOLDERS;
pub use merge_base::{BaseMerge, BaseMergeRefused};
pub use pr::{Checks, PrHead, PrState, PullRequest, Review, Shipping};
pub(crate) use pr::{FIELDS as PULL_FIELDS, Listed as ListedPull, pull_request as listed_pull};
pub use restore::{Refusal, Restored};
pub use storage::{LiveWorktree, OnDisk, Unclaimed};

pub const REVIEW_TOKEN_VAR: &str = "GITHUB_TOKEN";

pub const REVIEW_SCRATCH: &str = ".factory";
pub const REVIEW_REQUEST: &str = ".factory/review-request.json";
pub const REVIEW_STATE: &str = ".factory/review-state.json";
pub const REVIEW_STATE_READ: &str = ".factory/review-state-read.json";
pub const REVIEW_PAST: &str = ".factory/review-past.json";
pub const REVIEW_FOUND: &str = ".factory/review-found.json";
pub const REVIEW_REVIEWED: &str = ".factory/review-reviewed.txt";
pub const REVIEW_RESULT: &str = ".factory/review-result.txt";

pub mod review_result {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[repr(u8)]
    pub enum ReviewExit {
        Done = 0,
        NotStarted = 2,
        DiffFailed = 3,
        StateFailed = 4,
        BranchFailed = 5,
        ReviewFailed = 6,
        PostFailed = 7,
        TimedOut = 8,
        WriteFailed = 9,
        Open = 10,
        Incomplete = 11,
        HandedOff = 12,
        FileChanged = 13,
        NoChange = 14,
        Stale = 15,
    }

    impl From<ReviewExit> for u8 {
        fn from(exit: ReviewExit) -> u8 {
            exit as u8
        }
    }

    impl TryFrom<u8> for ReviewExit {
        type Error = u8;

        fn try_from(code: u8) -> Result<Self, u8> {
            Ok(match code {
                0 => Self::Done,
                2 => Self::NotStarted,
                3 => Self::DiffFailed,
                4 => Self::StateFailed,
                5 => Self::BranchFailed,
                6 => Self::ReviewFailed,
                7 => Self::PostFailed,
                8 => Self::TimedOut,
                9 => Self::WriteFailed,
                10 => Self::Open,
                11 => Self::Incomplete,
                12 => Self::HandedOff,
                13 => Self::FileChanged,
                14 => Self::NoChange,
                15 => Self::Stale,
                _ => return Err(code),
            })
        }
    }

    pub const COMMIT_LINE: &str = "commit: ";
    pub const EXIT_LINE: &str = "exit: ";
    pub const STATE_LINE: &str = "review-gate-state: ";
    pub const FINDING_LINE: &str = "finding: ";
    pub const LAST_LINE: &str = "last: ";
}

pub const REVIEW_OUT: &str = ".factory/review-out";
pub const REVIEW_LIMIT: Duration = Duration::from_secs(50 * 60);

/// The longest branch [`safe_branch`] makes, in bytes.
const BRANCH_AT_MOST: usize = 100;

/// How long any one git call may run before it is killed and fails. A first fetch downloads the
/// whole repo, and a create's token fetch downloads the repo's branches whole whenever a remote
/// ref moved, so this is generous; it is there so a remote that stops answering cannot hold a
/// project's lock for good.
const GIT_WITHIN: Duration = Duration::from_secs(10 * 60);

const READ_WITHIN: Duration = Duration::from_secs(15);

/// The folder in the data folder an archive moves a worktree into, to delete it after it
/// answers.
const REMOVING: &str = "removing";

const CHECKS: &str = "check-";

/// The folder of the data folder that keeps the files sent to workspaces, one folder each.
const FILES: &str = "files";

/// The folder in the data folder a changes read keeps its copy of the worktree's index in, for
/// the length of the read. What a daemon that stopped mid-read left there goes at the next start.
const READS: &str = "reads";

/// How long the sweep at start may run in all, so a git call that hangs cannot hold the daemon's
/// start for [`GIT_WITHIN`] per worktree.
const SWEEP_WITHIN: Duration = Duration::from_secs(60);

const FETCH_AHEAD_EVERY: Duration = Duration::from_secs(60);
const FETCH_AHEAD_AT_ONCE: usize = 4;
const FETCHED_FRESH_FOR: Duration = Duration::from_secs(120);

struct Kept {
    repo: String,
    refs: BTreeMap<String, String>,
}

#[derive(Clone)]
struct Fetched {
    repo: String,
    at: Duration,
    default: Option<(String, Duration)>,
    generation: u64,
    landed: BTreeMap<String, String>,
}

fn carried_logins(
    settings: &foundry_proto::settings::SharedSettings,
    project: ProjectId,
    me: MachineId,
    login: Option<String>,
) -> Result<Credential, WorkspaceError> {
    let Some(login) = login else {
        return Ok(Credential::of(settings, project, me));
    };
    let factory = settings
        .project_factory
        .get(&project)
        .is_some_and(|factory| factory.on && factory.logins.contains(&login));
    let host = settings
        .project_host
        .get(&project)
        .is_some_and(|host| host.on && host.login == login);
    if factory || host {
        Ok(Credential::Logins(vec![login]))
    } else {
        Err(WorkspaceError::LoginRefused(login))
    }
}

/// Runs each command given after it in turn, says which one failed and exits with its code.
const SETUP: &str = r#"for command do
  printf '$ %s\n' "$command"
  /bin/sh -c "$command" || { code=$?; printf 'setup failed: %s exited %s\n' "$command" "$code"; exit "$code"; }
done
printf 'setup passed\n'"#;

/// Runs each command given after the limit in seconds in turn, each stopped past the limit, less
/// its wait for memory, or past twice it, says which failed and exits with its code, or 124.
/// Plain POSIX `sh`, `ps` and `awk`, since the fleet runs on macOS, which has no `timeout`, and on
/// Linux. A command runs in the background with a watcher beside it; the watcher waits out the
/// limit and then stops the command's whole tree: it freezes every process of the tree, lists it
/// again until no new one appears so nothing forks away, and kills them all.
///
/// Killing the watcher or a command makes some shells (macOS's `/bin/sh` is bash, and dash does
/// it for a command) print a job notice such as `Killed ( sleep "$limit"; ... )` on their own
/// stderr, which would land in the failure's output. So the script's own stderr goes to
/// `/dev/null` for good, after fd 3 keeps the terminal's, which `mktemp` and each command get
/// back; fd 3 is closed in the command so it does not leak into it.
///
/// That drops every message of the setup shell's own, not only the job notices: the notice that a
/// command died of a signal (`Segmentation fault`, an OOM kill) goes too, and so do errors from
/// `ps` and `awk` in `tree`. A command's signal death is still seen in its exit code, on the
/// `setup failed: <command> exited <code>` line the gate parses.
const SETUP_LIMITED: &str = r#"limit=$1
shift
tree() {
  ps -A -o pid= -o ppid= | awk -v root="$1" '
    { kids[$2] = kids[$2] " " $1 }
    END {
      n = 0; queue[n++] = root; seen[root] = 1
      for (i = 0; i < n; i++) {
        m = split(kids[queue[i]], k, " ")
        for (j = 1; j <= m; j++) if (!(k[j] in seen)) { seen[k[j]] = 1; queue[n++] = k[j] }
      }
      for (i = 0; i < n; i++) print queue[i]
    }' | sort -n
}
stop_tree() {
  known=$(tree "$1")
  while :; do
    for p in $known; do kill -STOP "$p" 2>/dev/null; done
    now=$(tree "$1")
    [ "$now" = "$known" ] && break
    known=$now
  done
  for p in $known; do kill -KILL "$p" 2>/dev/null; done
}
oom_kills() {
  awk '$1 == "oom_kill" { print $2 }' /proc/vmstat
}
sum() {
  total=0
  while read -r n; do total=$((total + n)); done <"$1"
  echo "$total"
}
only_waits() {
  said=$(find "$dir/hold" -type f ! -name '.*' -newermt '5 seconds ago' -exec cat {} +)
  case $said in
    *running*) return 1 ;;
    *waiting*) return 0 ;;
  esac
  return 1
}
count_waits() {
  up=0
  seen=
  while :; do
    before=$up
    if read -r up rest </proc/uptime; then up=${up%%.*}; else up=$((before + 1)); fi
    if only_waits; then
      now=$(oom_kills)
      if [ -n "$seen" ]; then
        echo $((up - before)) >>"$dir/waited"
        [ "$now" -gt "$seen" ] && echo $((now - seen)) >>"$dir/spared"
      fi
      seen=${now:-unread}
    else
      seen=
    fi
    sleep 1
  done
}
watch() {
  count_waits &
  counter=$!
  sleep "$limit"
  given=0
  while [ "$given" -lt "$limit" ]; do
    more=$(($(sum "$dir/waited") - given))
    if [ "$more" -le 0 ]; then
      only_waits || break
      more=1
    fi
    [ "$more" -gt $((limit - given)) ] && more=$((limit - given))
    sleep "$more"
    given=$((given + more))
  done
  stop_tree "$counter"
  : > "$dir/killed"
  stop_tree "$pid"
}
exec 3>&2 2>/dev/null
dir=
trap 'rm -rf "$dir"' EXIT
trap 'exit 1' HUP INT TERM
for command do
  printf '$ %s\n' "$command"
  dir=$(mktemp -d 2>&3) || exit 1
  mkdir "$dir/hold"
  : > "$dir/waited"
  : > "$dir/spared"
  kills=$(oom_kills)
  FOUNDRY_HOLD_DIR="$dir/hold" /bin/sh -c "$command" 2>&3 3>&- &
  pid=$!
  watch &
  watcher=$!
  wait "$pid"
  code=$?
  stop_tree "$watcher"
  if [ -e "$dir/killed" ]; then
    printf 'setup failed: %s ran past %s s and was stopped\n' "$command" "$limit"
    exit 124
  fi
  spared=$(sum "$dir/spared")
  rm -rf "$dir"
  if [ "$code" -ne 0 ]; then
    if [ $(($(oom_kills) - spared)) -gt "$kills" ]; then
      printf 'setup: the machine killed a process for lack of memory while %s ran\n' "$command"
    fi
    printf 'setup failed: %s exited %s\n' "$command" "$code"
    exit "$code"
  fi
done
printf 'setup passed\n'"#;

/// [`SETUP_LIMITED`], for tests that run it and read the lines it prints, such as the gate's.
#[cfg(test)]
pub(crate) fn setup_limited() -> &'static str {
    SETUP_LIMITED
}

/// Prints the reason given after it and fails.
const SETUP_UNREADABLE: &str = r#"printf 'setup failed: %s\n' "$1"; exit 1"#;

#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    #[error("project {0} is not in the shared settings")]
    UnknownProject(ProjectId),
    #[error("{0:?} is not a plain branch name")]
    BranchRefused(String),
    #[error("{0:?} is not a full commit id: 40 or 64 lower case hex digits")]
    NotACommitId(String),
    #[error("login {0:?} is none of the project's factory or host logins")]
    LoginRefused(String),
    #[error("the project's remote has no commit {0}")]
    UnknownCommitId(String),
    #[error("commit {sha} could not be taken from {}: {why}", checkout.display())]
    CheckoutUnread {
        sha: String,
        checkout: PathBuf,
        why: String,
    },
    #[error("branch {0} is checked out in another workspace of this project")]
    BranchCheckedOut(String),
    #[error(
        "this machine's branch {branch} holds commits no remote has: {}{}",
        commits.join("; "),
        and_more(*more)
    )]
    CommitsOnlyHere {
        branch: String,
        commits: Vec<String>,
        more: usize,
    },
    #[error(transparent)]
    NoToken(#[from] NoToken),
    #[error("workspace {0} is not a live workspace of this machine")]
    Unknown(WorkspaceId),
    /// The workspace's folder is there, but git lists no worktree of the project's clone in it.
    #[error(
        "workspace {0}'s folder is no longer a git worktree of its project; archive it to \
         remove the folder"
    )]
    Detached(WorkspaceId),
    #[error(
        "a branch or worktree named {0} already exists in this project; give the workspace \
         another name"
    )]
    BranchExists(String),
    #[error("the project's remote has no branch {0}")]
    UnknownBase(String),
    /// No base was named, and the remote names no default branch to take instead.
    #[error("the project's remote names no default branch; name the branch to start from")]
    NoDefaultBase,
    #[error("commit {0} is not on this workspace's branch")]
    UnknownCommit(String),
    #[error(transparent)]
    Dirty(Dirty),
    #[error("workspace {0} was used after it was found quiet")]
    Used(WorkspaceId),
    #[error("it holds files git ignores that no tool is known to make again: {}", .0.join(", "))]
    Ignored(Vec<String>),
    #[error("its worktree has moved on from branch {branch} at {head}, the pull request's head")]
    MovedOn { branch: String, head: String },
    #[error("its worktree is not on branch {0} with every commit on a remote")]
    OffUpstream(String),
    #[error("its worktree is no longer at {0}, the commit its sessions read")]
    OffReview(String),
    #[error("GitHub could not say whether branch {0} has a pull request")]
    PullRequestUnknown(String),
    #[error("these build caches could not be moved aside: {}", .0.join(", "))]
    CachesKept(Vec<String>),
    #[error("git {command} failed: {stderr}")]
    Git {
        command: &'static str,
        stderr: String,
    },
    #[error("git {command} failed: {stderr}")]
    GitWithStoredToken {
        command: &'static str,
        stderr: String,
    },
    #[error("a merge of the base branch could not be taken back: {0}")]
    HalfMerged(Box<WorkspaceError>),
    #[error("workspaces: {0}")]
    Io(#[from] io::Error),
    #[error("workspace {workspace} was made, but its setup could not be started: {source}")]
    SetupNotStarted {
        workspace: WorkspaceId,
        source: TerminalError,
    },
    #[error(
        "workspace {workspace} was made, but its setup terminal could not be recorded, so the \
         setup was stopped: {source}"
    )]
    SetupNotRecorded {
        workspace: WorkspaceId,
        source: Box<WorkspaceError>,
    },
    #[error(transparent)]
    Terminal(#[from] TerminalError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("workspaces: a step run apart from its caller did not finish: {0}")]
    Interrupted(#[from] tokio::task::JoinError),
    #[error("this machine cannot run a review round: {0}")]
    ReviewNotReady(String),
    #[error(
        "the folder workspace {workspace} left when it was archived could not be cleared, so \
         nothing was changed: {why}"
    )]
    Unsettled { workspace: WorkspaceId, why: String },
    #[error(
        "the only copy of workspace {workspace}'s folder is in removing/ and could not be put \
         back, so the workspace was not archived: {why}"
    )]
    Stranded { workspace: WorkspaceId, why: String },
}

/// Work an archive would take out of the worktree or leave only on this machine, and the
/// factory sessions it would end.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dirty {
    /// Paths, relative to the worktree, that are changed, deleted or new, not committed and not
    /// ignored by git.
    pub uncommitted: Vec<String>,
    /// Commits on the branch or the worktree's checked-out `HEAD` that no remote branch has,
    /// each as its short hash and subject.
    pub unpushed: Vec<String>,
    /// Submodules checked out in the worktree, as paths relative to it. Their own uncommitted
    /// and unpushed work cannot be checked from here and would go with the worktree.
    pub submodules: Vec<String>,
    /// The folder is there, but git no longer lists it as a worktree of the project's clone, so
    /// nothing in it can be read through git. Archiving anyway deletes it.
    pub detached: bool,
    /// Factory sessions of this machine that still run in the workspace, sorted. Archiving
    /// anyway ends them.
    pub factory_sessions: Vec<SessionId>,
}

impl Dirty {
    fn is_empty(&self) -> bool {
        self.uncommitted.is_empty()
            && self.unpushed.is_empty()
            && self.submodules.is_empty()
            && !self.detached
            && self.factory_sessions.is_empty()
    }
}

impl fmt::Display for Dirty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("archive refused")?;
        let mut sep = ":";
        if !self.factory_sessions.is_empty() {
            write!(f, "{sep} a factory session runs here")?;
            sep = ";";
        }
        if !self.uncommitted.is_empty() {
            write!(f, "{sep} uncommitted files {}", self.uncommitted.join(", "))?;
            sep = ";";
        }
        if !self.unpushed.is_empty() {
            write!(f, "{sep} unpushed commits {}", self.unpushed.join(", "))?;
            sep = ";";
        }
        if !self.submodules.is_empty() {
            write!(f, "{sep} submodules {}", self.submodules.join(", "))?;
            sep = ";";
        }
        if self.detached {
            write!(f, "{sep} its folder is no longer a git worktree")?;
        }
        Ok(())
    }
}

impl std::error::Error for Dirty {}

/// How a new workspace's worktree is checked out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Checkout {
    /// On a new branch made from `origin/<base>`. The branch is `branch`, exactly, when given,
    /// else [`safe_branch`] of the workspace's name. A branch that already exists is refused.
    NewBranch {
        base: String,
        branch: Option<String>,
    },
    /// On the branch `name` of `origin`. A local branch of that name is moved to `origin`'s, and
    /// a branch another workspace of the project has checked out is refused.
    Branch { name: String },
    /// Detached at the commit `sha`, a full object id, with no branch.
    Commit { sha: String },
}

/// The setup a new workspace runs in its terminal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Setup {
    /// The `factory.provision` list of the worktree's own `.dw/config.yml`, if it has one.
    Own,
    /// These commands in turn, each stopped after `limit_secs`, less its wait for memory, or twice
    /// that, and none after the first that fails. The terminal exits with the failing command's
    /// code, or 124 for one that was stopped. An empty list is no setup, and no terminal.
    Commands {
        commands: Vec<String>,
        limit_secs: u64,
    },
    /// No setup, and no terminal.
    None,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewSettle {
    pub id: String,
    pub reason: String,
}

pub const SETTLED_BY: &str = "foundry-director";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuiltInReview {
    pub prompts: Prompts,
    pub pull_request: String,
    pub issue: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<String>,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewSetup {
    pub repo: String,
    pub pr: u64,
    pub issue: IssueKey,
    pub attempt: u32,
    pub k: u32,
    pub base: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub base_sha: String,
    pub head: String,
    pub title: String,
    pub body: String,
    pub poster: String,
    pub token: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settles: Vec<ReviewSettle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub built_in: Option<BuiltInReview>,
}

impl fmt::Debug for ReviewSetup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReviewSetup")
            .field("repo", &self.repo)
            .field("pr", &self.pr)
            .field("issue", &self.issue)
            .field("attempt", &self.attempt)
            .field("k", &self.k)
            .field("base", &self.base)
            .field("base_sha", &self.base_sha)
            .field("head", &self.head)
            .field("poster", &self.poster)
            .field("settles", &self.settles)
            .field("built_in", &self.built_in.is_some())
            .finish_non_exhaustive()
    }
}

/// What marks a workspace as the factory's. A second create with the same tag and name answers
/// with the first workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactoryTag {
    pub project: ProjectId,
    /// The run the workspace is made for.
    pub run: String,
}

/// The file beside a tagged workspace's folder that says what it was made for.
#[derive(Serialize, Deserialize)]
struct Marker {
    project: ProjectId,
    run: String,
    name: String,
    /// What the first create's setup was due to run, as it resolved it: none when it chose no
    /// setup or had none to run. A marker made before this field was kept reads as none.
    #[serde(default)]
    setup: Option<Vec<String>>,
}

/// The workspace a file named `file` is the factory marker of, `<workspace id>.factory`, if
/// it is one.
fn marker_of(file: &OsStr) -> Option<WorkspaceId> {
    file.to_str()
        .and_then(|f| f.strip_suffix(".factory"))
        .and_then(|id| uuid::Uuid::parse_str(id).ok())
        .map(WorkspaceId)
}

/// The project each factory marker in a project folder under `worktrees` names, by its
/// workspace, read as the workspaces start. Entries that are not folders, and files that are no
/// marker, are skipped. A marker that cannot be read or parsed, and a folder that cannot be
/// listed, are warned of and answer for nothing; none of them stops the read of the others.
fn read_marks(worktrees: &Path) -> HashMap<WorkspaceId, ProjectId> {
    let mut marks = HashMap::new();
    let folders = match std::fs::read_dir(worktrees) {
        Ok(folders) => folders,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return marks,
        Err(error) => {
            tracing::warn!(folder = %worktrees.display(), %error, "the factory markers cannot be listed");
            return marks;
        }
    };
    for folder in folders {
        let folder = match folder {
            Ok(folder) => folder.path(),
            Err(error) => {
                tracing::warn!(folder = %worktrees.display(), %error, "the factory markers cannot be listed");
                continue;
            }
        };
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                continue;
            }
            Err(error) => {
                tracing::warn!(folder = %folder.display(), %error, "the factory markers cannot be listed");
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    tracing::warn!(folder = %folder.display(), %error, "the factory markers cannot be listed");
                    continue;
                }
            };
            let Some(id) = marker_of(&entry.file_name()) else {
                continue;
            };
            let path = entry.path();
            let text = match std::fs::read(&path) {
                Ok(text) => text,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => {
                    tracing::warn!(marker = %path.display(), %error, "a factory marker cannot be read");
                    continue;
                }
            };
            match serde_json::from_slice::<Marker>(&text) {
                Ok(marker) => {
                    marks.insert(id, marker.project);
                }
                Err(error) => {
                    tracing::warn!(marker = %path.display(), %error, "a factory marker cannot be parsed");
                }
            }
        }
    }
    marks
}

/// Whether `branch` is no ordinary branch name and must not reach a command: it is empty, starts
/// with `-`, holds `..`, or holds anything but letters, digits, `/`, `.`, `_` and `-`, as the
/// runner's `branchRefused` has it. Git itself refuses more names than this.
pub fn branch_refused(branch: &str) -> bool {
    branch.is_empty()
        || branch.starts_with('-')
        || branch.contains("..")
        || !branch
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'))
}

#[cfg(test)]
pub(crate) use crate::tail::STDERR_TAIL;
pub use crate::tail::stderr_tail;

async fn lacks(checkout: &Path, commit: &str) -> bool {
    let mut listed = crate::git_copy::git(checkout);
    crate::git_auth::only_local_remotes(&mut listed);
    listed.args(["ls-remote", "--quiet"]).arg(checkout);
    let mut held = crate::git_copy::git(checkout);
    held.args(["cat-file", "-e", commit]);
    crate::git_copy::run(listed, "the look at the checkout")
        .await
        .is_ok()
        && crate::git_copy::run(held, "the look for the commit in the checkout")
            .await
            .is_err()
}

/// Whether `sha` is a full object id: 40 or 64 lower case hex digits.
pub fn is_commit_id(sha: &str) -> bool {
    matches!(sha.len(), 40 | 64)
        && sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn clone_path(data: &Path, project: ProjectId) -> PathBuf {
    data.join("clones").join(format!("{project}.git"))
}

pub(crate) fn folder_in(data: &Path, body: &Workspace) -> PathBuf {
    let project = data.join("worktrees").join(body.project.to_string());
    let by_id = project.join(body.id.to_string());
    if !matches!(by_id.try_exists(), Ok(false)) || !legacy_able(&body.branch) {
        return by_id;
    }
    let legacy = project.join(&body.branch);
    if matches!(legacy.try_exists(), Ok(true)) {
        legacy
    } else {
        by_id
    }
}

/// Whether a folder `worktrees/<project>/<branch>` is one a P1 create could have made for a
/// workspace on `branch`: P1's folders were always [`safe_branch`] names.
fn legacy_able(branch: &str) -> bool {
    !branch.is_empty() && safe_branch(branch) == branch
}

/// `name` made into a git branch that is also one path part: letters and digits of any script,
/// `_`, `-` and single `.` are kept, anything else becomes `-`, a run of `-` becomes one, `-` and
/// `.` are cut from both ends, and the result is at most [`BRANCH_AT_MOST`] bytes. A name with
/// nothing left is `workspace`, and `HEAD`, which git keeps for itself, is `HEAD-workspace`.
pub fn safe_branch(name: &str) -> String {
    let mut branch = String::with_capacity(name.len());
    for c in name.chars() {
        let c = if c.is_alphanumeric() || matches!(c, '_' | '-' | '.') {
            c
        } else {
            '-'
        };
        if matches!(c, '-' | '.') && branch.ends_with(c) {
            continue;
        }
        branch.push(c);
    }
    branch.truncate(branch.floor_char_boundary(BRANCH_AT_MOST));
    let mut branch = branch.trim_matches(['-', '.']).to_owned();
    if let Some(stem) = branch.strip_suffix(".lock") {
        branch = format!("{stem}-lock");
    }
    match branch.as_str() {
        "" => "workspace".into(),
        "HEAD" => "HEAD-workspace".into(),
        _ => branch,
    }
}

/// `s` as a disk that ignores case compares it: each character upper-cased, then lower-cased,
/// so `Fix` and `fix`, a final sigma and a sigma, or a long s and an s, come out the same.
pub(crate) fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .collect()
}

/// This machine's workspaces.
pub struct Workspaces {
    inner: Arc<Inner>,
}

struct Inner {
    me: MachineId,
    store: Arc<Mutex<Store>>,
    terminals: Arc<Terminals>,
    data: PathBuf,
    git_within: Duration,
    read_within: Duration,
    gh_within: Duration,
    /// The program run to ask GitHub about a branch's pull request.
    gh: std::ffi::OsString,
    /// The program every git call runs.
    git: std::ffi::OsString,
    /// Where a factory project's GitHub token is read from, when there is a store to read.
    secrets: Option<Arc<dyn Secrets>>,
    /// One lock per project, held across every step that changes its clone or worktrees.
    projects: Mutex<HashMap<ProjectId, Arc<tokio::sync::Mutex<()>>>>,
    /// One lock per workspace, held by an archive and by a start for their whole work
    /// ([`Workspaces::locked`]). A workspace no one holds or waits for has none.
    lifecycle: Mutex<HashMap<WorkspaceId, Arc<tokio::sync::Mutex<()>>>>,
    /// The workspaces whose worktree an archive is removing, from just before it starts to
    /// after the record says archived ([`Removing`]).
    removing: Mutex<HashSet<WorkspaceId>>,
    deleting: Arc<Mutex<HashSet<WorkspaceId>>>,
    mounts: writable::MountsIn,
    /// The project of each workspace a factory marker of this machine names: read from the
    /// markers on disk at the start, then kept by [`Inner::mark`] and [`Inner::drop_marker`].
    factory: Mutex<HashMap<WorkspaceId, ProjectId>>,
    gateway_url: Option<String>,
    keys_mode: foundry_proto::factory::KeysMode,
    review_link: Option<PathBuf>,
    review_program: PathBuf,
    clock: Arc<dyn Clock>,
    #[cfg(test)]
    inherited: OnceLock<Vec<(String, String)>>,
    fetched: Mutex<HashMap<ProjectId, Fetched>>,
    downloads: Mutex<HashMap<ProjectId, download::Downloading>>,
    failing: Mutex<HashSet<ProjectId>>,
    ahead: Mutex<HashSet<ProjectId>>,
    ahead_slots: tokio::sync::Semaphore,
    kept: Mutex<HashMap<ProjectId, Kept>>,
    left: Mutex<HashMap<WorkspaceId, String>>,
    half_merged: Mutex<HashMap<WorkspaceId, Duration>>,
    terminal_closer: OnceLock<TerminalCloser>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepoRead {
    Read,
    NotByGit,
    NotByLogin(String),
    NotByStoredToken(String),
    StoredTokensUnread(String),
}

pub type TerminalCloser =
    Box<dyn Fn(TerminalId) -> BoxFuture<'static, Result<(), TerminalError>> + Send + Sync>;

impl Workspaces {
    /// The workspaces of machine `me`, with clones and worktrees under `data_dir` and setup
    /// run in `terminals`. Reads the factory markers under `data_dir` before it returns.
    pub fn new(
        me: MachineId,
        store: Arc<Mutex<Store>>,
        data_dir: &Path,
        terminals: Arc<Terminals>,
    ) -> Self {
        Self::with_git_within(me, store, data_dir, terminals, GIT_WITHIN)
    }

    pub fn data_dir(&self) -> &Path {
        &self.inner.data
    }

    fn with_git_within(
        me: MachineId,
        store: Arc<Mutex<Store>>,
        data_dir: &Path,
        terminals: Arc<Terminals>,
        git_within: Duration,
    ) -> Self {
        // Git reads a relative worktree path from the clone, not from here.
        let data = std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
        let factory = Mutex::new(read_marks(&data.join("worktrees")));
        Self {
            inner: Arc::new(Inner {
                me,
                store,
                terminals,
                data,
                git_within,
                read_within: READ_WITHIN,
                gh_within: pr::GH_WITHIN,
                gh: pr::gh(),
                git: "git".into(),
                secrets: None,
                projects: Mutex::default(),
                lifecycle: Mutex::default(),
                removing: Mutex::default(),
                deleting: Arc::default(),
                mounts: writable::system_mounts(),
                factory,
                gateway_url: None,
                keys_mode: foundry_proto::factory::KeysMode::Static,
                review_link: None,
                review_program: std::env::current_exe().unwrap_or_else(|_| "foundryd".into()),
                clock: crate::clock::system(),
                #[cfg(test)]
                inherited: OnceLock::new(),
                fetched: Mutex::default(),
                downloads: Mutex::default(),
                failing: Mutex::default(),
                ahead: Mutex::default(),
                ahead_slots: tokio::sync::Semaphore::new(FETCH_AHEAD_AT_ONCE),
                kept: Mutex::default(),
                left: Mutex::default(),
                half_merged: Mutex::default(),
                terminal_closer: OnceLock::new(),
            }),
        }
    }

    pub async fn can_read(
        &self,
        project: ProjectId,
        added: &foundry_proto::settings::SharedSettings,
    ) -> RepoRead {
        let credential = Credential::of(added, project, self.inner.me);
        let until = tokio::time::Instant::now() + self.inner.read_within;
        let unread = credential
            .login()
            .map_or(RepoRead::NotByGit, RepoRead::NotByLogin);
        let access = match tokio::time::timeout_at(until, self.inner.access(credential)).await {
            Ok(Ok(access)) => access,
            Ok(Err(WorkspaceError::NoToken(NoToken::Host { host, source }))) => {
                tracing::warn!(
                    "workspaces: a repo was not checked: the tokens stored for {host} could not \
                     be read: {source}"
                );
                return RepoRead::StoredTokensUnread(host);
            }
            _ => return unread,
        };
        let unread = match &access {
            Some(access) => access
                .service_token()
                .map_or(unread, |name| RepoRead::NotByStoredToken(name.to_owned())),
            None => RepoRead::NotByGit,
        };
        let Some(repo) = added.project(project).map(|p| p.repo.clone()) else {
            return unread;
        };
        let inner = self.inner.clone();
        let check = tokio::spawn(async move { inner.can_read(&repo, access, until).await });
        match tokio::time::timeout_at(until, check).await {
            Ok(Ok(true)) => RepoRead::Read,
            _ => unread,
        }
    }

    pub fn close_terminals_with(&self, closer: TerminalCloser) {
        let _ = self.inner.terminal_closer.set(closer);
    }

    pub fn with_gateway_url(mut self, url: Option<String>) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("set before the workspaces are shared")
            .gateway_url = url;
        self
    }

    pub fn with_keys_mode(mut self, mode: foundry_proto::factory::KeysMode) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("set before the workspaces are shared")
            .keys_mode = mode;
        self
    }

    pub fn with_review_link(mut self, link: Option<PathBuf>) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("set before the workspaces are shared")
            .review_link = link;
        self
    }

    pub(crate) async fn review_env(
        &self,
        token: &str,
    ) -> Result<Vec<(String, String)>, WorkspaceError> {
        self.inner.review_env(token).await
    }

    pub(crate) async fn write_review_request(
        &self,
        folder: &Path,
        review: ReviewSetup,
    ) -> Result<(), WorkspaceError> {
        self.inner.write_review_request(folder, review).await
    }

    pub(crate) fn review_program(&self) -> PathBuf {
        self.inner.review_program.clone()
    }

    #[cfg(test)]
    pub(crate) fn review_wiring(&self) -> (Option<&Path>, Option<&str>) {
        (
            self.inner.review_link.as_deref(),
            self.inner.gateway_url.as_deref(),
        )
    }

    /// The project workspace `id` was made for with a [`FactoryTag`], as its marker says, or
    /// `None` for a workspace made without one, one whose marker was removed, and one this
    /// machine knows nothing of. Answered from memory: the disk is not read.
    pub fn factory_project(&self, id: WorkspaceId) -> Option<ProjectId> {
        lock(&self.inner.factory).get(&id).copied()
    }

    /// These workspaces asking GitHub with the program at `gh` in place of `gh`.
    #[cfg(test)]
    pub(crate) fn with_gh(mut self, gh: &Path) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("set before the workspaces are shared")
            .gh = gh.into();
        self
    }

    #[cfg(test)]
    pub(crate) fn fetches_of(&self, project: ProjectId) -> u64 {
        self.inner.fetch_generation(project).unwrap_or(0)
    }

    #[cfg(test)]
    pub(crate) fn with_gh_within(mut self, within: Duration) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("set before the workspaces are shared")
            .gh_within = within;
        self
    }

    #[cfg(test)]
    fn with_mounts(mut self, mounts: writable::MountsIn) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("set before the workspaces are shared")
            .mounts = mounts;
        self
    }

    /// These workspaces running the program at `git` in place of `git`, for every git call.
    #[cfg(test)]
    pub(crate) fn with_git(mut self, git: &Path) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("set before the workspaces are shared")
            .git = git.into();
        self
    }

    /// These workspaces reading the GitHub tokens of factory projects from `secrets`. Without
    /// them, a create for a project whose factory is on fails with [`WorkspaceError::NoToken`].
    /// Set before the workspaces are shared.
    pub fn with_secrets(mut self, secrets: Arc<dyn Secrets>) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("set before the workspaces are shared")
            .secrets = Some(secrets);
        self
    }

    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("set before the workspaces are shared")
            .clock = clock;
        self
    }

    /// Makes a workspace of `project` named `name`, on a new branch from `base` on the
    /// project's remote, and starts its setup. Returns once the setup has started, not
    /// finished. [`WorkspaceError::SetupNotStarted`] and [`WorkspaceError::SetupNotRecorded`]
    /// mean the workspace was made all the same, with no setup running.
    /// The create finishes even when the caller stops waiting.
    pub async fn create(
        &self,
        project: ProjectId,
        base: &str,
        name: &str,
    ) -> Result<WorkspaceId, WorkspaceError> {
        let checkout = Checkout::NewBranch {
            base: base.to_owned(),
            branch: None,
        };
        self.create_with(project, name, checkout, Setup::Own, None)
            .await
    }

    /// Makes a workspace of `project` named `name` with the worktree `checkout` says and the
    /// setup `setup` says, and starts the setup. A branch the caller gives, or a commit, that
    /// is no plain name or full object id is refused before git runs. With a `factory` tag, a
    /// workspace this machine already made for the same tag and name, and not archived, is the
    /// answer, and nothing new is made. A same-tag create answers with the first workspace's id
    /// and ignores its own `checkout` and `setup`. When the first create had a setup due that no
    /// record names, the setup it resolved, as its marker holds it, is started and recorded; no
    /// terminal is ever adopted, so one the first create started and did not record, because
    /// the daemon stopped between the two, keeps running beside the new one and the record
    /// names only the new one.
    /// Returns once the setup has started, not finished, with the same errors as
    /// [`Workspaces::create`]. The create finishes even when the caller stops waiting.
    pub async fn create_with(
        &self,
        project: ProjectId,
        name: &str,
        checkout: Checkout,
        setup: Setup,
        factory: Option<FactoryTag>,
    ) -> Result<WorkspaceId, WorkspaceError> {
        self.create_as(project, name, checkout, setup, factory, None)
            .await
    }

    pub async fn create_as(
        &self,
        project: ProjectId,
        name: &str,
        checkout: Checkout,
        setup: Setup,
        factory: Option<FactoryTag>,
        login: Option<String>,
    ) -> Result<WorkspaceId, WorkspaceError> {
        let inner = self.inner.clone();
        let name = name.to_owned();
        tokio::spawn(async move {
            inner
                .create(
                    project,
                    &name,
                    checkout,
                    setup,
                    factory.as_ref(),
                    login,
                    LocalCommits::Logged,
                    false,
                )
                .await
        })
        .await?
    }

    pub async fn create_scheduled(
        &self,
        project: ProjectId,
        base: &str,
        name: &str,
    ) -> Result<WorkspaceId, WorkspaceError> {
        let inner = self.inner.clone();
        let name = name.to_owned();
        let checkout = Checkout::NewBranch {
            base: base.to_owned(),
            branch: None,
        };
        tokio::spawn(async move {
            inner
                .create(
                    project,
                    &name,
                    checkout,
                    Setup::Own,
                    None,
                    None,
                    LocalCommits::Logged,
                    true,
                )
                .await
        })
        .await?
    }

    pub async fn create_held(
        &self,
        project: ProjectId,
        name: &str,
        head: &str,
        others: Vec<String>,
        from: &Path,
    ) -> Result<WorkspaceId, WorkspaceError> {
        let inner = self.inner.clone();
        let (name, head, from) = (name.to_owned(), head.to_owned(), from.to_owned());
        tokio::spawn(async move {
            let commits = std::iter::once(head.clone()).chain(others);
            inner
                .hold_commits(project, commits.collect(), &from)
                .await?;
            inner
                .create(
                    project,
                    &name,
                    Checkout::Commit { sha: head },
                    Setup::None,
                    None,
                    None,
                    LocalCommits::Held,
                    false,
                )
                .await
        })
        .await?
    }

    pub async fn create_on_pull_request(
        &self,
        project: ProjectId,
        name: &str,
        branch: String,
    ) -> Result<WorkspaceId, WorkspaceError> {
        let inner = self.inner.clone();
        let name = name.to_owned();
        tokio::spawn(async move {
            inner
                .create(
                    project,
                    &name,
                    Checkout::Branch { name: branch },
                    Setup::Own,
                    None,
                    None,
                    LocalCommits::Refused,
                    false,
                )
                .await
        })
        .await?
    }

    pub async fn fetch_ahead(&self) {
        let mut every = tokio::time::interval(FETCH_AHEAD_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            drop(self.inner.fetch_ahead_round().await);
        }
    }

    pub async fn restore(
        &self,
        id: WorkspaceId,
        folder: Option<String>,
    ) -> Result<Restored, WorkspaceError> {
        let inner = self.inner.clone();
        self.locked(
            id,
            async move { inner.restore(id, folder, None, None).await },
        )
        .await
    }

    pub async fn restore_at(
        &self,
        id: WorkspaceId,
        folder: Option<String>,
        head: String,
    ) -> Result<Restored, WorkspaceError> {
        let inner = self.inner.clone();
        self.locked(id, async move {
            inner.restore(id, folder, Some(&head), None).await
        })
        .await
    }

    pub async fn restore_at_as(
        &self,
        id: WorkspaceId,
        folder: Option<String>,
        head: String,
        name: String,
    ) -> Result<Restored, WorkspaceError> {
        let inner = self.inner.clone();
        self.locked(id, async move {
            inner.restore(id, folder, Some(&head), Some(name)).await
        })
        .await
    }

    /// Closes the workspace's terminals, removes its worktree and its files folder
    /// ([`Workspaces::keep_file`]) and keeps its branch. Unless
    /// `force`, refuses with [`WorkspaceError::Dirty`] while there is uncommitted or unpushed
    /// work or a checked-out submodule, or while its folder is detached (there, but no worktree
    /// git lists), and changes nothing; `force` deletes a detached folder outright, as git
    /// cannot remove it. Work that appears while the
    /// terminals close is refused with [`WorkspaceError::Dirty`] too, and then the terminals are
    /// already closed. The archive finishes even when the caller stops waiting, and holds the
    /// workspace's lifecycle lock throughout, so no [`Workspaces::start_in`] runs beside it.
    ///
    /// It knows no sessions, so its unforced form never refuses for a factory session that runs
    /// in the workspace, and closes it. An archive a person asks for goes through
    /// [`Workspaces::archive_unless_running`], as the archive route does.
    pub async fn archive(&self, id: WorkspaceId, force: bool) -> Result<(), WorkspaceError> {
        self.archive_unless_running(id, force, Vec::new).await
    }

    /// [`Workspaces::archive`], where an unforced archive is also refused with
    /// [`WorkspaceError::Dirty`], naming them in [`Dirty::factory_sessions`], while factory
    /// sessions run in the workspace, and closes and removes nothing. `running` gives the
    /// factory sessions of every project that run on this machine
    /// ([`Sessions::all_factory_sessions`](crate::sessions::Sessions::all_factory_sessions)),
    /// not only the workspace's project's, since a start names its project apart from its
    /// workspace; of them, those that still run in this workspace ([`Record::runs_in`](foundry_proto::record::Record::runs_in), which the factory start route
    /// reads too) hold it up. It is asked under the workspace's lifecycle lock, which a factory start
    /// holds too, so no start lands between the look and the close. A forced archive does not
    /// ask it.
    pub async fn archive_unless_running(
        &self,
        id: WorkspaceId,
        force: bool,
        running: impl FnOnce() -> Vec<SessionId> + Send + 'static,
    ) -> Result<(), WorkspaceError> {
        let inner = self.inner.clone();
        self.locked(
            id,
            async move { inner.archive(id, force, running, None).await },
        )
        .await
    }

    /// Runs `write` on live workspace `id`'s files folder, `<data_dir>/files/<id>/`, which is
    /// outside its worktree, and gives back what it returns. An archive waits for a write under
    /// way, then removes the folder with what was written; a write that comes after the archive
    /// is [`WorkspaceError::Unknown`], so it never makes the folder again with nothing left to
    /// remove it. The write finishes, and the archive goes on waiting for it, even when the
    /// caller stops waiting.
    pub async fn keep_file<F, W>(
        &self,
        id: WorkspaceId,
        write: F,
    ) -> Result<io::Result<PathBuf>, WorkspaceError>
    where
        F: FnOnce(PathBuf) -> W + Send + 'static,
        W: Future<Output = io::Result<PathBuf>> + Send + 'static,
    {
        let inner = self.inner.clone();
        self.locked(id, async move {
            inner.live(id).await?;
            Ok(write(inner.files(id)).await)
        })
        .await
    }

    #[cfg(test)]
    fn set_inherited(&self, vars: &[(&str, &str)]) {
        let vars = vars
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        let _ = self.inner.inherited.set(vars);
    }

    pub(crate) async fn shell_env(&self, id: WorkspaceId, folder: &Path) -> Vec<(String, String)> {
        self.inner
            .in_the_queue(id, folder, (Place::Person, None), Vec::new())
            .await
    }

    /// Runs `start` with the worktree of live workspace `id`, to start a shell or session in it,
    /// holding the workspace's lifecycle lock for the whole start, so it never lands while the
    /// workspace is archived. A start queued behind an archive finds the workspace gone:
    /// [`WorkspaceError::Unknown`]. The start finishes even when the caller stops waiting.
    pub async fn start_in<T, E, F, Fut>(&self, id: WorkspaceId, start: F) -> Result<T, E>
    where
        F: FnOnce(PathBuf) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, E>> + Send + 'static,
        T: Send + 'static,
        E: From<WorkspaceError> + Send + 'static,
    {
        let inner = self.inner.clone();
        self.locked(id, async move {
            let body = inner.live(id).await?;
            start(inner.folder(&body).await).await
        })
        .await
    }

    pub async fn fetch_unless_held(
        &self,
        project: ProjectId,
        sha: &str,
    ) -> Result<(), WorkspaceError> {
        if !is_commit_id(sha) {
            return Err(WorkspaceError::NotACommitId(sha.to_owned()));
        }
        let inner = self.inner.clone();
        let sha = sha.to_owned();
        tokio::spawn(async move { inner.fetch_unless_held(project, &sha).await }).await?
    }

    pub async fn head_commit(&self, project: ProjectId) -> Result<String, WorkspaceError> {
        let inner = self.inner.clone();
        tokio::spawn(async move { inner.head_commit(project).await }).await?
    }

    pub async fn fetch_base(&self, workspace: WorkspaceId, sha: &str) -> Result<(), String> {
        let Some(project) = self.factory_project(workspace) else {
            return Err("the workspace is not the factory's".to_owned());
        };
        self.fetch_unless_held(project, sha)
            .await
            .map_err(|error| crate::secrets::redact(&error.to_string()))
    }

    /// The folder of a live workspace's worktree. It takes no lock, so it is for tests only: a
    /// start goes through [`Workspaces::start_in`].
    #[cfg(test)]
    pub(crate) async fn worktree(&self, id: WorkspaceId) -> Result<PathBuf, WorkspaceError> {
        let body = self.inner.live(id).await?;
        Ok(self.inner.folder(&body).await)
    }

    /// Runs `work` holding workspace `id`'s lifecycle lock, on a task of its own, so the lock is
    /// held until the work ends even when the caller stops waiting. Work that panics or is
    /// stopped with the runtime is [`WorkspaceError::Interrupted`].
    async fn locked<T, E>(
        &self,
        id: WorkspaceId,
        work: impl Future<Output = Result<T, E>> + Send + 'static,
    ) -> Result<T, E>
    where
        T: Send + 'static,
        E: From<WorkspaceError> + Send + 'static,
    {
        let (lock, user) = {
            let mut locks = lock(&self.inner.lifecycle);
            let held = Arc::clone(locks.entry(id).or_default());
            let user = User {
                inner: Arc::clone(&self.inner),
                id,
                lock: Some(Arc::clone(&held)),
            };
            (held, user)
        };
        let task = tokio::spawn(async move {
            // Dropped in the reverse order: the guard first, then the user.
            let _user = user;
            let _held = lock.lock_owned().await;
            work.await
        });
        match task.await {
            Ok(result) => result,
            Err(error) => Err(WorkspaceError::from(error).into()),
        }
    }

    /// Deals with each worktree under `worktrees/<project>/`, for each project in the shared
    /// settings, that no live workspace record in the store names, whatever left it: a create
    /// that died before writing its record leaves one. One that passes the checks of an
    /// unforced archive and holds no file git ignores, which such a create never leaves, is
    /// removed without `--force` and its branch kept; any other, or one git will not remove, is
    /// left as it is and logged with what holds it. One named only by another owner's record is
    /// left and logged too. A worktree whose folder is gone is checked by the `HEAD` git keeps
    /// for it. Branches are never touched. A store that cannot be read skips the sweep, and a
    /// clone that cannot be read or whose worktrees cannot be listed is passed over, each with
    /// a log line. After [`SWEEP_WITHIN`] in all it stops where it is, says which clone it
    /// stopped in, and leaves the rest for the next start.
    /// It first deletes the index copies of reads a stopped daemon left ([`READS`]), then
    /// settles what an archive moved aside and did not finish with
    /// ([`Workspaces::settle_removing`]), within the same deadline. It also removes the `files/`
    /// folder of each workspace whose record is archived, and never one that has no record.
    pub async fn sweep(&self) -> Result<(), WorkspaceError> {
        self.inner.sweep(SWEEP_WITHIN).await
    }
}

/// What a create is to make, once its checks have passed.
enum Plan {
    /// A new branch `branch` at `start`, from the remote branch `base`.
    New {
        branch: String,
        start: String,
        base: String,
    },
    /// The branch `branch` at `target`, `origin`'s, where `was` is where a local branch of that
    /// name stood, if there was one.
    Existing {
        branch: String,
        target: String,
        was: Option<String>,
    },
    /// No branch, at the commit `sha`.
    Detached { sha: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LocalCommits {
    Held,
    Logged,
    Refused,
}

fn and_more(more: usize) -> String {
    match more {
        0 => String::new(),
        more => format!(", and {more} more"),
    }
}

/// A branch a create made or moved: what undo needs to take it back.
struct Branched {
    reference: String,
    /// Where this create put it.
    made_at: String,
    /// Where it stood before, when it was there before.
    was: Option<String>,
}

/// One holder or waiter of a workspace's lifecycle lock. When the last one goes, its work
/// panicking included, the lock is dropped from the map.
struct User {
    inner: Arc<Inner>,
    id: WorkspaceId,
    lock: Option<Arc<tokio::sync::Mutex<()>>>,
}

impl Drop for User {
    fn drop(&mut self) {
        let mut locks = lock(&self.inner.lifecycle);
        // Users are made under the map's lock, and a user's guard is dropped before the user,
        // so the last user out sees the map's own clone as the only one left.
        self.lock = None;
        if locks
            .get(&self.id)
            .is_some_and(|held| Arc::strong_count(held) == 1)
        {
            locks.remove(&self.id);
        }
    }
}

impl Inner {
    /// The folder that keeps the files sent to workspace `id`, outside its worktree.
    fn files(&self, id: WorkspaceId) -> PathBuf {
        self.data.join(FILES).join(id.to_string())
    }

    fn marker_path(&self, project: ProjectId, id: WorkspaceId) -> PathBuf {
        self.project_folder(project).join(format!("{id}.factory"))
    }

    /// Removes the marker of workspace `id`; one that cannot be removed is logged with `left`,
    /// what it left behind.
    /// Either way it no longer answers [`Workspaces::factory_project`].
    async fn drop_marker(&self, project: ProjectId, id: WorkspaceId, left: &str) {
        lock(&self.factory).remove(&id);
        if let Err(e) =
            crate::removal::gone(tokio::fs::remove_file(self.marker_path(project, id)).await)
        {
            tracing::warn!(workspace = %id, error = %e, "{left}");
        }
    }

    fn clone_path(&self, project: ProjectId) -> PathBuf {
        clone_path(&self.data, project)
    }

    /// The folder of a project's worktrees and markers, `worktrees/<project>`.
    fn project_folder(&self, project: ProjectId) -> PathBuf {
        self.data.join("worktrees").join(project.to_string())
    }

    /// Where a P1 create made the worktree of `branch`: `worktrees/<project>/<branch>`.
    fn legacy_folder(&self, project: ProjectId, branch: &str) -> PathBuf {
        self.project_folder(project).join(branch)
    }

    /// Where a create makes the worktree of workspace `id`.
    fn id_folder(&self, project: ProjectId, id: WorkspaceId) -> PathBuf {
        self.legacy_folder(project, &id.to_string())
    }

    /// The folder of a workspace's worktree: the one named by its id, unless that is not there
    /// and the one P1 named by its branch is. P1's folders were always [`safe_branch`] names,
    /// so a branch that is not one never names a folder, and cannot lead out of the project's.
    async fn folder(&self, body: &Workspace) -> PathBuf {
        let (data, owned) = (self.data.clone(), body.clone());
        tokio::task::spawn_blocking(move || folder_in(&data, &owned))
            .await
            .unwrap_or_else(|_| self.id_folder(body.project, body.id))
    }

    fn lock(&self, project: ProjectId) -> Arc<tokio::sync::Mutex<()>> {
        lock(&self.projects).entry(project).or_default().clone()
    }

    async fn source_of(
        &self,
        project: ProjectId,
        login: Option<String>,
    ) -> Result<(String, Credential), WorkspaceError> {
        let me = self.me;
        let (repo, credential) = self
            .with_store(move |store| {
                let settings = store.settings_shared()?;
                let credential = carried_logins(&settings, project, me, login);
                Ok(settings
                    .project(project)
                    .map(|p| (p.repo.clone(), credential)))
            })
            .await?
            .ok_or(WorkspaceError::UnknownProject(project))?;
        Ok((repo, credential?))
    }

    async fn hold_commits(
        &self,
        project: ProjectId,
        commits: Vec<String>,
        from: &Path,
    ) -> Result<(), WorkspaceError> {
        if let Some(wrong) = commits.iter().find(|sha| !is_commit_id(sha)) {
            return Err(WorkspaceError::NotACommitId(wrong.clone()));
        }
        let (repo, _) = self.source_of(project, None).await?;
        let lock = self.lock(project);
        let _held = lock.lock().await;
        let clone = self.clone_for(project, &repo).await?;
        for sha in commits {
            let commit = format!("{sha}^{{commit}}");
            if self.rev(&clone, &commit).await?.is_some() {
                continue;
            }
            let fetch = crate::git_copy::fetch_command(&clone, from, &sha, &sha);
            let fetched = crate::git_copy::run(fetch, "the fetch from the checkout").await;
            if self.rev(&clone, &commit).await?.is_some() {
                continue;
            }
            return Err(match fetched {
                Err(why) if !lacks(from, &commit).await => WorkspaceError::CheckoutUnread {
                    sha,
                    checkout: from.to_path_buf(),
                    why,
                },
                _ => WorkspaceError::UnknownCommitId(sha),
            });
        }
        Ok(())
    }

    async fn fetch_unless_held(&self, project: ProjectId, sha: &str) -> Result<(), WorkspaceError> {
        let inner = self;
        let commit = format!("{sha}^{{commit}}");
        let clone = inner.clone_path(project);
        if tokio::fs::try_exists(&clone).await? && inner.rev(&clone, &commit).await?.is_some() {
            return Ok(());
        }
        let (repo, credential) = inner.source_of(project, None).await?;
        let lock = inner.lock(project);
        let _held = lock.lock().await;
        let clone = inner.clone_for(project, &repo).await?;
        if inner.rev(&clone, &commit).await?.is_some() {
            return Ok(());
        }
        let auth = inner.access(credential).await?;
        let started = inner.clock.now();
        let landed = inner.fetch(project, &repo, &clone, auth.as_ref()).await?;
        inner.record_fetch(project, &repo, started, None, landed);
        match inner.rev(&clone, &commit).await? {
            Some(_) => Ok(()),
            None => Err(WorkspaceError::UnknownCommitId(sha.to_owned())),
        }
    }

    async fn head_commit(&self, project: ProjectId) -> Result<String, WorkspaceError> {
        let (repo, credential) = self.source_of(project, None).await?;
        let lock = self.lock(project);
        let _held = lock.lock().await;
        let clone = self.clone_for(project, &repo).await?;
        let auth = self.access(credential).await?;
        let started = self.clock.now();
        let landed = self.fetch(project, &repo, &clone, auth.as_ref()).await?;
        self.record_fetch(project, &repo, started, None, landed);
        let branch = self
            .asked_default(project, &repo, &clone, auth.as_ref())
            .await?;
        self.rev(&clone, &format!("refs/remotes/origin/{branch}^{{commit}}"))
            .await?
            .ok_or(WorkspaceError::UnknownCommitId(branch))
    }

    async fn fetch_ahead_round(self: &Arc<Self>) -> Vec<tokio::task::JoinHandle<()>> {
        let me = self.me;
        let projects = match self
            .with_store(move |store| {
                let settings = store.settings()?;
                Ok(settings
                    .projects
                    .iter()
                    .map(|p| (p.id, p.repo.clone(), Credential::of(&settings, p.id, me)))
                    .collect::<Vec<_>>())
            })
            .await
        {
            Ok(projects) => projects,
            Err(e) => {
                tracing::warn!(error = %e, "the projects to fetch could not be read");
                return Vec::new();
            }
        };
        let mut tasks = Vec::new();
        let mut cloned = HashSet::new();
        for (project, repo, credential) in projects {
            let clone = self.clone_path(project);
            if !matches!(tokio::fs::try_exists(&clone).await, Ok(true)) {
                continue;
            }
            cloned.insert(project);
            if !lock(&self.ahead).insert(project) {
                continue;
            }
            let inner = self.clone();
            tasks.push(tokio::spawn(async move {
                let slot = inner.ahead_slots.acquire().await;
                let fetched = inner.fetch_ahead_of(project, &repo, &clone, credential).await;
                drop(slot);
                match fetched {
                    Ok(()) => {
                        lock(&inner.failing).remove(&project);
                    }
                    Err(e) => {
                        if lock(&inner.failing).insert(project) {
                            tracing::warn!(
                                %project,
                                error = %e,
                                "a background fetch failed; creates fetch for themselves until one succeeds"
                            );
                        }
                    }
                }
                lock(&inner.ahead).remove(&project);
            }));
        }
        self.drop_kept_except(&cloned).await;
        tasks
    }

    async fn drop_kept_except(&self, cloned: &HashSet<ProjectId>) {
        lock(&self.kept).retain(|project, _| cloned.contains(project));
        let wanted: HashSet<String> = cloned
            .iter()
            .map(|project| format!("{project}-ahead.objects"))
            .collect();
        let Ok(mut entries) = tokio::fs::read_dir(self.data.join("fetches")).await else {
            return;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with("-ahead.objects")
                && !wanted.contains(&name)
                && let Err(e) = remove_any(&entry.path()).await
            {
                tracing::warn!(path = %entry.path().display(), error = %e, "kept fetch objects could not be removed");
            }
        }
    }

    async fn fetch_ahead_of(
        &self,
        project: ProjectId,
        repo: &str,
        clone: &Path,
        credential: Credential,
    ) -> Result<(), WorkspaceError> {
        let auth = self.access(credential).await?;
        if self.origin_url(clone).await? != repo {
            return Ok(());
        }
        let generation = self.fetch_generation(project);
        let stem = format!("{project}-ahead");
        let kept = self.data.join("fetches").join(format!("{stem}.objects"));
        let carried = lock(&self.kept)
            .remove(&project)
            .filter(|k| k.repo == repo)
            .map(|k| k.refs);
        self.in_fetch_repo(&stem, async |staging: &Path| {
            let carried = match &carried {
                Some(refs) => self.carry_into(staging, &kept, refs).await?,
                None => {
                    remove_any(&kept).await?;
                    false
                }
            };
            let before = self.tracked(clone).await?;
            if !carried {
                if lock(&self.failing).contains(&project) {
                    self.remote_head(staging, repo, auth.as_ref()).await?;
                }
                if let Err(e) = self.borrow_from(staging, clone, &before).await {
                    tracing::warn!(
                        %project,
                        error = %e,
                        "a clone could not lend its objects to its background fetch, which downloads the repo in full"
                    );
                }
            }
            let started = self.clock.now();
            let (after, default) = self.download_ahead(staging, repo, auth.as_ref()).await?;
            let project_lock = self.lock(project);
            let held = project_lock.lock().await;
            let landing = async {
                if self.fetch_generation(project) == generation
                    && self.origin_url(clone).await? == repo
                {
                    self.land_moved(clone, staging, &before, &after).await?;
                    if let Some(branch) = &default {
                        self.point_origin_head(clone, branch).await?;
                    }
                    let landed = self
                        .tracked(clone)
                        .await?
                        .into_iter()
                        .filter(|(reference, at)| after.get(reference) == Some(at))
                        .collect();
                    self.record_fetch(project, repo, started, default, landed);
                }
                Ok(())
            }
            .await;
            drop(held);
            self.keep_from(staging, &kept).await?;
            lock(&self.kept).insert(
                project,
                Kept {
                    repo: repo.to_owned(),
                    refs: after,
                },
            );
            landing
        })
        .await
    }

    fn fetched_recently(&self, project: ProjectId, repo: &str) -> Option<Fetched> {
        let now = self.clock.now();
        lock(&self.fetched)
            .get(&project)
            .filter(|f| f.repo == repo && now.saturating_sub(f.at) < FETCHED_FRESH_FOR)
            .cloned()
    }

    fn fetch_generation(&self, project: ProjectId) -> Option<u64> {
        lock(&self.fetched).get(&project).map(|f| f.generation)
    }

    fn record_fetch(
        &self,
        project: ProjectId,
        repo: &str,
        at: Duration,
        default: Option<String>,
        landed: BTreeMap<String, String>,
    ) {
        let mut fetched = lock(&self.fetched);
        let old = fetched.remove(&project);
        let generation = old.as_ref().map_or(1, |f| f.generation + 1);
        let default = match default {
            Some(branch) => Some((branch, at)),
            None => old.filter(|f| f.repo == repo).and_then(|f| f.default),
        };
        fetched.insert(
            project,
            Fetched {
                repo: repo.to_owned(),
                at,
                default,
                generation,
                landed,
            },
        );
    }

    async fn asked_default(
        &self,
        project: ProjectId,
        repo: &str,
        clone: &Path,
        auth: Option<&Access>,
    ) -> Result<String, WorkspaceError> {
        let branch = self.default_branch(project, repo, clone, auth).await?;
        let now = self.clock.now();
        if let Some(f) = lock(&self.fetched).get_mut(&project)
            && f.repo == repo
        {
            f.default = Some((branch.clone(), now));
        }
        Ok(branch)
    }

    fn fresh_default(&self, fetched: &Fetched) -> Option<String> {
        let now = self.clock.now();
        fetched
            .default
            .as_ref()
            .filter(|(_, at)| now.saturating_sub(*at) < FETCHED_FRESH_FOR)
            .map(|(branch, _)| branch.clone())
    }

    /// The body of workspace `id` when it is one of this machine's and not archived.
    async fn live(&self, id: WorkspaceId) -> Result<Workspace, WorkspaceError> {
        let me = self.me;
        self.with_store(move |store| {
            Ok(store
                .workspace(id)?
                .filter(|r| r.owner == me && !r.deleted)
                .map(|r| r.body))
        })
        .await?
        .ok_or(WorkspaceError::Unknown(id))
    }

    /// The terminals of workspace `id` that are not closed.
    async fn terminals_of(&self, id: WorkspaceId) -> Result<Vec<TerminalId>, WorkspaceError> {
        let me = self.me;
        self.with_store(move |store| {
            Ok(store
                .terminals_in(me, id)?
                .into_iter()
                .filter(|r| !r.deleted)
                .map(|r| r.body.id)
                .collect())
        })
        .await
    }

    /// Writes the first record of a workspace this machine made, once the shared settings, read
    /// under the same lock of the store, still hold its project; else writes nothing and fails
    /// with [`WorkspaceError::UnknownProject`]. A remove numbered on this machine therefore
    /// lands before the check, which sees it, or after the record, which the acting machine
    /// counts once it has it.
    async fn write_new(&self, body: Workspace) -> Result<(), WorkspaceError> {
        let me = self.me;
        let project = body.project;
        let written = self
            .with_store(move |store| {
                if !holds_project(store, project)? {
                    return Ok(false);
                }
                store.write_own(|version| {
                    AnyRecord::Workspace(Record {
                        owner: me,
                        version,
                        deleted: false,
                        body,
                    })
                })?;
                Ok(true)
            })
            .await?;
        if written {
            Ok(())
        } else {
            Err(WorkspaceError::UnknownProject(project))
        }
    }

    async fn live_branches(&self, project: ProjectId) -> Result<Vec<String>, WorkspaceError> {
        let me = self.me;
        self.with_store(move |store| {
            Ok(store
                .live_workspaces()?
                .into_iter()
                .filter(|r| r.owner == me && r.body.project == project)
                .map(|r| r.body.branch)
                .filter(|branch| !branch.is_empty())
                .collect())
        })
        .await
    }

    async fn write(&self, body: Workspace, deleted: bool) -> Result<(), WorkspaceError> {
        let me = self.me;
        self.with_store(move |store| {
            store.write_own(|version| {
                AnyRecord::Workspace(Record {
                    owner: me,
                    version,
                    deleted,
                    body,
                })
            })?;
            Ok(())
        })
        .await
    }

    fn inherited(&self, name: &str) -> Option<String> {
        #[cfg(test)]
        if let Some(vars) = self.inherited.get() {
            return vars
                .iter()
                .find(|(var, _)| var == name)
                .map(|(_, value)| value.clone());
        }
        std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
    }

    async fn in_the_queue(
        &self,
        id: WorkspaceId,
        folder: &Path,
        (place, run): (Place, Option<RunId>),
        env: Vec<(String, String)>,
    ) -> Vec<(String, String)> {
        let turn = self
            .with_store(move |store| Ok(Turn::read(store, place, id, run.as_ref())))
            .await;
        Terminal {
            home: self.data.clone(),
            folder: folder.to_path_buf(),
            turn: Turn::or_now(place, turn),
            env,
            may_wrap: true,
            inherited: terminal::inherited(|name| self.inherited(name)),
        }
        .environment()
        .await
    }

    async fn with_store<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Store) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, WorkspaceError> {
        Ok(SharedStore::from(self.store.clone()).run(f).await?)
    }
}

/// The setup to run in a new worktree, as the argv of its terminal: the `factory.provision`
/// commands of its `.dw/config.yml`, or a setup that fails saying why the file could not be
/// read. `None` when there is no file or no command in it.
async fn setup(worktree: &Path) -> Option<Vec<String>> {
    let unreadable = |e: &dyn fmt::Display| {
        let reason = format!(".dw/config.yml could not be read: {e}");
        sh(SETUP_UNREADABLE, [reason])
    };
    let text = match tokio::fs::read_to_string(worktree.join(".dw").join("config.yml")).await {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => return Some(unreadable(&e)),
    };
    match provision_of(&text) {
        Ok(provision) if !provision.is_empty() => Some(sh(SETUP, provision)),
        Ok(_) => None,
        Err(e) => Some(unreadable(&e)),
    }
}

pub fn provision_of(text: &str) -> Result<Vec<String>, serde_yaml_ng::Error> {
    #[derive(Deserialize)]
    struct Checkout {
        factory: Option<FactoryBlock>,
    }
    #[derive(Deserialize)]
    struct FactoryBlock {
        #[serde(default)]
        provision: Vec<String>,
    }

    let checkout: Checkout = serde_yaml_ng::from_str(text)?;
    Ok(checkout
        .factory
        .map(|block| block.provision)
        .unwrap_or_default())
}

/// One worktree as `git worktree list --porcelain` gives it.
struct Listed {
    path: PathBuf,
    /// The commit git keeps as its `HEAD`; a bare clone has none.
    head: Option<String>,
    /// The branch it has checked out; none when its `HEAD` is detached.
    branch: Option<String>,
}

impl Listed {
    fn folder_of(&self, project: ProjectId) -> Option<&str> {
        let parent = self.path.parent()?;
        let ours = parent.file_name() == Some(OsStr::new(&project.to_string()))
            && parent.parent()?.file_name() == Some(OsStr::new("worktrees"));
        if !ours {
            return None;
        }
        self.path.file_name()?.to_str()
    }
}

/// Each worktree in the output of `git worktree list --porcelain`, one field per line. `-z`
/// would need git 2.36. The paths that matter end in `<project>/<folder>`, a workspace's id or
/// P1's branch, and neither part can hold a line break.
fn worktrees_in(list: &str) -> Vec<Listed> {
    let mut found: Vec<Listed> = Vec::new();
    for field in list.lines() {
        if let Some(path) = field.strip_prefix("worktree ") {
            found.push(Listed {
                path: PathBuf::from(path),
                head: None,
                branch: None,
            });
        } else if let Some(listed) = found.last_mut() {
            if let Some(head) = field.strip_prefix("HEAD ") {
                listed.head = Some(head.to_owned());
            } else if let Some(branch) = field.strip_prefix("branch refs/heads/") {
                listed.branch = Some(branch.to_owned());
            }
        }
    }
    found
}

/// Whether `a` and `b` are one folder on disk, however each is spelled. `false` when either
/// cannot be read.
async fn same_folder(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    match (tokio::fs::metadata(a).await, tokio::fs::metadata(b).await) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

/// Removes what is at `path`, a folder, a file or a link, as it is; nothing there is no error.
async fn remove_any(path: &Path) -> io::Result<()> {
    crate::removal::gone(match tokio::fs::symlink_metadata(path).await {
        Ok(meta) if meta.is_dir() => tokio::fs::remove_dir_all(path).await,
        Ok(_) => tokio::fs::remove_file(path).await,
        Err(e) => Err(e),
    })
}

/// Deletes `folder`, an archived workspace's folder of `files/`, in the
/// background. One that cannot be deleted is logged and stays where it is for the next
/// start to try again.
fn delete_in_background(folder: PathBuf) {
    tokio::spawn(async move {
        if let Err(error) = remove_any(&folder).await {
            tracing::warn!(
                folder = %folder.display(),
                %error,
                "an archived workspace's files folder could not be deleted; the next start tries again"
            );
        }
    });
}

/// `/bin/sh` running `script` with `args` as its positional parameters, so no argument is
/// ever parsed as shell.
fn sh(script: &str, args: impl IntoIterator<Item = String>) -> Vec<String> {
    ["/bin/sh", "-c", script, "setup"]
        .into_iter()
        .map(str::to_owned)
        .chain(args)
        .collect()
}

/// Marks a workspace's worktree as being removed until dropped. An archive holds it from just
/// before it removes the worktree until its record says archived, so a read that overlaps any of
/// that, which takes no lock, can tell its result is of a worktree half removed.
struct Removing<'a> {
    inner: &'a Inner,
    id: WorkspaceId,
}

impl<'a> Removing<'a> {
    fn mark(inner: &'a Inner, id: WorkspaceId) -> Self {
        lock(&inner.removing).insert(id);
        Removing { inner, id }
    }
}

impl Drop for Removing<'_> {
    fn drop(&mut self) {
        lock(&self.inner.removing).remove(&self.id);
    }
}

impl Inner {
    fn removing(&self, id: WorkspaceId) -> bool {
        lock(&self.removing).contains(&id)
    }
}

const ONE_WORKER_PER_CORE: &str = "checkout.workers=0";

fn as_worktree(error: WorkspaceError) -> WorkspaceError {
    match error {
        WorkspaceError::Git {
            command: "-c",
            stderr,
        } => WorkspaceError::Git {
            command: "worktree",
            stderr,
        },
        error => error,
    }
}

fn holds_project(store: &mut Store, project: ProjectId) -> Result<bool, StoreError> {
    Ok(store.settings_shared()?.project(project).is_some())
}

pub(crate) fn review_checkout(link: &Path) -> Option<PathBuf> {
    let folder = std::fs::canonicalize(link).ok()?;
    if !folder.is_dir() {
        return None;
    }
    let checkout = folder.parent()?.parent()?;
    checkout
        .join("review_gate")
        .join("__main__.py")
        .is_file()
        .then(|| checkout.to_path_buf())
}

/// [`Workspaces::factory_project`]: what it answers, from memory, for workspaces made with a
/// factory tag and without, and after a restart, an archive or a failed create.
#[cfg(test)]
mod factory_project {
    use std::process::Command;

    use foundry_proto::settings::Project;

    use super::*;
    use crate::test_log::Logged;

    /// A machine's data folder, a store with one project whose remote has a `main`, and
    /// the workspaces of the machine over them, with no holder: no setup ever runs.
    struct Fixture {
        data: tempfile::TempDir,
        _remotes: tempfile::TempDir,
        me: MachineId,
        store: Arc<Mutex<Store>>,
        project: ProjectId,
        workspaces: Workspaces,
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args([
                "-c",
                "user.name=Foundry Test",
                "-c",
                "user.email=test@foundry.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }

    impl Fixture {
        fn new() -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let store = Arc::new(Mutex::new(
                Store::open(data.path().join("foundry.db")).unwrap(),
            ));
            let remotes = tempfile::tempdir().unwrap();
            git(remotes.path(), &["init", "-q", "--bare", "remote.git"]);
            git(remotes.path(), &["clone", "-q", "remote.git", "src"]);
            let src = remotes.path().join("src");
            std::fs::write(src.join("README.md"), "hello\n").unwrap();
            git(&src, &["add", "README.md"]);
            git(&src, &["commit", "-q", "-m", "first"]);
            git(&src, &["push", "-q", "origin", "main"]);
            let project = ProjectId::random();
            {
                let mut store = store.lock().unwrap();
                let mut settings = store.settings().unwrap();
                settings.seq += 1;
                settings.projects.push(Project {
                    id: project,
                    name: "demo".into(),
                    repo: remotes
                        .path()
                        .join("remote.git")
                        .to_string_lossy()
                        .into_owned(),
                    login: None,
                });
                assert!(store.apply_settings(settings).unwrap());
            }
            let workspaces = Self::workspaces_over(me, &store, data.path());
            Self {
                data,
                _remotes: remotes,
                me,
                store,
                project,
                workspaces,
            }
        }

        fn workspaces_over(me: MachineId, store: &Arc<Mutex<Store>>, data: &Path) -> Workspaces {
            let terminals = Arc::new(Terminals::new(
                me,
                store.clone(),
                data,
                data.join("no-holder"),
            ));
            Workspaces::new(me, store.clone(), data, terminals)
        }

        /// New workspaces of this machine over the same data folder and store, as a daemon
        /// started again makes them.
        fn restarted(&self) -> Workspaces {
            Self::workspaces_over(self.me, &self.store, self.data.path())
        }

        /// A workspace named `name`, made with `tag`.
        async fn make(&self, name: &str, tag: Option<FactoryTag>) -> WorkspaceId {
            self.workspaces
                .create_with(
                    self.project,
                    name,
                    Checkout::NewBranch {
                        base: "main".into(),
                        branch: None,
                    },
                    Setup::None,
                    tag,
                )
                .await
                .unwrap()
        }

        fn worktrees(&self) -> PathBuf {
            self.data.path().join("worktrees")
        }
    }

    fn tag(project: ProjectId) -> Option<FactoryTag> {
        Some(FactoryTag {
            project,
            run: "o/r#1".into(),
        })
    }

    fn marker_text(project: ProjectId) -> String {
        format!(r#"{{"project":"{project}","run":"o/r#1","name":"w"}}"#)
    }

    #[tokio::test]
    async fn a_workspace_made_with_a_factory_tag_answers_the_tags_project_and_one_made_without_none()
     {
        let fixture = Fixture::new();
        // The tag's project, which the marker holds, not the workspace's.
        let tagged_for = ProjectId::random();
        let made = fixture.make("fix login", tag(tagged_for)).await;
        let plain = fixture.make("mine", None).await;

        assert_eq!(fixture.workspaces.factory_project(made), Some(tagged_for));
        assert_eq!(fixture.workspaces.factory_project(plain), None);
        assert_eq!(
            fixture.workspaces.factory_project(WorkspaceId::random()),
            None
        );
    }

    #[tokio::test]
    async fn the_answer_is_from_memory_and_not_from_the_disk() {
        let fixture = Fixture::new();
        let made = fixture.make("fix login", tag(fixture.project)).await;
        let plain = fixture.make("mine", None).await;
        let folder = fixture.worktrees().join(fixture.project.to_string());

        // The marker gone, the answer stays; a marker that appears changes nothing.
        std::fs::remove_file(folder.join(format!("{made}.factory"))).unwrap();
        std::fs::write(
            folder.join(format!("{plain}.factory")),
            marker_text(fixture.project),
        )
        .unwrap();

        assert_eq!(
            fixture.workspaces.factory_project(made),
            Some(fixture.project)
        );
        assert_eq!(fixture.workspaces.factory_project(plain), None);
    }

    #[tokio::test]
    async fn workspaces_started_again_on_the_same_data_folder_read_the_project_back() {
        let fixture = Fixture::new();
        let made = fixture.make("fix login", tag(fixture.project)).await;
        let plain = fixture.make("mine", None).await;

        let again = fixture.restarted();

        assert_eq!(again.factory_project(made), Some(fixture.project));
        assert_eq!(again.factory_project(plain), None);
    }

    #[tokio::test]
    async fn an_archived_workspace_no_longer_answers_now_or_after_a_restart() {
        let fixture = Fixture::new();
        let made = fixture.make("fix login", tag(fixture.project)).await;
        assert_eq!(
            fixture.workspaces.factory_project(made),
            Some(fixture.project)
        );

        fixture.workspaces.archive(made, false).await.unwrap();

        assert_eq!(fixture.workspaces.factory_project(made), None);
        assert_eq!(fixture.restarted().factory_project(made), None);
    }

    #[tokio::test]
    async fn a_tagged_create_that_fails_after_its_marker_leaves_no_answer() {
        let fixture = Fixture::new();
        let first = fixture.make("first", tag(fixture.project)).await;

        // The store refuses every write, so the create fails after its marker is written.
        fixture.store.lock().unwrap().refuse_writes(true);
        let failed = fixture
            .workspaces
            .create_with(
                fixture.project,
                "second",
                Checkout::NewBranch {
                    base: "main".into(),
                    branch: None,
                },
                Setup::None,
                tag(fixture.project),
            )
            .await;
        fixture.store.lock().unwrap().refuse_writes(false);
        assert!(
            matches!(failed, Err(WorkspaceError::Store(_))),
            "{failed:?}"
        );

        // The failed create's id is never given back: what answers is the first workspace only.
        let answered = lock(&fixture.workspaces.inner.factory).clone();
        assert_eq!(answered, HashMap::from([(first, fixture.project)]));
        let again = fixture.restarted();
        assert_eq!(
            lock(&again.inner.factory).clone(),
            HashMap::from([(first, fixture.project)])
        );
    }

    /// The warnings logged of `marker`.
    fn warnings_of(logs: &Logged, marker: &Path) -> usize {
        let marker = marker.display().to_string();
        logs.warnings()
            .iter()
            .filter(|line| line.contains(&marker))
            .count()
    }

    #[test]
    fn a_marker_that_cannot_be_parsed_at_load_answers_none_and_is_warned_of_once() {
        let fixture_data = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let store = Arc::new(Mutex::new(
            Store::open(fixture_data.path().join("foundry.db")).unwrap(),
        ));
        let folder = fixture_data
            .path()
            .join("worktrees")
            .join(ProjectId::random().to_string());
        std::fs::create_dir_all(&folder).unwrap();
        let workspace = WorkspaceId::random();
        let marker = folder.join(format!("{workspace}.factory"));
        std::fs::write(&marker, "not json").unwrap();

        let logs = Logged::default();
        let workspaces = {
            let _capture = logs.capture();
            let workspaces = Fixture::workspaces_over(me, &store, fixture_data.path());
            assert_eq!(workspaces.factory_project(workspace), None);
            // Mended, it still answers none: the markers were read once, at the start.
            std::fs::write(&marker, marker_text(ProjectId::random())).unwrap();
            assert_eq!(workspaces.factory_project(workspace), None);
            workspaces
        };
        assert_eq!(workspaces.factory_project(workspace), None);
        assert_eq!(warnings_of(&logs, &marker), 1, "{}", logs.text());
    }

    #[test]
    fn markers_that_cannot_be_read_and_stray_files_do_not_stop_the_load_of_the_others() {
        let data = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let store = Arc::new(Mutex::new(
            Store::open(data.path().join("foundry.db")).unwrap(),
        ));
        let worktrees = data.path().join("worktrees");
        let project = ProjectId::random();
        let workspace = WorkspaceId::random();
        let folder = worktrees.join(project.to_string());
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join(format!("{workspace}.factory")),
            marker_text(project),
        )
        .unwrap();
        // Plain files beside the project folders, some bound to be listed before it.
        for name in [".DS_Store", "0", "a", "b", "c", "zz", "~"] {
            std::fs::write(worktrees.join(name), "").unwrap();
        }
        // Folders that hold a marker of the same workspace that cannot be read, and one of
        // another that cannot be read either, some bound to be listed before the good one.
        let unreadable = WorkspaceId::random();
        let mut bad = Vec::new();
        for _ in 0..5 {
            let other = worktrees.join(ProjectId::random().to_string());
            for id in [workspace, unreadable] {
                let marker = other.join(format!("{id}.factory"));
                std::fs::create_dir_all(&marker).unwrap();
                bad.push(marker);
            }
        }
        // Files beside the markers that are no marker of a workspace.
        std::fs::write(folder.join("notes.factory"), "{}").unwrap();
        std::fs::write(folder.join(format!("{workspace}.factory.tmp")), "{}").unwrap();

        let logs = Logged::default();
        let workspaces = {
            let _capture = logs.capture();
            Fixture::workspaces_over(me, &store, data.path())
        };

        assert_eq!(workspaces.factory_project(workspace), Some(project));
        assert_eq!(workspaces.factory_project(unreadable), None);
        for marker in &bad {
            assert_eq!(warnings_of(&logs, marker), 1, "{}", logs.text());
        }
        // The stray files and the files that are no marker are warned of not at all.
        assert_eq!(logs.warnings().len(), bad.len(), "{}", logs.text());
    }

    #[test]
    fn a_data_folder_with_no_worktrees_answers_none_and_warns_of_nothing() {
        let data = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let store = Arc::new(Mutex::new(
            Store::open(data.path().join("foundry.db")).unwrap(),
        ));
        let logs = Logged::default();
        let workspaces = {
            let _capture = logs.capture();
            Fixture::workspaces_over(me, &store, data.path())
        };
        assert_eq!(workspaces.factory_project(WorkspaceId::random()), None);
        assert!(logs.warnings().is_empty(), "{}", logs.text());
    }
}
