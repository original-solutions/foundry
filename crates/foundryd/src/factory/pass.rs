//! One pass over one project.
//!
//! Ported from the runner's `src/pass.ts`, as far as it applies to one project whose lease this
//! machine holds. [`run`] is one pass, in the order the plan gives:
//!
//! 1. The project's `.dw/config.yml` is read from its default branch through the tracker, and
//!    read again only when the branch's head moved ([`Memo`] keeps the copy and the head). A
//!    file that is missing or does not load leaves the project idle, with the reason in its
//!    status.
//! 2. Without the lease (the guard fails, or the lease task's newest tick says another machine
//!    holds it, or that no holder is known) the pass writes a not-holding status and stops. A
//!    project whose login this machine holds no token for writes "no token" and touches
//!    nothing on GitHub: it is checked before step 1.
//! 3. The runs are found: the ledger's unfinished runs, the runs Foundry's claim comments name
//!    on issues in `triage` or `building` that have no confirmed run, and the runs the fleet's
//!    workspace names (`fac/<N>-<attempt>`) name on such issues, before any event. A run with
//!    no event is carried on by `start::advance`, which reads the claim comment (the takeover).
//! 4. An issue in `triage` or `building` whose newest claim comment by the factory
//!    (`newest_claim`) is not Foundry's (the runner's marker, or a
//!    Foundry marker that does not parse), and that no run of Foundry's holds, is a foreign
//!    claim: listed, and left alone. An issue with no claim comment of the factory and no
//!    workspace of a run is neither: it is left alone and not listed, since nothing claimed it
//!    (a marker in anyone else's comment counts for nothing).
//!    The comments of such an issue are read again once its `updatedAt` in the snapshot has
//!    moved, or after `RUN_READS_BACKSTOP` (30 minutes); until then the claim they last showed
//!    is used.
//! 5. Every run is advanced through tasks 22 to 28, routed as each step's module says the pass
//!    must ([`work_run`]): a stop asked for first, the gate's runs to the gate, the time limit,
//!    the resume before the start and the build, the reconcile before the build, the build
//!    and its forward, and the gate in the same pass as a pull request is reported. A run the
//!    gate holds whose session may be at work on a machine cut off for 15 minutes is the
//!    resume's (`resume::takes_from_the_gate`, #367), before any gate in flight. A run whose
//!    end the reconcile is winding up is touched by no other step that pass. Runs in `pr-open`,
//!    and runs a feedback round owns, have their feedback step after the other runs' steps and
//!    before the claims, as the issue numbers them (the runner's `prOpenRuns` came after its
//!    claim; the issue's order decides).
//! 6. Ready issues are claimed, those labelled [`PRIORITY_HIGH`] (in any case) first and each
//!    group oldest first (by number, as the runner orders them), while a run slot is free, claims
//!    are not paused and `placing::place_claim` has a machine. The label orders the project's own
//!    issues only; which project a free machine goes to is the [`Book`]'s. An issue labelled
//!    `postponed`, one whose older run is gating, and one blocked by an open issue (a dependency
//!    link, else its `## Depends on` text, read from the snapshot's body) is not claimed. Each
//!    waits in the status's ready queue with its reason. An issue found blocked waits on that
//!    finding, with no read, while its `updatedAt` stays put, for [`BLOCKERS_EVERY`]; the issue
//!    about to be claimed has its links and the state of each issue its body names read live once,
//!    the body being the snapshot's. A free machine is shared by priority: before each claim the
//!    pass asks the [`Book`] which waiting projects have a stronger claim than its own, and
//!    placement passes over the machines that list one of their logins (`<machine>: kept for
//!    <project>`). When every machine was passed over for that, the issue waits with `waiting
//!    behind <project>`. A project is waiting when its claim step ends with an unblocked ready
//!    issue left for want of a slot or a machine. A claim that placement gave a machine and that
//!    was then skipped, refused, abandoned or failed does not make it wait, since keeping machines
//!    back for it would not help it: an issue assigned to a person, skipped on every pass, would
//!    otherwise hold every rival off its machines for good. A paused project, one with nothing
//!    ready or only postponed, blocked, gating or unreadable issues, and one whose pass does not
//!    hold the lease, is not. An issue held back for want of a slot, or behind an earlier claim of
//!    the pass that found no machine, has its blockers left unread. One held back for a slot counts
//!    as unblocked unless a verdict kept from an earlier read still says it is blocked; one behind
//!    an earlier claim that found no machine adds nothing, as that issue already makes the project
//!    wait. So a project whose ready issues are all blocked can be waiting while the fleet is full,
//!    when no kept verdict holds for them (none was read, or it has lapsed), until a pass with a
//!    free slot reads them. A claim that reuses the slot of its own cut-short triage run is not
//!    held back, even after an earlier claim of the pass kept some machine for a stronger project.
//!    Feedback rounds, gates and a claimed run that needs a machine are not held back for a waiting
//!    project: finishing work already started comes first; claims wait behind gates (ADR 0109).
//! 7. A machine heard from again (online now, not at the previous pass) has the orphans of
//!    task 24 archived by force.
//! 8. The holding status is written.
//!
//! A tracker error ends the project's pass where it happened: what was recorded stays recorded
//! and is carried on next pass, as each step records before it acts. Three failed passes
//! running set the status's idle reason; the next pass that ends well clears it. A lost lease
//! ends the pass at once, with no further change on GitHub or of a worker, and writes a
//! not-holding status. Any other error of one run's step is noted against that run and the
//! pass goes on.
//!
//! The run and gate slots are the fleet's (`max_runs`, `max_gates`), and the projects' passes
//! run at once, each on its own thread. [`Book`] is what they share: each project's entry holds
//! the slots its runs hold and the machines it placed runs on whose sessions the machines'
//! samples do not count yet. A claim, a gate and a feedback round take their slot in the book,
//! under its lock, only while the fleet's count is under its limit, and give it back when they
//! did not spend it, so two passes never both take the last slot. Every pick of a machine is
//! made under the same lock, a gate's through [`Queueing`], counting every run the book holds
//! on each machine, and the book holds the run there from that moment ([`Booking`]), so two
//! passes never both take a machine's last session either. The run is held until its claim
//! makes no run, or, before the session it was placed for is launched, its ledger records no
//! placement since the pick, the round's machine is given up, or the run finishes or stops
//! stuck or for questions; or until the pick's own view of the fleet holds a sample of the
//! machine newer than the record of that session, which counts it. A gate session is the only
//! gate held so, and it is let go when its placement went nowhere: no gate session in flight.
//! The ledger names the machine of every placement whose
//! session has not launched, a claim's or a round's, so a book seeded after a restart holds
//! those again. Gates waiting for room are served first in, first out (ADR 0109).
//!
//! The book also decides who has the stronger claim to the next run. A project's score is
//! `(runs + 1) / weight`, where `runs` is what it holds across the fleet and the weight comes
//! from its priority (High 4, Normal 2, Low 1): the lower score is the stronger ([`book::stronger`],
//! compared in integers). A tie goes to fewer runs, then to the project granted a run least
//! recently (the book counts each claim that is made, [`Book::grant`]), then to the lower id.
//! Each project's mark in the book says whether it is waiting, stamped with its pass number. A
//! rival ignores a mark whose pass number has stayed the same across two of the rival's own
//! passes that ran to their end, so a hung pass holds no one up. The book balances only the
//! projects this machine holds the lease of.
//!
//! Where it differs from the runner:
//!
//! - One project per pass, not every watched repo: the service runs one pass per project
//!   whose lease this machine holds, at once, so a slow `gh` in one project holds up no other.
//!   The runner's lines on standard output, its machine log (`pass_started`, `claim_skipped`,
//!   `ready_listed`, `pass_finished`) and its attention items are the status this pass writes,
//!   whose idle reason, ready queue, held-up runs and foreign claims the attention list reads.
//! - The runner's `max_concurrent_runs` is the fleet's `max_runs`, counted across projects.
//! - A claim is made only when placement has a machine now (F7), so a claim never waits for a
//!   slot in `triage`; with no machine no more issues of the project are claimed this pass.
//! - Claims cut short leave the issue `ready` (Foundry's comment comes first), so the runner's
//!   move of an unassigned claim to `factory:proposed` (`unassignedClaims`) has nothing to
//!   repair, and is not ported. An issue in `triage` or `building` that no Foundry claim or
//!   run holds is listed as a foreign claim and left alone.
//! - The runner's give-way between machines (`yieldedRuns`, `claim gave way`) is not ported: one
//!   coordinator holds the project's lease.
//! - A config is read again only when the default branch's head moved; a read that fails is a
//!   tracker error and ends the pass. The runner's "last good copy" of a config and a login
//!   whose re-read blipped is the copy [`Memo`] keeps for an unmoved head.
//! - A tracker error ends the project's pass (the plan's rule), where the runner noted it and
//!   went on to the next issue or repo. These runner cases are ported under their names with
//!   the plan's outcome, the pass ended and the next pass going on:
//!   `an issue whose blockers cannot be read is not claimed and the pass goes on`, `an issue
//!   whose depends on cannot be read is not claimed and the pass goes on`, `triage issues that
//!   cannot be listed are an error and the others go on` and `a repo whose ready issues cannot
//!   be listed is an error and the others go on` (the others are the other projects, whose
//!   passes run apart: the service's test
//!   `a_tracker_error_in_one_project_ends_its_pass_and_the_next_project_still_runs`). `a failed
//!   start is an error line and the next issue is tried` keeps the runner's outcome for a
//!   worker's failure, which is the run's, not the pass's.
//! - The issue of a stuck run that keeps a workspace is read by the finished-run sweep, every
//!   [`STUCK_READ_EVERY`]; an unfinished stuck path is reconciled every pass, so a path cut
//!   short is finished at once.
//!
//! Runner cases of `pass.test.ts` that have no Rust test of the same name, by group, with the
//! reason. The cases not listed are ported under their names.
//!
//! - Every case of `the Paradev hold`, `the host loads`, `the host checks`, `the cloud proxy
//!   check`, `low disk space` and `high load` (hosts, cloud and the Paradev hold are left out
//!   by the plan; a machine's disk and load are placement's limits, task 25), and `pruning t3/*
//!   branches`, `threads on a broken worktree` and `sessions that ended badly` (T3 threads and
//!   its machine log; a session's end is the resume step's, task 24).
//! - `a provider rate limit` and every case of `cooldown.test.ts`: `src/cooldown.ts` keeps a
//!   window per model across T3 providers and falls back to another provider's model. A
//!   Foundry session starts on the fleet's one model through the gateway, with no fallback to
//!   choose, so nothing of it applies: no rate limit is decided by a pass.
//! - `what the pass records`, `text that is printed`, `the limit, said out loud` and `attention
//!   items`: the runner's printed lines, machine-log events and attention-item store. Foundry's
//!   pass writes its status; the cases that say what waits and why are ported against it
//!   (`the_limit_said_out_loud::issues_left_unclaimed_because_the_limit_is_reached_wait_with_why`).
//! - `a repo whose config or login could not be re-read` and `a repo whose config is not loaded
//!   pass after pass`, but for `three_stale_passes_in_a_row_raise_the_item_and_the_next_good_load_clears_it`
//!   and `a_repo_whose_config_cannot_be_loaded_is_reported_and_skipped_while_others_go_on`:
//!   Foundry keeps the copy of an unmoved head, has one login per project and counts failed
//!   passes, not skipped repos.
//! - `which repo gets a free slot`: one project per pass; the fleet's slots are shared through
//!   [`Book`], which a pass takes in the order it reaches them
//!   (`the_book::two_projects_never_both_take_the_last_run_slot`), but a free machine goes to
//!   the project with the stronger claim, by priority (step 6).
//! - The cases about printed lines with nothing behind them in Foundry: `a cut ready listing is
//!   said once and the issues read are still claimed`, `a cut triage listing is said once`, `a
//!   pass that lists no repo's ready issues writes no ready_listed`, `with the pause a pass with
//!   nothing ready still says it once`, `a claimed issue that went stuck says so and names the
//!   run` and `a triage run that went stuck says so and names the run` (a launch that goes
//!   stuck is `start`'s, task 22).
//! - `a repo whose tracker login cannot be read is logged and skipped, and the others still
//!   run`: a project's login is a shared setting, not read from GitHub; a login with no token
//!   is the "no token" status (`the_lease::a_project_with_no_token_writes_no_token_and_touches_nothing_on_github`).
//! - `a ledger that cannot be listed is an error and nothing is claimed` and `a run whose file
//!   cannot be read is an error line and counts as active`: the ledger is the store, which the
//!   fakes cannot make fail. A store error ends the pass (`Ended::Failed`), and a run whose
//!   events cannot be read is noted and holds a slot by `holds_slot`.
//! - `a repo two T3 projects name is watched from neither: one error line, one event, the rest go
//!   on` (T3 projects) and `an issue blocked by its text is recorded as a skipped claim` (a
//!   machine-log event; the status's ready queue says it is blocked, see
//!   `each_blocker_from_the_text_carries_the_suffix_and_one_in_another_repo_names_its_repo`).
//! - `a start that finds a gate running says so and is no error`: the pass does not claim an
//!   issue whose older run is gating (`a_ready_issue_whose_older_run_is_gating`), so `start`
//!   never meets the gate there.
//! - `several machines on one repo` and `a repo whose factory.owner is another machine`: one
//!   coordinator acts, by the lease (F9: `factory.owner` is ignored and the status says so,
//!   `a_repo_that_sets_factory_owner_is_claimed_from_and_the_status_says_it_is_ignored`).
//! - `a pass that has run long`: the runner's pass had a 30-minute timeout across every repo;
//!   Foundry's pass has none, and every `gh` call ends in 30 seconds.
//! - `following a building run`, `runs that are confirmed and still in triage`, `reading the
//!   ledger`, `pr-open runs: ...`: each step's own cases are its module's (tasks 22 to 28);
//!   the routing the pass adds is ported where it changes what the pass does
//!   (`a_triage_run_is_worked_before_new_issues_are_claimed`,
//!   `a_session_that_reports_its_pull_request_has_its_gate_started_in_the_same_pass`).

mod book;
mod stuck_comments;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::factory::{
    ActingAs, DirectorState, DirectorStop, FactoryBody, FactoryStatus, FinishedRun, ForeignClaim,
    GateInfraDetail, HeldResume, HeldResumeState, HeldUp, HeldUpKind, HostKind, IssueKey, IssueRef,
    LiveRun, NotHolding, ResumeState, RunEvent, RunId, RunOnHost, RunOutcome, StuckCode, TurnMode,
    Waiting, WaitingDirector,
};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
use foundry_proto::settings::{NeedsInfoMode, SharedSettings, StuckRetryMode};

use super::config::{self, Autonomy, ProjectConfig};
use super::github::write::post_comment_if;
use super::github::{
    Blocker, Claim, Commenting, IssueSnapshot, IssueSummary, Listing, TrackerError, newest_claim,
};
use super::lease::LeaseState;
use super::ledger::Ledger;
use super::ledger::events::{CauseStep, Event, names};
use super::ledger::list::{RunInfo, holds_slot};
use super::lifecycle::State;
use super::messages;
use super::placing::{self, Reserved, Slots};
use super::pressure;
use super::queue::{board::Board, drive};
use super::resume_asks;
use super::runs::building::{self, BuildStep, LimitStep};
use super::runs::directing::{self, Checks, Director, Drafter, Room, Rounds};
use super::runs::feedback::{self, FeedbackStep};
use super::runs::gating::{self, GateStep};
use super::runs::merging;
use super::runs::progress::{
    Seen, build_name, parse_machine, read_placement, read_progress, release_manager_name,
    session_of, stuck_machine, workspaces_of,
};
use super::runs::release_managing;
use super::runs::resume::{self, ResumeStep};
use super::runs::resumed;
use super::runs::ruling;
use super::runs::shadow;
use super::runs::start::{self, ClaimOutcome, StartStep};
use super::runs::stop::{self, ReconcileStep, StopStep};
use super::runs::{
    Calls, KeptRead, RUN_READS_BACKSTOP, RunContext, RunError, RunProject, RunReads, RunSettings,
    run_config,
};
use super::status::{self, PassResults};
use super::stuck_rounds;
use super::worker::{FleetView, Guard, HostPlace, HostState, Target, Turn, Worker};
use crate::clock::Clock;
use crate::gateway::{Pool, PoolView};
use crate::lock::lock;
use crate::placement::Work;
use crate::store::factory::StoredDirector;
use crate::store::{Applied, Store, StoreError};
pub use book::Book;
use book::{Booking, Held, Placing, Queueing, Step, Ticket, Waited};

/// Passes that fail in a row before the status says the factory is idle.
pub const IDLE_AFTER_FAILURES: u32 = 3;

/// How often the finished runs are swept by the reconcile, which reads the issue of a stuck run
/// that keeps a workspace: the runner's `STUCK_READ_EVERY_MS`.
pub const STUCK_READ_EVERY: Duration = Duration::from_secs(10 * 60);

/// The label that parks a ready issue: matched in any case, as the whole name.
pub const POSTPONED: &str = "postponed";

pub(crate) const POSTPONED_WAIT: &str = "labelled postponed, so it is not claimed";

/// The label that has a ready issue claimed before its project's other ready issues: matched in
/// any case, as the whole name.
pub const PRIORITY_HIGH: &str = "priority:high";

pub const BOARD_LABELS: [(&str, &str, &str); 2] = [
    (
        PRIORITY_HIGH,
        "e99695",
        "The factory claims it before the project's other ready issues",
    ),
    (
        POSTPONED,
        "bfd4f2",
        "The factory leaves it unclaimed until this label is removed",
    ),
];

/// What a ready issue whose older run is gating waits for.
pub const GATE_RUNNING: &str = "the gate of an earlier run of the issue is running";

/// What a ready issue waits for while an earlier run of it has events this build cannot read.
pub const UNREADABLE_RUN: &str = "an earlier run's events cannot be read by this build";

/// What the sweep says of a run whose events this build cannot read.
const UNREADABLE_SWEPT: &str = "its events cannot be read by this build: the sweep left it";

/// What a ready issue waits for when no run slot is free.
pub const NO_SLOT: &str = "no run slot is free";

pub const VIMS_TO_REMOVE: &str = "its last run's Vims workspace is still to be removed";

/// How old the project's issue snapshot may be, on the pass clock, before a pass reads it again.
pub const SNAPSHOT_EVERY: Duration = Duration::from_secs(60);

/// The oldest snapshot the claims start a claim from.
pub const SNAPSHOT_CLAIM_AGE: Duration = Duration::from_secs(120);

/// How long a ready issue's blockers, as last read, are kept while its `updatedAt` stays put: a
/// linked blocker or a named issue can close without moving it.
pub const BLOCKERS_EVERY: Duration = Duration::from_secs(300);

const UNLABELLED: &str = "nothing is claimed until the repo has every `factory:` label: ";

/// What a ready issue waits for when the snapshot it was read from is older than
/// [`SNAPSHOT_CLAIM_AGE`].
pub const STALE_SNAPSHOT: &str = "the issues were read more than two minutes ago, so nothing is claimed until they are read again";

/// What the pass reads and calls for one project. Everything is borrowed for one pass.
pub struct World<'a> {
    /// The project, its repo and its login.
    pub project: &'a RunProject,
    /// What the lease task's newest tick said.
    pub lease: &'a LeaseState,
    /// Whether the lease is held now: checked before every change.
    pub guard: &'a dyn Guard,
    /// GitHub with the project's credential (the App's installation token where it reaches the repo, else the first login with a token),
    /// with the machine's hider.
    pub tracker: &'a dyn Commenting,
    /// The credential `tracker` acts with, written into every status of the pass; `None` when it
    /// has none.
    pub credential: Option<ActingAs>,
    pub app_to_install: Option<String>,
    pub app_lacks_actions: bool,
    pub worker: &'a dyn Worker,
    /// What the fleet shows this pass.
    pub view: &'a dyn FleetView,
    /// The ledger; the pass writes under the generation the guard answers.
    pub ledger: &'a Ledger,
    /// Where the status is written.
    pub store: &'a Mutex<Store>,
    /// This machine.
    pub me: MachineId,
    pub sending: &'a directing::Sending,
    /// The shared settings: the fleet's and the project's factory settings, the limits.
    pub shared: &'a SharedSettings,
    /// What every project's pass shares: the fleet's slots and reservations.
    pub book: &'a Book,
    /// The clock that counts through sleep.
    pub clock: &'a dyn Clock,
    pub pool: &'a dyn PoolView,
    pub zone: &'a jiff::tz::TimeZone,
    pub director: &'a str,
}

/// Whether the host refused the run's create, so it holds no run slot while it waits to send it
/// again (P2c, "Claiming"). `place` is where the run stands on its host: `None` for the fleet.
fn refused_on_host(place: Option<&HostPlace>) -> bool {
    place.is_some_and(|place| place.slotless)
}

/// Whether a run holds a run slot: its events say so, and its host has not refused its create.
/// The book, the retry of a refused create and the Factory view all count by this.
fn holds_run_slot(info: &RunInfo, events: &[RunEvent], place: Option<&HostPlace>) -> bool {
    holds_slot(info) && !refused_on_host(place) && !building::waits_for_a_machine(events)
}

const NO_SLOT_TO_RESUME: &str = "the resume waits for a run slot: no run slot is free";

struct DraftRoom<'a> {
    book: &'a Book,
    ticket: Ticket,
    pass: u64,
    max_gates: u32,
}

impl Room for DraftRoom<'_> {
    fn take(&self, run: &RunId) -> bool {
        self.book.take_gate(self.ticket, self.max_gates, Some(run))
    }

    fn give(&self) {
        self.book.give_gate(self.ticket);
    }

    fn place(
        &self,
        view: &dyn FleetView,
        shared: &SharedSettings,
        login: &str,
        run: &RunId,
        name: &str,
        floor: placing::Floor,
    ) -> Result<MachineId, placing::Refused> {
        let room = Queueing {
            book: self.book,
            ticket: self.ticket,
            pass: self.pass,
        };
        placing::GateRoom::place(
            &room,
            view,
            shared,
            placing::For::any(login).above(floor),
            placing::Need::Director,
            run,
            name,
        )
    }
}

struct ReleaseRoom<'a> {
    book: &'a Book,
    ticket: Ticket,
    pass: u64,
    max_gates: u32,
}

impl release_managing::Room for ReleaseRoom<'_> {
    fn take(&self) -> bool {
        self.book.take_gate(self.ticket, self.max_gates, None)
    }

    fn give(&self) {
        self.book.give_gate(self.ticket);
    }

    fn place(
        &self,
        view: &dyn FleetView,
        shared: &SharedSettings,
        login: &str,
        need: placing::Need,
        name: &str,
    ) -> Result<MachineId, placing::Refused> {
        let room = Queueing {
            book: self.book,
            ticket: self.ticket,
            pass: self.pass,
        };
        room.place_alone(view, shared, login, need, name)
    }
}

pub type IssuesRead = Arc<Mutex<Option<Arc<IssueSnapshot>>>>;

/// What one project's passes keep from one to the next.
#[derive(Debug, Default)]
pub struct Memo {
    issues: IssuesRead,
    refreshed: bool,
    labels_exist: bool,
    /// The config read, and the commit of the default branch it was read at.
    config: Option<(String, Result<ProjectConfig, config::Unread>)>,
    /// Passes that failed in a row, and why the last one did.
    failures: u32,
    failed: Option<String>,
    /// The writer's pass count; read from the store's own status at the first pass.
    pass: Option<u64>,
    /// What the last pass that ended well found, written again by a pass that fails.
    last: Option<PassResults>,
    /// The machines online at the previous pass; `None` before the first.
    online: Option<BTreeSet<MachineId>>,
    /// An orphan's archive failed: the next pass looks for orphans again.
    orphans_owed: bool,
    /// When the finished runs were last swept, on the clock.
    swept: Option<Duration>,
    /// A due sweep began and has not gone through every run: the next pass is its one retry.
    sweep_unfinished: bool,
    /// The run whose reconcile ended the last sweep part way: the next sweep goes on from the
    /// run after it, so a run that always fails does not keep the runs after it unswept.
    sweep_after: Option<RunId>,
    unseen: Mutex<BTreeMap<RunId, u32>>,
    resent: Mutex<BTreeSet<RunId>>,
    asked: Mutex<Option<release_managing::Asked>>,
    /// The runs seen finished, by run id: a finished run's summary never changes, so its
    /// events are read once. `None` for one this build cannot show.
    finished: BTreeMap<RunId, Option<Done>>,
    /// The project's open `factory:*` issues as the last search that went well read them. Read
    /// again by the first pass with none, with one [`SNAPSHOT_EVERY`] old, or with one the
    /// tracker has made a label write of the repo since. Dropped with the memo when this
    /// machine stops acting. Shared with each run step's context for the pass.
    snapshot: Option<Arc<IssueSnapshot>>,
    /// The ready issues' blockers as last read, by issue number. A blocked verdict is reused
    /// while the issue's `updatedAt` in the snapshot is the one it was read at, for
    /// [`BLOCKERS_EVERY`]. An issue that leaves the ready list loses its entry.
    blockers: BTreeMap<IssueKey, KeptRead<BlockerRead>>,
    /// What the run steps keep from one pass to the next, by run: each run's context shares
    /// it. A run that is no longer unfinished loses its entry.
    reads: Arc<Mutex<RunReads>>,
    /// The newest claim comment of the factory (any of its logins or its App bot) the comments of an
    /// issue in `triage` or `building` that no run holds last showed, by issue number: reused while the issue's
    /// `updatedAt` in the snapshot is the one they were read at, for [`RUN_READS_BACKSTOP`]. An
    /// issue that leaves both listings loses its entry.
    claims: BTreeMap<IssueKey, KeptRead<Option<Claim>>>,
    /// Passes in a row on which a step of a project on a host waited on a refusal for quota,
    /// credit or a member's limit.
    waiting_passes: u32,
    /// Passes in a row on which the project's host did not answer.
    silent_passes: u32,
    held_said: BTreeSet<(IssueKey, u32)>,
    stuck_polls: BTreeMap<RunId, stuck_comments::StuckPoll>,
}

#[derive(Clone, Debug)]
pub(crate) struct BlockerRead {
    pub(crate) blockers: Vec<Blocker>,
    from_text: bool,
}

impl BlockerRead {
    fn reason(&self, repo: &str) -> Option<String> {
        let suffix = if self.from_text { FROM_TEXT } else { "" };
        (!self.blockers.is_empty()).then(|| blocked_by(repo, &self.blockers, suffix))
    }
}

impl Memo {
    fn drop_asked(&self) -> bool {
        lock(&self.asked).take().is_some()
    }

    fn asked_too_long(&self, now: Duration) -> bool {
        lock(&self.asked)
            .as_ref()
            .is_some_and(|asked| asked.late(now))
    }

    pub fn telling(issues: IssuesRead) -> Self {
        Self {
            issues,
            ..Self::default()
        }
    }

    fn tell(&self, issues: Option<Arc<IssueSnapshot>>) {
        *lock(&self.issues) = issues;
    }

    fn kept_blocked(&self, repo: &str, issue: IssueKey, now: Duration) -> Option<String> {
        let snapped = self.snapshot.as_ref()?.issue(issue)?;
        let kept = self.blockers.get(&issue)?;
        if !kept.holds(&snapped.updated_at, now, BLOCKERS_EVERY) {
            return None;
        }
        kept.found.reason(repo)
    }

    /// The claim kept for `issue`, when the snapshot holds the issue at the `updatedAt` its
    /// comments were read at, less than [`RUN_READS_BACKSTOP`] before `now`: `None` reads them.
    fn kept_claim(&self, issue: IssueKey, now: Duration) -> Option<Option<Claim>> {
        let snapped = self.snapshot.as_ref()?.issue(issue)?;
        let kept = self.claims.get(&issue)?;
        kept.holds(&snapped.updated_at, now, RUN_READS_BACKSTOP)
            .then(|| kept.found.clone())
    }

    /// Keeps the claim a read of `issue`'s comments found, beside the issue's `updatedAt` in
    /// the snapshot. An issue the snapshot does not hold keeps nothing, and loses what it had.
    fn keep_claim(&mut self, issue: IssueKey, claim: &Option<Claim>, now: Duration) {
        let snapped = self.snapshot.as_ref().and_then(|s| s.issue(issue));
        match snapped {
            Some(snapped) => {
                let read = KeptRead::new(claim.clone(), &snapped.updated_at, now);
                self.claims.insert(issue, read);
            }
            None => {
                self.claims.remove(&issue);
            }
        }
    }
}

/// A finished run as the status shows it, with where its `finished` event stands.
#[derive(Debug)]
struct Done {
    /// The lease generation, the record's version and the writer of the `finished` event:
    /// the order the runs' events put it in, never the wall clock. `None` when not read.
    at: Option<(u64, u64, MachineId)>,
    ms: Option<u64>,
    run: FinishedRun,
    /// Why a run that finished `stuck` or `needs-info` waits for a person.
    reason: Option<String>,
    total_ms: Option<u64>,
    build_ms: Option<u64>,
    ready_ms: Option<u64>,
}

/// What one pass did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PassReport {
    /// The pass held the lease, at this generation.
    pub generation: Option<u64>,
    /// The runs claimed, in order.
    pub claimed: Vec<RunId>,
    /// What each run's steps did, by run.
    pub runs: Vec<(RunId, String)>,
    /// The ready issues not claimed, with why.
    pub waiting: Vec<Waiting>,
    /// The foreign claims found.
    pub foreign: Vec<ForeignClaim>,
    /// The orphans archived.
    pub archived: Vec<WorkspaceId>,
    /// The error that ended the pass, when one did.
    pub failed: Option<String>,
    /// The lease was lost during the pass.
    pub lease_lost: bool,
    pub pool_read: Option<(Pool, jiff::Timestamp)>,
    /// The status written.
    pub status: Option<FactoryStatus>,
}

/// Why a pass ended before its end.
enum Ended {
    /// The lease was lost: nothing more is changed.
    Lost,
    /// GitHub, or the store, failed: the pass ends where it was.
    Failed(Failure),
}

/// Why a pass failed, and whether the log has already said so.
struct Failure {
    text: String,
    /// A refusal at the `gh` seam: the log said it once, when the pause began, so the pass
    /// writes no warning of its own.
    logged: bool,
    paused: bool,
}

impl From<&str> for Failure {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}

impl From<String> for Failure {
    fn from(text: String) -> Self {
        Failure {
            text,
            logged: false,
            paused: false,
        }
    }
}

impl From<TrackerError> for Failure {
    fn from(error: TrackerError) -> Self {
        let paused = matches!(error, TrackerError::Paused { .. });
        Failure {
            logged: paused,
            paused,
            text: error.to_string(),
        }
    }
}

impl From<StoreError> for Ended {
    fn from(error: StoreError) -> Self {
        Ended::Failed(format!("the store could not be read: {error}").into())
    }
}

impl From<TrackerError> for Ended {
    fn from(error: TrackerError) -> Self {
        Ended::Failed(error.into())
    }
}

/// What ends the pass of a run step's error: a lost lease and a tracker or store error do; any
/// other is the run's, noted against it, and the pass goes on.
fn ending(error: RunError) -> Result<String, Ended> {
    match error {
        RunError::LeaseLost(_) => Err(Ended::Lost),
        RunError::Tracker(error) => Err(error.into()),
        RunError::Store(error) => Err(error.into()),
        other => Ok(format!("error: {other}")),
    }
}

/// One pass over the project `world` names. See the module's words.
///
/// A pass that panics is a failed pass like any other: counted, its status written from the
/// last good results, idle once [`IDLE_AFTER_FAILURES`] have failed in a row. The memo is kept.
pub fn run(world: &World<'_>, memo: &mut Memo) -> PassReport {
    let pass = next_pass(world, memo);
    let ticket = world.book.ticket(world.project.id);
    memo.refreshed = false;
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_pass(world, memo, pass, ticket)
    }));
    if !memo.refreshed {
        memo.tell(None);
    }
    match ran {
        Ok(report) => report,
        Err(_) => {
            // A step that ran before the panic may have recorded a run that holds a slot: the
            // book is set from the ledger, as after any failed pass. A ledger that cannot be
            // read leaves it to the next pass.
            forget_asked_if_over(world, memo, ticket);
            finish_from_ledger(world, memo, ticket);
            // The panic's own text is left out: it may quote what a call answered.
            failed(
                world,
                memo,
                PassReport::default(),
                pass,
                "the pass panicked".into(),
            )
        }
    }
}

/// A pass that could not begin [`run`], or that died outside it: counted, its status written
/// from the last good results, idle once [`IDLE_AFTER_FAILURES`] have failed in a row, as for
/// a pass that fails inside it. It changes nothing on GitHub and asks nothing of a worker.
pub fn fail(world: &World<'_>, memo: &mut Memo, error: String) -> PassReport {
    let pass = next_pass(world, memo);
    memo.tell(None);
    forget_asked_if_over(world, memo, world.book.ticket(world.project.id));
    failed(world, memo, PassReport::default(), pass, error.into())
}

fn finish_from_ledger(world: &World<'_>, memo: &Memo, ticket: Ticket) {
    let drafting = memo.sessions(&directing::records_read(
        &world.ledger.director_records(),
        &world.project.repo,
    ));
    finish_book(
        world,
        ticket,
        drafting,
        known_of(world.ledger, &world.project.repo),
        memo.shadows_made(),
    );
}

fn finish_book(
    world: &World<'_>,
    ticket: Ticket,
    drafting: u32,
    known: Result<Vec<Known>, StoreError>,
    shadows: BTreeSet<String>,
) {
    let held = known.and_then(|known| {
        Ok(Pass::holding(
            &known,
            world.project.id,
            Some(world.view),
            Some(world.worker),
            drafting,
            resume_asks::count_starting(world.ledger, &world.project.repo)?,
            shadows,
        ))
    });
    match held {
        Ok(held) => world.book.finish(ticket, held),
        Err(error) => tracing::warn!(
            project = %world.project.id,
            "factory: the book was not set from the ledger: {error}"
        ),
    }
}

fn refresh_book(world: &World<'_>, memo: &Memo, ticket: Ticket, pass: u64) {
    finish_from_ledger(world, memo, ticket);
    world.book.prune(ticket, pass);
}

fn with_release_manager<T>(
    world: &World<'_>,
    asked: &Mutex<Option<release_managing::Asked>>,
    settings: &RunSettings,
    ticket: Ticket,
    pass: u64,
    act: impl FnOnce(&release_managing::Asker<'_>) -> T,
) -> T {
    act(&release_managing::Asker {
        project: world.project,
        guard: world.guard,
        tracker: world.tracker,
        worker: world.worker,
        view: world.view,
        shared: world.shared,
        clock: world.clock,
        effort: settings.fleet.effort.clone(),
        room: &ReleaseRoom {
            book: world.book,
            ticket,
            pass,
            max_gates: settings.fleet.max_gates,
        },
        asked,
    })
}

fn forget_asked(world: &World<'_>, memo: &Memo, ticket: Ticket) {
    if memo.drop_asked() {
        world.book.give_gate(ticket);
    }
}

fn forget_asked_if_over(world: &World<'_>, memo: &Memo, ticket: Ticket) {
    if world.guard.check().is_err() || memo.asked_too_long(world.clock.now()) {
        forget_asked(world, memo, ticket);
    }
}

fn let_go(world: &World<'_>, memo: &Memo, ticket: Ticket, pass: u64) {
    forget_asked(world, memo, ticket);
    world.book.stop_waiting(ticket);
    refresh_book(world, memo, ticket, pass);
}

fn run_pass(world: &World<'_>, memo: &mut Memo, pass: u64, ticket: Ticket) -> PassReport {
    let mut report = PassReport::default();
    let project = world.project.id;
    if matches!(world.lease, LeaseState::NoToken) {
        let_go(world, memo, ticket, pass);
        let why = NotHolding::NoToken {
            login: world.project.fleet_login.clone(),
        };
        write(
            world,
            &mut report,
            with_pass(status::not_holding(project, why), pass),
        );
        return report;
    }
    // 1. The config, read again only when the default branch's head moved. A host's owed stops
    // and removals are carried on whatever the config read gave, while the lease is held.
    let config = match read_config(world, memo) {
        Ok(config) => config.map(|config| config.with_gate(world.shared.council_gate(project))),
        Err(error) => {
            if world.guard.check().is_err() {
                let_go(world, memo, ticket, pass);
            } else {
                if memo.asked_too_long(world.clock.now()) {
                    forget_asked(world, memo, ticket);
                    finish_from_ledger(world, memo, ticket);
                }
                if let Some(host) = world.worker.host() {
                    host.tidy();
                }
            }
            return failed(world, memo, report, pass, error);
        }
    };
    // 2. The lease.
    let Ok(generation) = world.guard.check() else {
        // Only the passes that hold the lease count toward the idle reason.
        memo.failures = 0;
        memo.failed = None;
        let_go(world, memo, ticket, pass);
        not_holding(world, &mut report, pass);
        return report;
    };
    report.generation = Some(generation);
    // What the project's host still owes on ended runs' workspaces is carried on each pass that
    // holds the lease, whatever the config says: a workspace left running costs money.
    if let Some(host) = world.worker.host() {
        host.tidy();
    }
    let config = match config {
        Ok(config) => config,
        Err(idle) => {
            // A config that does not load is the project's, not a failed pass.
            memo.failures = 0;
            memo.failed = None;
            let asked = release_managing::holding(&memo.asked) > 0;
            let cleared = with_release_manager(
                world,
                &memo.asked,
                &run_settings(world),
                ticket,
                pass,
                |asker| asker.clear(),
            );
            if cleared.is_err() {
                let_go(world, memo, ticket, pass);
                report.lease_lost = true;
                not_holding(world, &mut report, pass);
                return report;
            }
            if asked {
                finish_from_ledger(world, memo, ticket);
            }
            let mut results = PassResults::new(project);
            results.pass = pass;
            results.generation = generation;
            results.idle = Some(world.tracker.hide(&idle.why));
            results.config_refused = true;
            results.config_missing = idle.missing;
            results.runs_unlisted = true;
            results.to_remove = world
                .worker
                .host()
                .and_then(|host| host.to_remove())
                .unwrap_or_default();
            memo.last = Some(results.clone());
            write(world, &mut report, status::build(results));
            return report;
        }
    };
    let mut results = PassResults::new(project);
    results.pass = pass;
    results.generation = generation;
    results.owner_ignored = config.owner_set;
    results.app_lacks_actions = world.app_lacks_actions && config.gate_in_ci;
    let ledger = world.ledger.at(generation);
    let settings = run_settings(world);
    let mut one = Pass {
        world,
        config: &config,
        ledger: &ledger,
        settings: &settings,
        results,
        queue: Board::default(),
        report,
        memo,
        titles: BTreeMap::new(),
        notes: BTreeMap::new(),
        ticket,
        claimed_on: None,
        drafts: RefCell::new(directing::records_read(
            &ledger.director_records(),
            &world.project.repo,
        )),
    };
    match one.go() {
        Ok(unlabelled) => {
            let Pass {
                mut results,
                mut report,
                memo,
                ..
            } = one;
            // The host's workspaces as they stand once the pass has acted. A pass that fails
            // repeats these, as it repeats the rest of the last good results.
            results.to_remove = world
                .worker
                .host()
                .and_then(|host| host.to_remove())
                .unwrap_or_default();
            memo.last = Some(results.clone());
            memo.online = Some(world.view_online());
            if let Some(failure) = unlabelled {
                return failed(world, memo, report, pass, failure);
            }
            memo.failures = 0;
            memo.failed = None;
            write(world, &mut report, status::build(results));
            report
        }
        Err(Ended::Lost) => {
            // What the pass placed stays held as its ledger shows it, and a session it launched
            // is noted, so the hold ends once a sample shows it even if no pass of this project
            // begins again here.
            forget_asked(world, one.memo, ticket);
            finish_book(
                world,
                ticket,
                one.memo.sessions(&one.drafts.borrow()),
                known_of(one.ledger, &world.project.repo),
                one.memo.shadows_made(),
            );
            let mut report = one.report;
            report.lease_lost = true;
            world.book.stop_waiting(ticket);
            not_holding(world, &mut report, pass);
            report
        }
        Err(Ended::Failed(error)) => {
            // A step that failed may have recorded a run that holds a slot: the book is set
            // from the ledger before the next pass, so that no other project's pass claims it.
            forget_asked_if_over(world, one.memo, ticket);
            finish_book(
                world,
                ticket,
                one.memo.sessions(&one.drafts.borrow()),
                known_of(one.ledger, &world.project.repo),
                one.memo.shadows_made(),
            );
            let Pass { report, memo, .. } = one;
            failed(world, memo, report, pass, error)
        }
    }
}

impl Memo {
    fn shadows_made(&self) -> BTreeSet<String> {
        let mut made = lock(&self.reads).shadows.made();
        if release_managing::holding(&self.asked) > 0 {
            made.insert(release_manager_name());
        }
        made
    }

    fn sessions(&self, drafts: &[StoredDirector]) -> u32 {
        directing::count_drafting(drafts).saturating_add(release_managing::holding(&self.asked))
    }
}

impl World<'_> {
    /// The machines the view shows online.
    fn view_online(&self) -> BTreeSet<MachineId> {
        let mut online: BTreeSet<MachineId> = self
            .shared
            .machines
            .iter()
            .map(|machine| machine.id)
            .filter(|machine| self.view.online(Target::Machine(*machine)))
            .collect();
        online.insert(self.me);
        online
    }

    fn newest(&self) -> Result<Arc<SharedSettings>, RunError> {
        let store = lock(self.store);
        Ok(store.settings_shared()?)
    }
}

/// The pass count for this pass: one more than the last, which at the first pass is the count
/// of the newest status this machine wrote for the project, so it rises across a restart.
fn next_pass(world: &World<'_>, memo: &mut Memo) -> u64 {
    lock(&memo.reads).begin_pass();
    let last = *memo.pass.get_or_insert_with(|| {
        let store = lock(world.store);
        store
            .statuses(world.project.id)
            .ok()
            .and_then(|statuses| {
                statuses
                    .into_iter()
                    .find(|(writer, _)| *writer == world.me)
                    .map(|(_, status)| status.pass)
            })
            .unwrap_or(0)
    });
    let next = last.saturating_add(1);
    memo.pass = Some(next);
    next
}

fn with_pass(mut status: FactoryStatus, pass: u64) -> FactoryStatus {
    status.pass = pass;
    status
}

/// The not-holding status of this pass, from the lease task's newest tick.
fn not_holding(world: &World<'_>, report: &mut PassReport, pass: u64) {
    let project = world.project.id;
    let status = match world.lease {
        LeaseState::NoToken => status::not_holding(
            project,
            NotHolding::NoToken {
                login: world.project.fleet_login.clone(),
            },
        ),
        LeaseState::HeldBy {
            machine,
            generation,
        } => status::not_holding(
            project,
            NotHolding::HeldBy {
                machine: *machine,
                generation: *generation,
            },
        ),
        // A hold that lapsed since the tick: this machine is the holder the ref names.
        LeaseState::Held { generation } => status::not_holding(
            project,
            NotHolding::HeldBy {
                machine: world.me,
                generation: *generation,
            },
        ),
        LeaseState::Unknown { reason } => idle_not_holding(project, reason.to_string()),
    };
    write(world, report, with_pass(status, pass));
}

/// A pass that GitHub or the store ended: counted, and the last good results written again,
/// idle once [`IDLE_AFTER_FAILURES`] passes have failed in a row.
fn failed(
    world: &World<'_>,
    memo: &mut Memo,
    mut report: PassReport,
    pass: u64,
    failure: Failure,
) -> PassReport {
    let error = world.tracker.hide(&failure.text);
    if failure.logged {
        tracing::debug!(project = %world.project.id, "factory: the pass ended: {error}");
    } else {
        tracing::warn!(project = %world.project.id, "factory: the pass ended: {error}");
    }
    report.failed = Some(error.clone());
    let Ok(generation) = world.guard.check() else {
        // Only the passes that hold the lease count toward the idle reason.
        memo.failures = 0;
        memo.failed = None;
        not_holding(world, &mut report, pass);
        return report;
    };
    memo.failures = memo.failures.saturating_add(1);
    memo.failed = Some(error.clone());
    report.generation = Some(generation);
    let mut results = memo
        .last
        .clone()
        .filter(|last| last.generation == generation)
        .unwrap_or_else(|| PassResults {
            runs_unlisted: true,
            ..PassResults::new(world.project.id)
        });
    results.pass = pass;
    results.generation = generation;
    if let Some((_, Ok(config))) = &memo.config {
        if results.config_refused {
            results.idle = None;
        }
        results.config_refused = false;
        results.config_missing = false;
        results.owner_ignored = config.owner_set;
    }
    results.app_lacks_actions = world.app_lacks_actions
        && matches!(&memo.config, Some((_, Ok(config))) if config.gate_in_ci);
    // The host's workspaces as the worker's records hold them now, which needs no read of
    // GitHub or the host; only a worker that read no records leaves the last good list.
    if let Some(listed) = world.worker.host().and_then(|host| host.to_remove()) {
        results.to_remove = listed;
        for run in &mut results.runs {
            if let Some(host) = &mut run.host {
                *host = run_on_host(world, host.kind, &run.run);
            }
        }
    }
    results.runs_unlisted |= lists_too_few(world, &results.runs);
    if failure.paused {
        results.idle = Some(error.clone());
        results.config_missing = false;
    } else if memo.failures >= IDLE_AFTER_FAILURES {
        results.idle = Some(format!(
            "{} passes in a row failed; the last: {error}",
            memo.failures
        ));
        results.config_missing = false;
    }
    write(world, &mut report, status::build(results));
    report
}

fn lists_too_few(world: &World<'_>, listed: &[LiveRun]) -> bool {
    world
        .ledger
        .runs(&world.project.repo)
        .map_or(true, |unfinished| {
            unfinished
                .iter()
                .any(|info| is_live(info) && !listed.iter().any(|run| run.run == info.id))
        })
}

fn is_live(info: &RunInfo) -> bool {
    let held_up = matches!(info.state, Some(State::Stuck | State::NeedsInfo));
    info.confirmed && !info.unreadable && !held_up
}

fn run_on_host(world: &World<'_>, kind: HostKind, run: &RunId) -> RunOnHost {
    let place = world.worker.host().and_then(|host| host.host_place(run));
    let unreachable = !world.view.online(Target::Host(kind));
    match place {
        Some(place) => RunOnHost {
            kind,
            workspace: place.workspace,
            unreachable,
            power: place.power,
            workspaces: place.workspaces,
            waits_on: place.waits_on,
        },
        None => RunOnHost {
            kind,
            workspace: super::runs::progress::build_name(run),
            unreachable,
            power: None,
            workspaces: Vec::new(),
            waits_on: None,
        },
    }
}

/// A status of `project` that does not hold the lease and says only why it is idle: `reason`.
pub(super) fn idle_not_holding(project: ProjectId, reason: String) -> FactoryStatus {
    let mut status = status::not_holding(
        project,
        NotHolding::NoToken {
            login: String::new(),
        },
    );
    status.not_holding = None;
    status.idle = Some(reason);
    status
}

/// Stores `status` as `me`'s record, at its next factory version.
pub(super) fn store_status(
    store: &mut Store,
    me: MachineId,
    status: FactoryStatus,
) -> Result<(), String> {
    let written = store.write_own_factory(me, FactoryBody::Status(status));
    match written.map(|(_, applied)| applied) {
        Ok(Applied::Stored) => Ok(()),
        Ok(other) => Err(format!("the status was not stored: {other:?}")),
        Err(error) => Err(format!("the status could not be written: {error}")),
    }
}

/// Writes `status` as this machine's record, and keeps it on the report.
fn write(world: &World<'_>, report: &mut PassReport, mut status: FactoryStatus) {
    status.credential = world.credential.clone();
    status.app_to_install.clone_from(&world.app_to_install);
    status.pool = if status.holds {
        let (pool, wall) = report.pool_read.clone().unwrap_or_else(|| {
            (
                world.pool.pool(world.clock.now()),
                pressure::at_ms(world.ledger.now_ms()),
            )
        });
        pressure::line(&pool, wall)
    } else {
        None
    };
    let mut store = lock(world.store);
    if let Err(error) = store_status(&mut store, world.me, status.clone()) {
        tracing::warn!(project = %status.project, "factory: {error}");
    }
    report.status = Some(status);
}

fn run_settings(world: &World<'_>) -> RunSettings {
    let project = world.project.id;
    let mut fleet = world.shared.factory.clone().unwrap_or_default();
    if let Some(own) = world.shared.project_factory.get(&project) {
        if !own.model.is_empty() {
            fleet.model.clone_from(&own.model);
        }
        if !own.effort.is_empty() {
            fleet.effort.clone_from(&own.effort);
        }
    }
    RunSettings {
        fleet,
        // A project on a host is paused by its host setting, where a fleet project is paused by
        // its factory setting.
        project: match world.project.host {
            Some(_) => foundry_proto::factory::ProjectFactory {
                paused: world
                    .shared
                    .project_host
                    .get(&project)
                    .is_some_and(|host| host.paused),
                director: world.director.to_owned(),
                builder: world
                    .shared
                    .project_factory
                    .get(&project)
                    .map(|own| own.builder.clone())
                    .unwrap_or_default(),
                ..Default::default()
            },
            None => foundry_proto::factory::ProjectFactory {
                director: world.director.to_owned(),
                ..world
                    .shared
                    .project_factory
                    .get(&project)
                    .cloned()
                    .unwrap_or_default()
            },
        },
        machines: world.shared.machines.clone(),
        claim_mode: claim_mode(world.shared, world.project.claims_on()),
        director: world.shared.director_of(project),
    }
}

/// The project's config: the copy of an unmoved head, else read at the head. `Ok(Err(why))` is
/// a file that is missing or does not load, which leaves the project idle; `Err` is a tracker
/// error, which ends the pass.
fn read_config(
    world: &World<'_>,
    memo: &mut Memo,
) -> Result<Result<ProjectConfig, config::Unread>, Failure> {
    let repo = &world.project.repo;
    let tracker = world.tracker;
    let branch = tracker.default_branch(repo)?;
    let head = tracker.branch_tip(repo, &branch)?;
    if memo.config.as_ref().is_some_and(|(at, _)| *at != head) {
        lock(&memo.reads).forget_all_pull_requests();
    }
    let config = match &memo.config {
        Some((at, config)) if *at == head => config.clone(),
        _ => {
            let config = config::read_for_pass(tracker, repo, &branch, &head)?;
            memo.config = Some((head, config.clone()));
            config
        }
    };
    Ok(config)
}

/// One pass that holds the lease.
struct Pass<'a, 'w> {
    world: &'a World<'w>,
    config: &'a ProjectConfig,
    ledger: &'a Ledger,
    settings: &'a RunSettings,
    results: PassResults,
    queue: Board,
    report: PassReport,
    memo: &'a mut Memo,
    /// Each issue's title, from the listings read.
    titles: BTreeMap<IssueKey, String>,
    notes: BTreeMap<RunId, String>,
    /// The pass's hold on the book, taken before the lease was checked.
    ticket: Ticket,
    claimed_on: Option<HostKind>,
    drafts: RefCell<Vec<StoredDirector>>,
}

const NOTE_CHARS: usize = 200;

fn capped(text: &str) -> String {
    text.chars().take(NOTE_CHARS).collect()
}

fn only_host_reason(kind: HostKind) -> String {
    format!(
        "only its {kind} switch (host:<project>) is on, and {kind} is overflow only, so nothing \
         is claimed; turn its factory on"
    )
}

fn vims_out(world: &World<'_>, kind: HostKind, state: Option<&HostState>) -> Option<String> {
    if let Some(why) = vims_settings_out(world, kind) {
        Some(why)
    } else if !world.view.online(Target::Host(kind)) || world.worker.host().is_none() {
        Some(format!("host {kind} does not answer"))
    } else if let Some(why) = state.and_then(|state| state.refused.clone()) {
        Some(why)
    } else if let Some(why) = vims_builder_out(world, kind) {
        Some(why)
    } else {
        state
            .and_then(|state| state.waits.as_ref())
            .map(|why| format!("a step waits on {}: {why}", kind.display_name()))
    }
}

fn vims_builder_out(world: &World<'_>, kind: HostKind) -> Option<String> {
    let factory = world.shared.project_factory.get(&world.project.id)?;
    placing::host_start_out(world.view, world.me, kind, &factory.builder)
}

fn vims_settings_out(world: &World<'_>, kind: HostKind) -> Option<String> {
    let project = world.project.id;
    let Some(host) = world
        .shared
        .project_host
        .get(&project)
        .filter(|host| host.on)
    else {
        return Some(format!("its {} switch is off", kind.display_name()));
    };
    let vims_login = super::vims::rules::fleet_login(world.shared);
    let logins = world
        .shared
        .project_factory
        .get(&project)
        .map_or(&[][..], |factory| factory.logins.as_slice());
    if host.paused {
        Some(format!("its {} claims are paused", kind.display_name()))
    } else if !matches!(logins, [only] if only.eq_ignore_ascii_case(&vims_login)) {
        Some(format!(
            "cannot overflow to {kind} while factory:<project>.logins is not host:{kind}.login \
             alone"
        ))
    } else if !host.login.eq_ignore_ascii_case(&vims_login) {
        Some(format!("host:<project>.login is not host:{kind}.login"))
    } else {
        None
    }
}

fn no_machine_reason(refused: &placing::Refused) -> String {
    if let Some(reason) = refused.of_allowed_machines() {
        reason
    } else if refused.all_gates {
        format!("waiting behind {} gate(s)", refused.gates)
    } else if refused.all_kept {
        format!("waiting behind {}", refused.kept_for.join(", "))
    } else if refused.paused {
        format!("{}{}", placing::MACHINES_PAUSED, refused.reasons.join("; "))
    } else {
        format!("no machine can take it now: {}", refused.reasons.join("; "))
    }
}

#[derive(Clone)]
struct NoMachine {
    reason: String,
    kept: bool,
    held: bool,
}

impl NoMachine {
    fn said(&self, vims_why: Option<&str>) -> String {
        if self.held {
            self.reason.clone()
        } else {
            and_vims_reason(&self.reason, vims_why)
        }
    }
}

fn and_vims_reason(reason: &str, why: Option<&str>) -> String {
    match why {
        Some(why) => format!("{reason}, and Vims cannot take it: {why}"),
        None => reason.to_owned(),
    }
}

/// Whose claim an issue in `triage` or `building` carries.
enum Found {
    Ours(RunId),
    Foreign,
    Nothing,
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// How many sessions `events` record launched, with the workspace and the id of the newest.
pub(crate) fn launched(
    events: &[foundry_proto::factory::RunEvent],
) -> (usize, Option<(WorkspaceId, SessionId)>) {
    let mut count = 0;
    let mut newest = None;
    for event in events.iter().filter(|e| e.event == names::SESSION_LAUNCHED) {
        count += 1;
        let id = |text: &str| text.parse::<uuid::Uuid>().ok();
        newest = match Event::from_parts(&event.event, &event.data) {
            Some(Event::SessionLaunched {
                worktree: Some(worktree),
                thread_id,
                ..
            }) => id(&worktree)
                .zip(id(&thread_id))
                .map(|(workspace, session)| (WorkspaceId(workspace), SessionId(session))),
            _ => None,
        };
    }
    (count, newest)
}

/// What `events` record of a run's placements: how many (its claim, each machine the claim
/// moved to, and each machine a resume or a feedback round picked), whether the newest was given
/// up before its session started, and the newest's machine while it waits for its session
/// (neither given up nor followed by a launch), with whether it is the claim's.
///
/// Read through `runs::progress::read_placement`, which owns the placement steps' format.
fn placements(
    events: &[foundry_proto::factory::RunEvent],
) -> (usize, bool, Option<(MachineId, bool)>) {
    let placement = read_placement(events);
    (placement.count, placement.given_up, placement.waiting)
}

/// One unfinished run with what its events say.
struct Known {
    info: RunInfo,
    events: Vec<foundry_proto::factory::RunEvent>,
    seen: super::runs::progress::Seen,
}

impl Known {
    fn host(&self) -> Option<HostKind> {
        Target::claimed_host(self.seen.machine.as_deref())
    }

    fn place(&self, worker: &dyn Worker) -> Option<HostPlace> {
        self.host()?;
        worker.host()?.host_place(&self.info.id)
    }
}

pub fn run_hosts(
    store: &Store,
    repo: &str,
) -> Result<BTreeMap<RunId, Option<HostKind>>, StoreError> {
    let finished = store.runs_with_event(repo, names::FINISHED)?;
    let claims = store.first_event_text(repo, names::CLAIMED, "machine")?;
    Ok(store
        .runs_of(repo)?
        .into_iter()
        .filter(|run| !finished.contains(run))
        .map(|run| {
            let machine = claims.get(&run).cloned().flatten();
            (run, Target::claimed_host(machine.as_deref()))
        })
        .collect())
}

/// Sets `project`'s entry of `book` from what its runs in `ledger` hold. The service does this
/// when it starts the project's tasks, whether the first time or after the project's token
/// changed, so that the project's runs are counted before its first pass has read anything.
/// A project that is no longer watched is [`Book::forget`]ten instead.
pub fn seed(
    book: &Book,
    ledger: &Ledger,
    project: ProjectId,
    repo: &str,
    login: &str,
) -> Result<(), StoreError> {
    let known = known_of(ledger, repo)?;
    let mut held = Pass::holding(
        &known,
        project,
        None,
        None,
        0,
        resume_asks::count_starting(ledger, repo)?,
        BTreeSet::new(),
    );
    held.queued = known
        .iter()
        .filter(|k| k.info.state == Some(State::Building))
        .filter_map(|k| {
            let (attempt, kind, ms) = ruling::queued(&k.events, gating::queued(&k.events))?;
            Some(Waited {
                run: k.info.id.clone(),
                attempt,
                kind,
                ms,
                login: login.to_owned(),
                provider: start::agent_of(&k.seen),
            })
        })
        .collect();
    book.seed(project, held);
    Ok(())
}

/// The unfinished runs of `repo` in `ledger`, each with its events.
fn known_of(ledger: &Ledger, repo: &str) -> Result<Vec<Known>, StoreError> {
    let mut known = Vec::new();
    for info in ledger.runs(repo)? {
        let events = if info.unreadable {
            Vec::new()
        } else {
            ledger.read(&info.id)?
        };
        let seen = read_progress(&events);
        known.push(Known { info, events, seen });
    }
    Ok(known)
}

/// The context of one run's steps, with the pass's snapshot and what the steps keep.
fn context<'c>(
    world: &'c World<'_>,
    ledger: &'c Ledger,
    settings: &'c RunSettings,
    config: &'c ProjectConfig,
    memo: &Memo,
) -> RunContext<'c> {
    RunContext {
        calls: Calls::new(world.tracker, world.worker, world.guard),
        view: world.view,
        ledger,
        project: world.project,
        config,
        settings,
        clock: world.clock,
        snapshot: memo.snapshot.clone(),
        reads: memo.reads.clone(),
        director: ledger.director_records(),
    }
}

const START_WAITS: &str = "the start waits for its machine: ";

impl<'a, 'w> Pass<'a, 'w> {
    fn ctx(&self, config: &'a ProjectConfig) -> RunContext<'a> {
        context(self.world, self.ledger, self.settings, config, self.memo)
    }

    fn config_of(&self, k: &Known) -> Result<ProjectConfig, RunError> {
        let config = run_config(self.config, k.info.base.as_deref());
        gating::with_its_reviewer(&self.ctx(self.config), &k.info.id, &k.events, config)
    }

    fn note(&mut self, run: &RunId, said: impl Into<String>) {
        let said = said.into();
        if ["error: ", "the resume waits", START_WAITS]
            .iter()
            .any(|kept| said.starts_with(kept))
        {
            self.notes.insert(run.clone(), said.clone());
        }
        self.report.runs.push((run.clone(), said));
    }

    fn title(&self, issue: IssueKey) -> String {
        // The listings read name the runs in `ready`, `triage` and `building`; a run in
        // `pr-open` is named from the snapshot, which holds every open issue the pass read.
        self.titles
            .get(&issue)
            .cloned()
            .or_else(|| {
                let snapshot = self.memo.snapshot.as_ref()?;
                snapshot.issue(issue).map(|i| i.title.clone())
            })
            .unwrap_or_default()
    }

    /// The unfinished runs of the project, each with its events.
    fn known(&self) -> Result<Vec<Known>, Ended> {
        Ok(known_of(self.ledger, &self.world.project.repo)?)
    }

    /// The book holds what the ledger now says this project's runs hold, and holds the machine
    /// of each run the ledger shows placed, by its claim or by a round. Called wherever a step
    /// may have recorded a run that holds a slot with no slot taken for it (a claim carried on,
    /// a claim that failed after it recorded), so that the count every project's pass claims
    /// against is the ledger's. A run the book holds whose session has started since stays held
    /// until its machine's samples count that session.
    fn recount(&mut self) -> Result<(), Ended> {
        let known = self.known()?;
        let held = Self::holding(
            &known,
            self.world.project.id,
            Some(self.world.view),
            Some(self.world.worker),
            self.memo.sessions(&self.drafts.borrow()),
            resume_asks::count_starting(self.world.ledger, &self.world.project.repo)?,
            self.memo.shadows_made(),
        );
        self.world.book.update(self.ticket, held);
        Ok(())
    }

    /// The machine `k` is placed on whose session has not started, of `waiting`, its newest
    /// placement's: a claim's while the run is confirmed, in `triage` and no launch was sent for
    /// it; a round's while the run is not stuck or waiting for questions, which makes no session
    /// until a person moves it on.
    fn placed(k: &Known, waiting: Option<(MachineId, bool)>) -> Option<MachineId> {
        let (machine, claim) = waiting?;
        let placed = if claim {
            k.info.confirmed
                && !k.info.session
                && matches!(k.info.state, None | Some(State::Triage))
        } else {
            !matches!(k.info.state, Some(State::Stuck | State::NeedsInfo))
        };
        placed.then_some(machine)
    }

    /// What this project's unfinished runs hold of the fleet, by their events and the session
    /// records `view` shows: a finished run, stuck included, holds no slot (`known_of`).
    fn holding(
        known: &[Known],
        project: ProjectId,
        view: Option<&dyn FleetView>,
        worker: Option<&dyn Worker>,
        drafting: u32,
        starting: u32,
        shadows: BTreeSet<String>,
    ) -> Held {
        let place = |k: &Known| worker.and_then(|worker| k.place(worker));
        Held {
            runs: count(
                known
                    .iter()
                    .filter(|k| holds_run_slot(&k.info, &k.events, place(k).as_ref()))
                    .count()
                    + usize::try_from(starting).unwrap_or(usize::MAX),
            ),
            gates: count(
                known
                    .iter()
                    .filter(|k| gating::gate_holds_slot(&k.events) || ruling::holds_slot(&k.events))
                    .count()
                    + usize::try_from(drafting).unwrap_or(usize::MAX),
            ),
            shadows,
            placing: known
                .iter()
                .map(|k| {
                    let (launches, session) = launched(&k.events);
                    let (placements, given_up, waiting) = placements(&k.events);
                    let record = session.zip(view).and_then(|((workspace, id), view)| {
                        let record = view.session_of(workspace)?;
                        (record.body.id == id).then_some((record.owner, record.version))
                    });
                    let placed = Self::placed(k, waiting);
                    let left = placed.filter(|machine| {
                        waiting.is_some_and(|(_, claim)| claim)
                            && view.is_some_and(|view| {
                                resume::claim_avoids(view, project, &k.events, &k.seen)
                                    .contains(machine)
                            })
                    });
                    Placing {
                        run: k.info.id.clone(),
                        launches,
                        session,
                        record,
                        state: k.info.state,
                        placements,
                        given_up,
                        placed: placed.filter(|_| left.is_none()),
                        left,
                        gate: gating::gate_session_workspace(&k.info.id, &k.events),
                    }
                })
                .collect(),
            queued: Vec::new(),
        }
    }

    fn resume_asks(&mut self) -> Result<(bool, BTreeSet<RunId>), Ended> {
        let mut asks = self
            .world
            .ledger
            .resume_asks()
            .of_project(&self.world.project.repo)?;
        asks.retain(|held| held.record.starting());
        lock(&self.memo.reads).retain_unanswered(&asks);
        let mut moved = false;
        let mut resumed = BTreeSet::new();
        for held in asks {
            let ctx = self.ctx(self.config);
            let said = match resumed::advance(&ctx, &held) {
                Ok(step) => {
                    moved |= !matches!(
                        step,
                        resumed::ResumedStep::Waiting | resumed::ResumedStep::WaitsFor(_)
                    );
                    match &step {
                        resumed::ResumedStep::Resumed => {
                            resumed.extend(resumed::next_of(&held.record.run));
                        }
                        resumed::ResumedStep::Withdrawn(why) => self.owe(&held.record, why),
                        _ => {}
                    }
                    match step {
                        resumed::ResumedStep::WaitsFor(why) => format!("the resume waits: {why}"),
                        step => format!("resumed: {step:?}"),
                    }
                }
                Err(error) => ending(error)?,
            };
            self.note(&held.record.run, said);
        }
        Ok((moved, resumed))
    }

    fn go(&mut self) -> Result<Option<Failure>, Ended> {
        let world = self.world;
        let mut known = self.known()?;
        // The fleet's slots: this project's runs hold what their events say, and every other
        // project's entry in the book holds theirs.
        let held = Self::holding(
            &known,
            world.project.id,
            Some(world.view),
            Some(world.worker),
            self.memo.sessions(&self.drafts.borrow()),
            resume_asks::count_starting(self.world.ledger, &self.world.project.repo)?,
            self.memo.shadows_made(),
        );
        let ticket = self.ticket;
        // Every pick of the pass, a claim's, a resume's or a feedback round's, counts what the
        // book holds of every project's runs, and is held there, under the book's lock, in the
        // name of the step's run.
        let booking = |step: Option<Step>| Booking {
            book: world.book,
            ticket,
            step,
        };
        // A project stopped since the pass checked its lease: nothing more is changed.
        if !world.book.begin(ticket, held) {
            return Err(Ended::Lost);
        }

        // The issues every listing below reads: one search a minute, or after a label write.
        self.refresh()?;
        let unlabelled = self.ensure_labels()?;
        // What the run steps keep is for the unfinished runs only.
        lock(&self.memo.reads).retain(|run| known.iter().any(|k| k.info.id == *run));

        let (moved, just_resumed) = self.resume_asks()?;
        if moved {
            known = self.known()?;
            self.recount()?;
        }

        // 3 and 4. The claims on issues in `triage` and `building` that no run of the ledger
        // holds: Foundry's are carried on, another factory's are foreign.
        let mut carry = Vec::new();
        let mut listed = BTreeSet::new();
        for state in [State::Triage, State::Building] {
            let listing = self.listing(state);
            for issue in listing.items {
                listed.insert(issue.number);
                self.titles.insert(issue.number, issue.title.clone());
                let ours = known.iter().any(|k| {
                    k.info.id.issue() == issue.number && (k.info.confirmed || k.info.unreadable)
                });
                if ours {
                    continue;
                }
                match self.found_claim(&issue)? {
                    Found::Ours(run) => carry.push(run),
                    Found::Foreign => self.foreign(&issue, state),
                    Found::Nothing => {}
                }
            }
        }
        self.memo.claims.retain(|issue, _| listed.contains(issue));
        let carried = !carry.is_empty();
        for run in carry {
            let ctx = self.ctx(self.config);
            let said = match start::advance(&ctx, &run, world.shared) {
                Ok(StartStep::NeedsMachine { reason }) => format!("{START_WAITS}{reason}"),
                Ok(step) => format!("carried on from its claim: {step:?}"),
                Err(error) => ending(error)?,
            };
            self.note(&run, said);
        }
        if carried {
            // A run carried on holds a slot and its machine from here, though no slot was
            // taken for it: the claims below must read it.
            self.recount()?;
        }

        // 5. Every run, then the feedback steps, before the claims as the issue orders them. On a
        // host, room goes first to wakes, then gates, then resumes and feedback rounds.
        let mut later = Vec::new();
        for k in self.in_order(&known) {
            let run = &k.info.id;
            if k.info.unreadable {
                self.note(
                    run,
                    "its events cannot be read: nothing was done and it holds a slot",
                );
                continue;
            }
            if just_resumed.contains(run) {
                self.note(run, "resumed in this pass: the next one reads its session");
                continue;
            }
            let stuck = k.info.state == Some(State::Stuck)
                || k.seen.stuck.is_some()
                || k.seen.stuck_stop.is_some();
            if !k.info.confirmed && !stuck {
                continue;
            }
            let pending = feedback::round_pending(&k.events);
            if pending || k.info.state == Some(State::PrOpen) {
                let config = match self.config_of(k) {
                    Ok(config) => config,
                    Err(error) => {
                        let said = ending(error)?;
                        self.note(run, said);
                        continue;
                    }
                };
                if !pending && gating::pr_open_unfinished(&k.events) {
                    let ctx = context(self.world, self.ledger, self.settings, &config, self.memo);
                    let said = match self.gate(&ctx, run, false, None) {
                        Ok(said) => said,
                        Err(error) => ending(error)?,
                    };
                    self.note(run, said);
                    continue;
                }
                let next = {
                    let ctx = context(self.world, self.ledger, self.settings, &config, self.memo);
                    merging::next_step(&ctx, run, &k.events, &|| self.world.newest(), self.world.me)
                };
                match next {
                    Ok(merging::Next::Later(said)) => {
                        if let Some(said) = said {
                            self.note(run, said);
                        }
                    }
                    Ok(merging::Next::Held(said)) => {
                        self.note(run, said.unwrap_or_else(|| "its merge was read".to_owned()));
                        continue;
                    }
                    Err(error) => {
                        let said = ending(error)?;
                        self.note(run, said);
                        continue;
                    }
                }
                later.push(k);
                continue;
            }
            let step = booking(Some(Step::of(k)));
            let worked =
                self.with_retry_slot(k, |pass| pass.work_run(k, &mut Reserved::sharing(&step)));
            let said = match worked {
                Ok(said) => said,
                Err(error) => ending(error)?,
            };
            self.note(run, said);
            if feedback::round_owns(&k.events) {
                later.push(k);
            }
        }

        for k in later {
            let step = booking(Some(Step::of(k)));
            let fed =
                self.with_retry_slot(k, |pass| pass.feedback(k, &mut Reserved::sharing(&step)));
            let said = match fed {
                Ok(said) => said,
                Err(error) => ending(error)?,
            };
            self.note(&k.info.id, said);
        }

        self.stuck_comments(&known)?;

        // 6. The claims.
        world.book.prune(ticket, self.results.pass);
        let claims = booking(None);
        let held = unlabelled
            .as_ref()
            .map(|failure| world.tracker.hide(&format!("{UNLABELLED}{}", failure.text)));
        self.claims(&known, &mut Reserved::sharing(&claims), held.as_deref())?;

        // 7. The sweeps: orphans for a machine heard from again, and finished runs.
        self.sweep()?;
        let room = Queueing {
            book: world.book,
            ticket,
            pass: self.results.pass,
        };
        if let Err(error) = shadow::drive(&self.ctx(self.config), world.shared, &room, world.me) {
            ending(error)?;
        }
        let driven = with_release_manager(
            world,
            &self.memo.asked,
            self.settings,
            ticket,
            self.results.pass,
            |asker| {
                let newest = || world.newest();
                drive::drive(
                    &self.ctx(self.config),
                    world.shared,
                    world.me,
                    &newest,
                    asker,
                )
            },
        );
        match driven {
            Ok(mut board) => {
                self.results.queue = board.line.take();
                self.queue = board;
            }
            Err(error) => {
                ending(error)?;
            }
        }
        self.host_idle();

        // 8. What the status says. Nothing is written after its read of the ledger, so the book
        // is set from the same read.
        let after = self.results_of()?;
        world.book.finish(
            ticket,
            Self::holding(
                &after,
                world.project.id,
                Some(world.view),
                Some(world.worker),
                self.memo.sessions(&self.drafts.borrow()),
                resume_asks::count_starting(self.world.ledger, &self.world.project.repo)?,
                self.memo.shadows_made(),
            ),
        );
        // The pass ran to its end: the marks of the other projects are seen once more.
        world.book.passed(ticket);
        Ok(unlabelled)
    }

    fn ticket(&self) -> Ticket {
        self.ticket
    }

    fn ensure_labels(&mut self) -> Result<Option<Failure>, Ended> {
        if self.memo.labels_exist {
            return Ok(None);
        }
        let world = self.world;
        if world.guard.check().is_err() {
            return Err(Ended::Lost);
        }
        let created = match world.tracker.ensure_labels(&world.project.repo) {
            Ok(created) => created,
            Err(error) => return Ok(Some(error.into())),
        };
        if !created.is_empty() {
            let names: Vec<_> = created.iter().map(|state| state.label()).collect();
            tracing::info!(project = %world.project.id, "factory: created the labels {}", names.join(", "));
        }
        self.memo.labels_exist = true;
        Ok(None)
    }

    /// Works `run`'s step with `step`. A run or feedback round whose create the host refused
    /// holds no slot: it takes one first, so the host may send the create again, and gives it
    /// back in the same pass when the retry was not sent.
    fn with_retry_slot<T>(&mut self, k: &Known, step: impl FnOnce(&mut Self) -> T) -> T {
        let world = self.world;
        let run = &k.info.id;
        let took = self.slotless(k)
            && world
                .book
                .take_run(self.ticket, self.settings.fleet.max_runs);
        if took && let Some(host) = world.worker.host() {
            host.grant(run);
        }
        let stepped = step(self);
        if took && self.slotless(k) {
            world.book.give_run(self.ticket);
            // The grant goes with the slot: no later step of the pass sends on it.
            if let Some(host) = world.worker.host() {
                host.revoke(run);
            }
        }
        stepped
    }

    fn place(&self, k: &Known) -> Option<HostPlace> {
        k.place(self.world.worker)
    }

    /// Whether `run` is on a host and its create was refused, so it holds no slot.
    fn slotless(&self, k: &Known) -> bool {
        refused_on_host(self.place(k).as_ref())
    }

    /// The runs in the order a pass works them. On a host the order is, stable: a run at rest
    /// with no gate in flight, whose next start is a wake; a run whose gate is in flight or whose
    /// pull request is reported; then the rest.
    fn in_order<'k>(&self, known: &'k [Known]) -> Vec<&'k Known> {
        let mut order: Vec<&Known> = known.iter().collect();
        if known.iter().any(|k| k.host().is_some()) {
            let class = |k: &&Known| {
                if k.host().is_none() {
                    return Turn::Round;
                }
                let gating = gating::gate_running(&k.events);
                let rested = self.place(k).is_some_and(|place| place.rested);
                if rested && !gating {
                    Turn::Wake
                } else if gating || k.info.pr_reported {
                    Turn::Gate
                } else {
                    Turn::Round
                }
            };
            order.sort_by_cached_key(class);
        }
        order
    }

    fn host_idle(&mut self) {
        let world = self.world;
        let Some(kind) = world
            .project
            .host
            .or_else(|| world.project.finishing.values().next().copied())
            .or(self.claimed_on)
            .or(world
                .project
                .overflow
                .filter(|&kind| vims_settings_out(world, kind).is_none()))
        else {
            self.memo.waiting_passes = 0;
            self.memo.silent_passes = 0;
            return;
        };
        let overflows = world.project.host.is_none() && world.project.overflow.is_some();
        let state = world
            .worker
            .host()
            .and_then(|host| host.host_state())
            .unwrap_or_default();
        let answering = world.view.online(Target::Host(kind)) && state.unasked.is_none();
        self.memo.waiting_passes = if state.waits.is_some() {
            self.memo.waiting_passes.saturating_add(1)
        } else {
            0
        };
        self.memo.silent_passes = if answering {
            0
        } else {
            self.memo.silent_passes.saturating_add(1)
        };
        let idle = if let Some(why) = state.refused.filter(|_| !overflows) {
            Some(why)
        } else if let Some(why) = state
            .waits
            .filter(|_| self.memo.waiting_passes >= IDLE_AFTER_FAILURES)
        {
            Some(format!(
                "a step has waited on {} for {} passes: {why}",
                kind.display_name(),
                self.memo.waiting_passes
            ))
        } else if self.memo.silent_passes >= IDLE_AFTER_FAILURES {
            Some(format!(
                "{} has not answered for {} passes",
                kind.display_name(),
                self.memo.silent_passes
            ))
        } else {
            None
        };
        if let Some(idle) = idle
            && self.results.idle.is_none()
        {
            self.results.idle = Some(world.tracker.hide(&idle));
        }
    }

    /// Reads the project's snapshot again when there is none, when it is [`SNAPSHOT_EVERY`]
    /// old, or when the tracker made a label write of the repo since it was read. A read that
    /// fails keeps the snapshot there was, and ends the pass.
    fn refresh(&mut self) -> Result<(), Ended> {
        let world = self.world;
        let repo = &world.project.repo;
        let now = world.clock.now();
        let due = match &self.memo.snapshot {
            None => true,
            Some(snapshot) => {
                snapshot.age(now) >= SNAPSHOT_EVERY
                    || world.tracker.label_writes(repo) != snapshot.label_writes
            }
        };
        if due {
            self.memo.snapshot = Some(Arc::new(world.tracker.snapshot(repo, now)?));
        }
        self.memo.refreshed = true;
        self.memo.tell(self.memo.snapshot.clone());
        Ok(())
    }

    /// The open issues in `state`, from the snapshot this pass read.
    fn listing(&self, state: State) -> Listing<IssueSummary> {
        match &self.memo.snapshot {
            Some(snapshot) => snapshot.listing(state),
            // `go` reads the snapshot before any listing, so this is never met.
            None => Listing {
                items: Vec::new(),
                cut: true,
            },
        }
    }

    /// Whose claim `issue` carries: a run of Foundry's, named by Foundry's newest claim
    /// comment or, with no claim comment at all, by the fleet's workspace names; another
    /// factory's, or Foundry's at a host; another login's comment is none; or nothing at all.
    /// The comments are read again once the issue's `updatedAt` in the snapshot has moved since
    /// they were last read, or [`RUN_READS_BACKSTOP`] after that read; until then the claim they
    /// showed is used.
    fn found_claim(&mut self, issue: &IssueSummary) -> Result<Found, Ended> {
        let world = self.world;
        let repo = &world.project.repo;
        let now = world.clock.now();
        let claim = match self.memo.kept_claim(issue.number, now) {
            Some(claim) => claim,
            None => {
                let comments = world.tracker.issue_comments(repo, issue.number)?;
                let claim = newest_claim(&comments, &world.project.identity());
                self.memo.keep_claim(issue.number, &claim, now);
                claim
            }
        };
        match claim {
            // A claim at a host is the project's own when the project is on that kind of host,
            // and another factory's otherwise. A project on a host whose own claim names a
            // machine has a fleet run from before the host was turned on, which the coordinator
            // refuses while such a run has not ended (#555): it is carried on at that machine.
            Some(Claim::Foundry {
                target: Target::Host(kind),
                run,
                ..
            }) if !world.project.owns_host_claim(kind, &run) => Ok(Found::Foreign),
            Some(Claim::Foundry { run, .. })
                if run.repo().eq_ignore_ascii_case(repo) && run.issue() == issue.number =>
            {
                Ok(Found::Ours(run))
            }
            Some(_) => Ok(Found::Foreign),
            None => {
                let next = self.ledger.next_attempt(repo, issue.number)?;
                for attempt in (1..=next).rev() {
                    if let Ok(run) = RunId::new(repo, issue.number, attempt)
                        && world
                            .view
                            .workspace_named(world.project.id, &build_name(&run))
                            .is_some()
                    {
                        return Ok(Found::Ours(run));
                    }
                }
                Ok(Found::Nothing)
            }
        }
    }

    fn foreign(&mut self, issue: &IssueSummary, state: State) {
        let claim = ForeignClaim {
            issue: issue.number,
            title: issue.title.clone(),
            state: state.name().to_owned(),
        };
        self.report.foreign.push(claim.clone());
        self.results.foreign.push(claim);
    }

    /// The `limits.minutes` check of a run in `triage` or `building`, with what the host left out
    /// of its time: what the pass says when the limit ended the run, `None` when it goes on.
    fn time_limit(&self, ctx: &RunContext<'_>, k: &Known) -> Result<Option<String>, RunError> {
        if !matches!(k.info.state, None | Some(State::Triage | State::Building)) {
            return Ok(None);
        }
        let excused = self.place(k).map(|place| place.excused).unwrap_or_default();
        Ok(match building::time_limit(ctx, &k.info.id, &excused)? {
            LimitStep::Stopped { reason } => Some(format!("stuck: {reason}")),
            step @ (LimitStep::Abandoned | LimitStep::Ended) => Some(format!("limit: {step:?}")),
            LimitStep::Within | LimitStep::Skipped { .. } => None,
        })
    }

    /// One run through its steps, routed as each step's module says.
    fn work_run(&mut self, k: &Known, reserved: &mut Reserved<'_>) -> Result<String, RunError> {
        let world = self.world;
        let run = &k.info.id;
        let state = k.info.state;
        let config = self.config_of(k)?;
        let ctx = context(self.world, self.ledger, self.settings, &config, self.memo);
        let gate_holds = k.info.pr_reported || k.seen.pass.is_some();
        // A session that may be at work on a machine cut off for 15 minutes is an interruption
        // with its pull request reported too (#367): the resume step has the run, and a gate in
        // flight, which is not read while the session may be at work, does not hide it.
        let resume_has_it = gate_holds && resume::takes_from_the_gate(&ctx, &k.events);
        if gating::gate_running(&k.events) && !resume_has_it {
            let slotless = !gating::gate_holds_slot(&k.events);
            if (slotless
                || gating::gate_session_running(&k.events)
                || k.seen.working_since.is_some())
                && let Some(said) = self.time_limit(&ctx, k)?
            {
                return Ok(said);
            }
            // A gate in flight is polled, its slot already counted. One at a host not yet made, or
            // one that waits for its machine to hear, holds none, so the pass takes one for it.
            return self.gate(&ctx, run, slotless, None);
        }
        if let Some(said) = self.stop_by_hand(&ctx, k)? {
            return Ok(said);
        }
        if let Some(said) = self.time_limit(&ctx, k)? {
            return Ok(said);
        }
        if (!gate_holds || resume_has_it)
            && matches!(
                state,
                None | Some(State::Triage | State::Building | State::Stuck)
            )
        {
            let waiting = building::waits_for_a_machine(&k.events);
            let waited = holds_slot(&k.info) && waiting;
            let resumed = resume::advance(&ctx, run)?;
            let start_waits = matches!(state, None | Some(State::Triage))
                && matches!(resumed, ResumeStep::Skipped { .. })
                && start::start_waits_for_its_machine(&ctx, &k.seen, world.shared);
            let goes_on = !start_waits && !matches!(resumed, ResumeStep::NeedsMachine(_));
            if goes_on && waiting && building::waits_for_a_machine(&ctx.ledger.read(run)?) {
                if waited && !self.take_run() {
                    return Ok(NO_SLOT_TO_RESUME.into());
                }
                building::end_machine_wait(&ctx, run, CauseStep::Advance)?;
            }
            match resumed {
                ResumeStep::Skipped { .. } | ResumeStep::Moved { .. } => {}
                ResumeStep::NeedsMachine(placing) => {
                    if let (Some(kind), resume::Placing::Resume { .. }) = (k.host(), &placing) {
                        if !world.view.online(Target::Host(kind)) {
                            return Ok(format!(
                                "the resume waits for host {kind}: it does not answer"
                            ));
                        }
                        if let Some(why) =
                            placing::host_start_out(world.view, world.me, kind, &k.seen.builder)
                        {
                            return Ok(format!("the resume waits for host {kind}: {why}"));
                        }
                        let target = Target::Host(kind);
                        return Ok(format!("resume: {:?}", resume::placed(&ctx, run, target)?));
                    }
                    let who = placing::For::project(
                        &world.project.fleet_login,
                        world.shared,
                        world.project.id,
                    )
                    .heard_in(world.project.id)
                    .run_on(world.shared, start::agent_of(&k.seen))
                    .built_by(&k.seen.builder);
                    let avoid: &[MachineId] = match &placing {
                        resume::Placing::MovedClaim { avoid } => avoid,
                        resume::Placing::Resume { .. } => &[],
                    };
                    if who.only_allows(avoid) {
                        let ended = resume::nowhere_to_move(&ctx, run)?;
                        return Ok(format!("resume: {ended:?}"));
                    }
                    if waited && !self.take_run() {
                        return Ok(NO_SLOT_TO_RESUME.into());
                    }
                    let placed = placing::place_claim(
                        world.view,
                        world.shared,
                        who,
                        reserved,
                        &[],
                        avoid,
                        Work::Other,
                    );
                    let said = match placed {
                        // Its machine is reserved now, whatever the ledger shows of it later.
                        Ok(target) => resume::placed(&ctx, run, target)
                            .map(|placed| format!("resume: {placed:?}")),
                        Err(refused) => {
                            building::note_machine_wait(&ctx, run, CauseStep::Advance, &refused)
                                .map(|()| {
                                    format!(
                                        "the resume waits for a machine: {}",
                                        refused.reasons.join("; ")
                                    )
                                })
                        }
                    };
                    if waited && building::waits_for_a_machine(&ctx.ledger.read(run)?) {
                        world.book.give_run(self.ticket());
                    }
                    return said;
                }
                other => return Ok(format!("resume: {other:?}")),
            }
        }
        let resuming = ctx.ledger.resume_starting(run)?;
        if !resuming && !matches!(state, None | Some(State::Triage | State::NeedsInfo)) {
            match stop::reconcile(&ctx, run)? {
                ReconcileStep::Unchanged
                | ReconcileStep::Skipped { .. }
                | ReconcileStep::Archived { .. } => {}
                // A run whose end is being wound up is touched by no other step.
                other => return Ok(format!("reconcile: {other:?}")),
            }
        }
        match state {
            None | Some(State::Triage) => {
                if feedback::round_owns(&k.events) {
                    return Ok("the feedback round carries it".into());
                }
                Ok(match start::advance(&ctx, run, world.shared)? {
                    StartStep::NeedsMachine { reason } => format!("{START_WAITS}{reason}"),
                    step => format!("start: {step:?}"),
                })
            }
            Some(State::Building) => {
                let step = building::advance(&ctx, run)?;
                let mut said = format!("build: {step:?}");
                let gated = matches!(step, BuildStep::ReadyForGate { .. } | BuildStep::Ruling(_));
                if let BuildStep::Ruling(ruled) = &step {
                    let may_place = matches!(ruled, ruling::Ruling::Ask(_));
                    said = format!("{said}; {}", self.gate(&ctx, run, may_place, Some(ruled))?);
                } else if gated {
                    let forwarded = feedback::forward(&ctx, run)?;
                    if forwarded.holds_the_gate() {
                        said = format!("{said}; the gate waits: {forwarded:?}");
                    } else {
                        said = format!("{said}; {}", self.gate(&ctx, run, true, None)?);
                    }
                } else if !gating::gate_running(&k.events) {
                    let forwarded = feedback::forward(&ctx, run)?;
                    if forwarded.comments > 0 || forwarded.body_edit {
                        said = format!("{said}; forwarded {forwarded:?}");
                    }
                }
                Ok(said)
            }
            Some(State::NeedsInfo | State::Stuck) => {
                Ok(format!("build: {:?}", building::advance(&ctx, run)?))
            }
            Some(other) => Ok(format!("left in {}", other.label())),
        }
    }

    fn take_run(&self) -> bool {
        self.world
            .book
            .take_run(self.ticket(), self.settings.fleet.max_runs)
    }

    fn stop_by_hand(
        &mut self,
        ctx: &RunContext<'_>,
        k: &Known,
    ) -> Result<Option<String>, RunError> {
        if !k.seen.stop_requested || !matches!(k.info.state, Some(State::Building | State::Stuck)) {
            return Ok(None);
        }
        ruling::end_on_stop(ctx, &k.info.id)?;
        Ok(match stop::advance(ctx, &k.info.id)? {
            StopStep::Skipped { .. } => None,
            StopStep::GateHolds => Some(self.gate(ctx, &k.info.id, true, None)?),
            StopStep::Stuck { .. } => Some("stuck: stopped by hand".into()),
            other => Some(format!("stop: {other:?}")),
        })
    }

    /// The gate step of `run`, with what it says.
    /// A gate slot of the fleet is taken for the step, and given back when it placed no gate.
    fn gate(
        &mut self,
        ctx: &RunContext<'_>,
        run: &RunId,
        may_place: bool,
        ruled: Option<&ruling::Ruling>,
    ) -> Result<String, RunError> {
        let book = self.world.book;
        let ticket = self.ticket();
        let taken = may_place && book.take_gate(ticket, self.settings.fleet.max_gates, Some(run));
        let mut slots = Slots {
            runs_free: 0,
            gates_free: u32::from(taken),
        };
        let room = Queueing {
            book,
            ticket,
            pass: self.results.pass,
        };
        let step = match ruled {
            Some(ruled) => ruling::advance(ctx, run, self.world.shared, &mut slots, &room, ruled),
            None => gating::advance(ctx, run, self.world.shared, &mut slots, &room),
        };
        if taken && slots.gates_free > 0 {
            book.give_gate(ticket);
        }
        let step = step?;
        if !matches!(step, GateStep::Queued | GateStep::Waiting { .. }) {
            book.leave(ticket, run);
        }
        match &step {
            GateStep::BackingOff { passes_left } => {
                self.results.gate_infra.push(run.clone());
                self.results.gate_infra_detail.push(GateInfraDetail {
                    run: run.clone(),
                    reason: String::new(),
                    failures: 0,
                    passes_left: *passes_left,
                });
            }
            GateStep::Waiting { reason } => {
                self.notes.insert(run.clone(), reason.clone());
            }
            _ => {}
        }
        Ok(format!("gate: {step:?}"))
    }

    /// The feedback step of a run in `pr-open`, or one a round owns.
    /// A run slot of the fleet is taken only once feedback is found and a round can start, and
    /// given back when no round took it.
    fn feedback(&mut self, k: &Known, reserved: &mut Reserved<'_>) -> Result<String, RunError> {
        let run = &k.info.id;
        let config = self.config_of(k)?;
        let ctx = context(self.world, self.ledger, self.settings, &config, self.memo);
        if k.info.state == Some(State::PrOpen) {
            match stop::reconcile(&ctx, run)? {
                ReconcileStep::Unchanged => {
                    if feedback::resolves_unasked(&ctx, run, &k.events) {
                        let guard = ctx.calls.guard();
                        feedback::ask_to_resolve_conflicts(
                            ctx.ledger,
                            guard,
                            run,
                            CauseStep::Pass,
                        )?;
                    }
                }
                ReconcileStep::Skipped { .. } | ReconcileStep::Archived { .. } => {}
                other => return Ok(format!("reconcile: {other:?}")),
            }
        }
        if feedback::round_pending(&k.events) {
            if let Some(said) = self.stop_by_hand(&ctx, k)? {
                return Ok(said);
            }
            if k.info.state == Some(State::Building)
                && let Some(said) = self.time_limit(&ctx, k)?
            {
                return Ok(said);
            }
        }
        let book = self.world.book;
        let ticket = self.ticket();
        // First with no slot: the read of GitHub, when one is due, then holds none of the
        // fleet's, so another project's claim is not held up by a slow `gh`. A read that finds
        // nothing starts no round and is done. One that found feedback and had no slot to start
        // its round says `no run slot is free` (and records what it found, so the next read
        // goes to that round): only then is a slot taken, if one is free, and the step run once
        // more. A round under way holds its slot already, unless it waits for an allowed machine.
        let mut none = Slots {
            runs_free: 0,
            gates_free: 0,
        };
        let mut step = feedback::advance(&ctx, run, self.world.shared, &mut none, reserved)?;
        if (k.info.state == Some(State::PrOpen) || building::waits_for_a_machine(&k.events))
            && matches!(&step, FeedbackStep::Waiting { reason } if reason == feedback::NO_SLOT)
            && self.take_run()
        {
            let mut slots = Slots {
                runs_free: 1,
                gates_free: 0,
            };
            let again = feedback::advance(&ctx, run, self.world.shared, &mut slots, reserved);
            if slots.runs_free > 0 {
                book.give_run(ticket);
            }
            step = again?;
        }
        if let FeedbackStep::Waiting { reason } = &step {
            self.notes.insert(run.clone(), reason.clone());
            let waiting = Waiting {
                issue: run.issue(),
                title: self.title(run.issue()),
                reason: reason.clone(),
                run: Some(run.clone()),
                high_priority: false,
                postponed: false,
                blocked_by: vec![],
                blockers_read: false,
                director: None,
            };
            self.results.feedback_waiting.push(waiting);
        }
        if matches!(step, FeedbackStep::Decided { .. }) {
            ctx.reads().forget_pull_request(run);
        }
        Ok(format!("feedback: {step:?}"))
    }

    /// Step 6: ready issues claimed, `priority:high` ones first and each group oldest first,
    /// while a slot is free and placement has a machine.
    fn claims(
        &mut self,
        known: &[Known],
        reserved: &mut Reserved<'_>,
        held: Option<&str>,
    ) -> Result<(), Ended> {
        let book = self.world.book;
        let ticket = self.ticket();
        let max = self.settings.fleet.max_runs;
        let world = self.world;
        let repo = world.project.repo.clone();
        let listing = self.listing(State::Ready);
        // A claim fetches its issue live, but a snapshot this old may leave out what is ready
        // now and offer what is not: nothing is claimed from it.
        let stale = self
            .memo
            .snapshot
            .as_ref()
            .is_none_or(|snapshot| snapshot.age(world.clock.now()) > SNAPSHOT_CLAIM_AGE);
        let mut issues = listing.items;
        issues.sort_by_key(|issue| issue.number);
        issues.dedup_by_key(|issue| issue.number);
        // A `priority:high` issue comes before the project's other ready issues, and each group
        // stays oldest first: the sort is stable, and after the dedup, so two entries of one
        // issue are always next to each other. The label orders this project's issues only:
        // which project gets a free machine is the `Book`'s.
        issues.sort_by_key(|issue| !high_priority(issue));
        self.memo
            .blockers
            .retain(|n, _| issues.iter().any(|issue| issue.number == *n));
        let paused = start::claims_paused(self.settings);
        let pool = world.pool.pool(world.clock.now());
        let (wall, zone) = (pressure::at_ms(world.ledger.now_ms()), world.zone);
        self.report.pool_read = Some((pool.clone(), wall));
        // Why a claim of this pass that took a new slot found no machine, and whether some
        // machine was kept for a stronger waiting project. Each later issue waits with it, save
        // one whose claim takes no new slot when a machine was kept: no machine is kept from
        // that claim, and its own refusal is not kept here, as it would hide the kept machines
        // from the later claims that take a new slot.
        let mut no_machine: Option<NoMachine> = None;
        let mut no_room = false;
        // Whether an unblocked ready issue was left for want of a slot or a machine, which makes
        // the project a waiting one. A claim that placement gave a machine and that was then
        // skipped, refused, abandoned or failed does not: keeping machines back for it would
        // not help it.
        let mut left = false;
        // What the host says of the project is read before the loop and again after a claim,
        // which may have left a step waiting.
        let host_kind = world.project.claims_on();
        let mut host_state = host_kind.and(world.worker.host().and_then(|host| host.host_state()));
        let on = start::new_build_agent(self.settings);
        let overflow_kind = world.project.overflow.filter(|_| on.is_claude());
        let overflow_to = |state: Option<&HostState>| {
            overflow_kind.map(|kind| vims_out(world, kind, state).map_or(Ok(kind), Err))
        };
        let mut overflow = overflow_to(host_state.as_ref());
        let hidden = |out: &Option<Result<HostKind, String>>| match out {
            Some(Err(why)) => Some(world.tracker.hide(why)),
            _ => None,
        };
        let mut vims_why = hidden(&overflow);
        let only_host = world.project.host.map(only_host_reason);
        if let Some(why) = &only_host {
            self.results.idle = Some(world.tracker.hide(why));
        }
        let to_remove: BTreeSet<IssueKey> = world
            .worker
            .host()
            .filter(|_| !issues.is_empty())
            .and_then(|host| host.to_remove())
            .unwrap_or_default()
            .into_iter()
            .filter(|ws| ws.waits_on.is_some() && ws.run.repo().eq_ignore_ascii_case(&repo))
            .map(|ws| ws.run.issue())
            .collect();
        let mut refreshed = false;
        for issue in issues {
            let n = issue.number;
            self.titles.insert(n, issue.title.clone());
            let of_issue: Vec<&Known> = known.iter().filter(|k| k.info.id.issue() == n).collect();
            let director = up_next_director(&self.drafts.borrow(), &repo, n, || {
                self.ledger.next_attempt(&repo, n).ok()
            });
            let wait_on = |pass: &mut Self, reason: String, blockers: Option<&[Blocker]>| {
                let waiting = Waiting {
                    issue: n,
                    title: issue.title.clone(),
                    reason,
                    run: None,
                    high_priority: high_priority(&issue),
                    postponed: postponed(&issue.labels),
                    blocked_by: blockers.map_or_else(Vec::new, |found| issue_refs(&repo, found)),
                    blockers_read: blockers.is_some(),
                    director,
                };
                pass.report.waiting.push(waiting.clone());
                pass.results.ready.push(waiting);
            };
            let wait = |pass: &mut Self, reason: String| {
                let read = pass
                    .memo
                    .blockers
                    .get(&n)
                    .map(|kept| kept.found.blockers.clone());
                wait_on(pass, reason, read.as_deref());
            };
            // The issue waits for want of a slot or a machine: the one way to set `left`.
            let mut leave = |pass: &mut Self, reason: String| {
                left = true;
                wait(pass, reason);
            };
            if of_issue.iter().any(|k| gating::gate_running(&k.events)) {
                wait(self, GATE_RUNNING.into());
                continue;
            }
            // Its events cannot be read, so the claim would end every pass at them: the issue
            // waits, and the run is not counted as a slot freed for it.
            if of_issue.iter().any(|k| k.info.unreadable) {
                wait(self, UNREADABLE_RUN.into());
                continue;
            }
            if let Some(pause) = paused {
                wait(self, pause.reason().into());
                continue;
            }
            if let Some(why) = &only_host {
                wait(self, why.clone());
                continue;
            }
            if let Some(why) = held {
                wait(self, why.to_owned());
                continue;
            }
            let vims = overflow
                .as_ref()
                .and_then(|out| out.as_ref().ok().copied())
                .filter(|_| !no_room);
            if stale {
                wait(self, STALE_SNAPSHOT.into());
                continue;
            }
            if postponed(&issue.labels) {
                wait(self, POSTPONED_WAIT.into());
                continue;
            }
            if let Some(why) = self.stuck_hold(n, known, &mut refreshed)? {
                wait(self, why);
                continue;
            }
            if let Some(why) = pressure::hold(
                self.settings.fleet.pool,
                &pool,
                high_priority(&issue),
                wall,
                zone,
            ) {
                let why = self
                    .memo
                    .kept_blocked(&repo, n, world.clock.now())
                    .unwrap_or(why);
                wait(self, why);
                continue;
            }
            if to_remove.contains(&n) {
                wait(self, VIMS_TO_REMOVE.into());
                continue;
            }
            // The issue's own triage runs that have no session end with this claim, and leave
            // their slot to it.
            let freed = of_issue
                .iter()
                .filter(|k| {
                    holds_run_slot(&k.info, &k.events, self.place(k).as_ref())
                        && matches!(k.info.state, None | Some(State::Triage))
                        && !k.info.session
                })
                .count();
            if let Some(refusal) = &no_machine
                && !(freed > 0 && refusal.kept)
                && (refusal.held || vims.is_none())
            {
                leave(self, refusal.said(vims_why.as_deref()));
                continue;
            }
            // Read before the blockers, so an issue the limit holds back costs no read. Such an
            // issue counts as unblocked for the waiting mark, unless a verdict kept from an
            // earlier read, which costs none, still says it is blocked.
            if freed == 0 && book.runs_free(max) == 0 {
                if self
                    .memo
                    .kept_blocked(&repo, n, world.clock.now())
                    .is_some()
                {
                    wait(self, NO_SLOT.into());
                } else {
                    leave(self, NO_SLOT.into());
                }
                continue;
            }
            // The snapshot holds every issue of its listing, and is not stale here.
            let Some(snapped) = self.memo.snapshot.as_ref().and_then(|s| s.issue(n)) else {
                wait(self, STALE_SNAPSHOT.into());
                continue;
            };
            let now = world.clock.now();
            // Blocked as last read, unchanged since and read recently: it waits, with no read.
            // Else it is read live, once. The body is the snapshot's, as #412 asks; #463 has the
            // claim check its live body's Depends on.
            let blocked = match self.memo.kept_blocked(&repo, n, now) {
                Some(blocked) => Some(blocked),
                None => {
                    let read = read_blockers(world.tracker, &repo, n, &snapped.body)?;
                    let blocked = read.reason(&repo);
                    let kept = KeptRead::new(read, &snapped.updated_at, now);
                    self.memo.blockers.insert(n, kept);
                    blocked
                }
            };
            if let Some(blocked) = blocked {
                wait(self, blocked);
                continue;
            }
            // The slot is taken now, under the book's lock: another project's pass may have
            // taken the last one since it was read.
            let taken = freed == 0;
            // Asked before the slot is taken, so the pass's own count does not yet include the
            // run it is about to claim, and again before each claim of the pass.
            // A claim that takes no new slot reuses that of its own cut-short triage run, so it
            // takes nothing a waiting project could use and is not held back.
            let mut kept = if taken {
                book.stronger_waiting(ticket, world.shared)
            } else {
                Vec::new()
            };
            for keep in &mut kept {
                keep.only_where_heard = overflow_kind.is_some();
            }
            if taken && !book.take_run(ticket, max) {
                leave(self, NO_SLOT.into());
                continue;
            }
            let give_back = |book: &Book| {
                if taken {
                    book.give_run(ticket);
                }
            };
            // A machine of the fleet is picked and held under the book's lock: another project's
            // pass may have placed a run on it since this one began.
            let place = |reserved: &mut Reserved<'_>, kept: &[placing::Kept]| {
                placing::place_claim(
                    world.view,
                    world.shared,
                    placing::For::project(
                        &world.project.fleet_login,
                        world.shared,
                        world.project.id,
                    )
                    .heard_in(world.project.id)
                    .run_on(world.shared, on)
                    .built_by(&self.settings.project.builder),
                    reserved,
                    kept,
                    &[],
                    Work::Fresh,
                )
            };
            let target = match place(reserved, &kept) {
                Ok(target) => target,
                Err(refused) => {
                    let kept = !refused.kept_for.is_empty();
                    let refusal = NoMachine {
                        reason: no_machine_reason(&refused),
                        kept,
                        held: kept && place(&mut reserved.counting(), &[]).is_ok(),
                    };
                    if taken {
                        no_machine = Some(refusal.clone());
                    }
                    if refusal.held {
                        give_back(book);
                        leave(self, refusal.said(vims_why.as_deref()));
                        continue;
                    }
                    let room = vims.map(|kind| {
                        world
                            .worker
                            .host()
                            .map_or(Ok(()), |host| host.room(false))
                            .map(|()| Target::Host(kind))
                    });
                    match room {
                        Some(Ok(target)) => target,
                        Some(Err(why)) => {
                            no_room = true;
                            vims_why = Some(world.tracker.hide(&why));
                            give_back(book);
                            leave(self, refusal.said(vims_why.as_deref()));
                            continue;
                        }
                        None => {
                            give_back(book);
                            leave(self, refusal.said(vims_why.as_deref()));
                            continue;
                        }
                    }
                }
            };
            let ctx = self.ctx(self.config);
            let outcome = match start::claim(&ctx, self.world.shared, n, target) {
                Ok(outcome) => outcome,
                Err(error) => {
                    give_back(book);
                    // The claim may have recorded its run before it failed: that run holds its
                    // slot and its machine, whatever the error, so the ledger is read before
                    // the pick is let go. If it cannot be read, the pass ends below or the next
                    // one counts it again.
                    let _ = self.recount();
                    book.unclaimed(ticket);
                    let said = ending(error)?;
                    wait(self, said);
                    continue;
                }
            };
            match outcome {
                ClaimOutcome::Claimed { run } => {
                    book.grant(ticket);
                    self.report.claimed.push(run.clone());
                    // Its machine is held now, whatever the ledger shows of it later. A host
                    // has no machine to hold.
                    book.claimed(ticket, &run);
                    if let Target::Host(kind) = target {
                        self.claimed_on = Some(kind);
                    }
                    let ctx = self.ctx(self.config);
                    let started = start::advance(&ctx, &run, world.shared);
                    let said = match started {
                        Ok(step) => match step {
                            StartStep::Started { .. } => "claimed, session started".to_owned(),
                            StartStep::NeedsMachine { reason } => {
                                format!("{START_WAITS}{reason}")
                            }
                            other => format!("claimed on {target}: {other:?}"),
                        },
                        Err(error) => format!("claimed on {target}; {}", ending(error)?),
                    };
                    self.note(&run, said);
                    host_state =
                        host_kind.and(world.worker.host().and_then(|host| host.host_state()));
                    overflow = overflow_to(host_state.as_ref());
                    if !no_room {
                        vims_why = hidden(&overflow);
                    }
                }
                ClaimOutcome::Skipped { reason } => {
                    book.unclaimed(ticket);
                    give_back(book);
                    wait(self, reason);
                }
                ClaimOutcome::Blocked { reason, blockers } => {
                    book.unclaimed(ticket);
                    give_back(book);
                    wait_on(self, reason, Some(&blockers));
                }
                ClaimOutcome::Refused { .. } | ClaimOutcome::Abandoned { .. } => {
                    book.unclaimed(ticket);
                    give_back(book);
                }
            }
        }
        // A project is waiting when its claim step ends with an unblocked ready issue left for
        // want of a slot or a machine, and its claims are not paused.
        if paused.is_some() || !left {
            book.stop_waiting(ticket);
        } else {
            let name = world
                .shared
                .project(world.project.id)
                .map_or(repo.as_str(), |p| p.name.as_str());
            book.wait(ticket, self.results.pass, &world.project.fleet_login, name);
        }
        Ok(())
    }

    /// Step 7: finished runs swept by the reconcile every [`STUCK_READ_EVERY`], and the
    /// orphans of every run archived when a machine is heard from again.
    fn sweep(&mut self) -> Result<(), Ended> {
        let world = self.world;
        let now = world.clock.now();
        let online = world.view_online();
        self.memo.orphans_owed |= lock(&self.memo.reads).take_owed_archive();
        let heard_again = self.memo.orphans_owed
            || match &self.memo.online {
                None => true,
                Some(before) => online.iter().any(|machine| !before.contains(machine)),
            };
        let sweep_due = self
            .memo
            .swept
            .is_none_or(|at| now.saturating_sub(at) >= STUCK_READ_EVERY);
        if !heard_again && !sweep_due {
            return Ok(());
        }
        if sweep_due {
            if self.memo.sweep_unfinished {
                // The retry of a sweep that ended part way: should it end part way too, the
                // next sweep waits for STUCK_READ_EVERY, so one run cannot fail every pass.
                self.memo.swept = Some(now);
                self.memo.sweep_unfinished = false;
            } else {
                self.memo.sweep_unfinished = true;
            }
        }
        let repo = world.project.repo.clone();
        let runs = lock(world.store).runs_of(&repo)?;
        let mut owed = false;
        let after = self.memo.sweep_after.clone();
        for run in runs {
            // A sweep that ended part way goes on from the run after the one it stopped at.
            let in_sweep = sweep_due && after.as_ref().is_none_or(|after| run > *after);
            // A run finished is known by the memo, or asked of the store with no row read.
            // The pass reads a run's events itself only for its orphans: the reconcile reads
            // them for its own sake.
            let finished = in_sweep
                && (self.memo.finished.contains_key(&run)
                    || lock(world.store).run_has_event(&run, names::FINISHED)?);
            if finished {
                let ctx = self.ctx(self.config);
                match stop::reconcile(&ctx, &run) {
                    Ok(ReconcileStep::Archived { workspaces }) => {
                        self.report.archived.extend(workspaces);
                    }
                    Ok(_) => {}
                    // A finished run whose events this build cannot read (a row that does not
                    // decode) is the run's own. Any other store error ends the pass, as it did.
                    Err(RunError::Store(StoreError::Json(_))) => {
                        self.note(&run, UNREADABLE_SWEPT);
                    }
                    Err(error) => {
                        // Should the error end the pass, the next sweep goes on after this run.
                        self.memo.sweep_after = Some(run.clone());
                        let said = ending(error)?;
                        self.note(&run, said);
                    }
                }
            }
            if !heard_again {
                continue;
            }
            // A run whose events this build cannot read (a newer build's) is noted, and the
            // sweep goes on: it must not end every pass of the project.
            let events = match self.ledger.read(&run) {
                Ok(events) => events,
                Err(StoreError::Json(_)) => {
                    self.note(&run, UNREADABLE_SWEPT);
                    continue;
                }
                // The store failed for a reason that is not the build's: the pass ends, and the
                // next one sweeps again.
                Err(error) => return Err(error.into()),
            };
            for workspace in resume::orphans(world.view, world.project.id, &run, &events) {
                if self.report.archived.contains(&workspace) {
                    continue;
                }
                if world.guard.check().is_err() {
                    return Err(Ended::Lost);
                }
                match world.worker.archive(workspace) {
                    Ok(()) => self.report.archived.push(workspace),
                    Err(error) => {
                        owed = true;
                        self.note(&run, format!("an orphan was not archived: {error}"));
                    }
                }
            }
        }
        // Only a sweep that went through every run is done: one that ended part way is due
        // again at the next pass, once.
        if sweep_due {
            self.memo.swept = Some(now);
            self.memo.sweep_unfinished = false;
            self.memo.sweep_after = None;
        }
        if heard_again {
            self.memo.orphans_owed = owed;
        }
        Ok(())
    }

    fn merge_note(&self, run: &RunId, events: &[RunEvent]) -> Option<String> {
        let reads = lock(&self.memo.reads);
        let merging = self.config.autonomy == Autonomy::Merge && !reads.merge_left(run);
        merging
            .then(|| super::runs::activity::merge_note(events))
            .flatten()
    }

    /// The live runs, the held-up runs and the finished runs, for the status.
    /// Answers the unfinished runs it read.
    fn results_of(&mut self) -> Result<Vec<Known>, Ended> {
        let world = self.world;
        let known = self.known()?;
        let now_ms = self.ledger.now_ms();
        let unfinished: BTreeSet<RunId> = known.iter().map(|k| k.info.id.clone()).collect();
        for k in &known {
            let run = k.info.id.clone();
            if let Some(detail) = self
                .results
                .gate_infra_detail
                .iter_mut()
                .find(|detail| detail.run == run)
                && let Some((reason, failures)) = gating::could_not_run(&k.events)
            {
                detail.reason = world.tracker.hide(&reason);
                detail.failures = failures;
            }
            match k.info.state {
                Some(State::Stuck | State::NeedsInfo) => {
                    let kind = if k.info.state == Some(State::Stuck) {
                        HeldUpKind::Stuck
                    } else {
                        HeldUpKind::NeedsInfo
                    };
                    let reason = k.seen.stuck.clone().unwrap_or_default();
                    self.results.held_up.push(HeldUp {
                        draft: directing::shown(
                            world.store,
                            &world.project.id,
                            &run,
                            k.seen.questions.clone(),
                            world.shared,
                        ),
                        kind,
                        reason,
                        code: held_code(kind, &k.seen),
                        workspaces: workspaces_of(&run, &k.seen),
                        pr_url: k.seen.last_pr.as_ref().map(|pr| pr.url.clone()),
                        session: session_of(&k.seen),
                        retryable: super::runs::retryable(&k.seen),
                        approved_at: k.seen.approved_at.clone(),
                        machine: stuck_machine(&k.seen),
                        held_since: held_since(kind, &k.seen),
                        title: Some(self.title(run.issue())).filter(|title| !title.is_empty()),
                        resume: None,
                        decision: super::runs::activity::decision_now(&k.events),
                        run,
                    });
                }
                _ if k.info.unreadable => self.results.unreadable.push(run),
                _ if !k.info.confirmed => {}
                state => {
                    if ruling::token_wait_listed(&k.events, now_ms) {
                        self.results.director_token_missing.push(run.clone());
                    }
                    let machine = live_machine_of(&k.seen).unwrap_or(world.me);
                    let place = k.place(world.worker);
                    let mut excused = place
                        .as_ref()
                        .map(|place| place.excused.clone())
                        .unwrap_or_default();
                    excused.extend(building::excused_waits(&k.events, now_ms));
                    let host = k.host().map(|kind| run_on_host(world, kind, &run));
                    let (activity, activity_since) =
                        super::runs::activity::live_activity(&k.events);
                    let ruling = super::runs::activity::ruling_now(&k.events);
                    let decision = super::runs::activity::decision_now(&k.events);
                    let used = gating::gate_retries_used(
                        &k.events,
                        super::runs::progress::next_gate_attempt(&k.seen),
                    );
                    let gate_work = gating::gate_work(&k.events);
                    let mut workspaces = workspaces_of(&run, &k.seen);
                    for id in gate_work.workspaces {
                        if !workspaces.contains(&id) {
                            workspaces.push(id);
                        }
                    }
                    let mut sessions: Vec<SessionId> = session_of(&k.seen).into_iter().collect();
                    for id in gate_work.sessions {
                        if !sessions.contains(&id) {
                            sessions.push(id);
                        }
                    }
                    let note = self
                        .notes
                        .get(&run)
                        .map(|text| capped(&world.tracker.hide(text)));
                    self.results.live(LiveRun {
                        title: self.title(run.issue()),
                        step: state.map_or("claimed", State::name).to_owned(),
                        machine,
                        gate_retries_used: used,
                        minutes_used: minutes_used(&k.seen, now_ms, &excused),
                        workspaces,
                        sessions,
                        // A run whose create the host refused holds no slot, as `holding` counts.
                        holds_slot: holds_run_slot(&k.info, &k.events, place.as_ref()),
                        holds_gate: gating::gate_holds_slot(&k.events)
                            || ruling::holds_slot(&k.events),
                        relaunching: relaunching(&k.seen, &k.events),
                        host,
                        gating: state == Some(State::Building) && k.seen.pr_reported,
                        pr_url: k.seen.last_pr.as_ref().map(|pr| pr.url.clone()),
                        claimed_at: k.seen.claimed_ms,
                        built_at: k.seen.pr_adopted_ms.or(k.seen.pr_opened_ms),
                        gate_at: k.seen.gate_checkout_ms,
                        activity,
                        activity_since,
                        ruling,
                        decision,
                        note,
                        limits_minutes: Some(self.config.limits.minutes).filter(|m| *m > 0),
                        stop_requested: k.seen.stop_requested,
                        gate_machine: gate_work.machine,
                        gate_attempt: gating::gate_attempt(&k.events, &k.seen),
                        conflict: state == Some(State::PrOpen)
                            && lock(&self.memo.reads).conflicting(&run),
                        merge_note: self.merge_note(&run, &k.events),
                        merge_blocked: (state == Some(State::PrOpen))
                            .then(|| lock(&self.memo.reads).merge_blocked(&run))
                            .flatten(),
                        queue: self.queue.runs.remove(&run),
                        run,
                    });
                }
            }
        }
        self.see_finished(&unfinished)?;
        // A run that finished stuck or needs-info waits for a person while its issue keeps that
        // label, when it is the issue's newest run, by the snapshot's listing of the label. A run
        // that went stuck in this very pass shows once a search has the label: its label write
        // moved the count, so the next pass searches, but GitHub's search index can lag a label
        // change, and an answer without it shows the run from the refresh after, at most
        // `SNAPSHOT_EVERY` later (P2d's "Risks").
        let mut newest: BTreeMap<IssueKey, &RunId> = BTreeMap::new();
        for run in self.memo.finished.keys().chain(&unfinished) {
            let slot = newest.entry(run.issue()).or_insert(run);
            if run.attempt() > slot.attempt() {
                *slot = run;
            }
        }
        let waiting: Vec<(&Done, HeldUpKind)> = newest
            .values()
            .filter_map(|run| {
                let done = self.memo.finished.get(*run)?.as_ref()?;
                match done.run.outcome {
                    RunOutcome::Stuck => Some((done, HeldUpKind::Stuck)),
                    RunOutcome::NeedsInfo => Some((done, HeldUpKind::NeedsInfo)),
                    RunOutcome::PrOpen => None,
                }
            })
            .collect();
        let responses = world.shared.director_of(world.project.id);
        let asking = responses.needs_info != NeedsInfoMode::Off;
        let retrying = responses.stuck_retry != StuckRetryMode::Off;
        let council = directing::Council {
            first: world.shared.council_first(world.project.id),
            cannot: crate::factory::council::ready::cannot_settle_drafts(world.shared, world.view),
        };
        let director = (asking || retrying).then(|| Director {
            project: world.project,
            guard: world.guard,
            ledger: self.ledger,
            tracker: world.tracker,
            settings: &responses,
            snapshot: self.memo.snapshot.as_deref(),
            endings: self
                .memo
                .finished
                .iter()
                .map(|(id, done)| {
                    let ending = done.as_ref().map(|done| stuck_rounds::Ending {
                        run: id.clone(),
                        outcome: done.run.outcome,
                        ms: done.ms,
                    });
                    (id.issue(), ending)
                })
                .collect(),
            rounds: Rounds {
                stuck_rounds: self.config.limits.stuck_rounds,
                window_hours: self.config.limits.stuck_window_hours,
                now_ms,
            },
            never: Default::default(),
            checks: Checks {
                required: &self.config.required_checks,
                in_ci: self.config.gate_in_ci,
            },
            council: &council,
        });
        let room = DraftRoom {
            book: world.book,
            ticket: self.ticket,
            pass: self.results.pass,
            max_gates: self.settings.fleet.max_gates,
        };
        let drafter = Drafter {
            project: world.project,
            guard: world.guard,
            me: world.me,
            tracker: world.tracker,
            worker: world.worker,
            view: world.view,
            shared: world.shared,
            effort: self.settings.fleet.effort.clone(),
            instructors: &self.config.instructors,
            room: &room,
            unseen: &self.memo.unseen,
            resent: &self.memo.resent,
            director: self.ledger.director_records(),
            drafts: &self.drafts,
            council: &council,
        };
        let sent = self.ledger.director_records();
        let desk = directing::Desk {
            project: world.project.id,
            repo: &world.project.repo,
            me: world.me,
            sending: world.sending,
            guard: world.guard,
            tracker: world.tracker,
            records: &sent,
            settings: &responses,
            instructors: &self.config.instructors,
            authors: directing::authors(world.project.identity(), world.director),
        };
        let mut visited: BTreeSet<RunId> = BTreeSet::new();
        for (kind, state) in [
            (HeldUpKind::Stuck, State::Stuck),
            (HeldUpKind::NeedsInfo, State::NeedsInfo),
        ] {
            let of_kind: Vec<&Done> = waiting
                .iter()
                .filter(|(_, k)| *k == kind)
                .map(|(done, _)| *done)
                .collect();
            let directing = director
                .as_ref()
                .filter(|_| asking && kind == HeldUpKind::NeedsInfo);
            let retrier = director
                .as_ref()
                .filter(|_| retrying && kind == HeldUpKind::Stuck);
            let mut left_waiting = directing
                .map(|director| director.waiting(&self.drafts.borrow()))
                .unwrap_or_default();
            if let Some(retrier) = retrier {
                left_waiting = retrier.retries(&self.drafts.borrow());
            }
            let mut drafting_now = Vec::new();
            if kind == HeldUpKind::NeedsInfo {
                drafting_now = drafter.drafting();
                left_waiting.extend(drafting_now.iter().cloned());
            }
            if of_kind.is_empty() && left_waiting.is_empty() {
                continue;
            }
            let repo = &world.project.repo;
            let listing = self.listing(state);
            let listed: BTreeSet<IssueKey> =
                listing.items.iter().map(|issue| issue.number).collect();
            let mut labelled: BTreeSet<IssueKey> = listing
                .items
                .iter()
                .filter(|issue| !postponed(&issue.labels))
                .map(|issue| issue.number)
                .collect();
            if listing.cut {
                // A cut listing leaves issues out. Those this kind's runs are on are read
                // together, 100 to a call, and judged as the listing judges them: open and
                // carrying the label, and not postponed.
                let missing: Vec<IssueKey> = of_kind
                    .iter()
                    .map(|done| done.run.run.issue())
                    .chain(left_waiting.iter().map(|record| record.run.issue()))
                    .filter(|issue| !listed.contains(issue))
                    .collect::<BTreeSet<IssueKey>>()
                    .into_iter()
                    .collect();
                let read = world.tracker.issue_labels(repo, &missing)?;
                labelled.extend(read.values().filter_map(|issue| {
                    let carries = issue.labels.iter().any(|label| label == state.label());
                    (!issue.closed && carries && !postponed(&issue.labels)).then_some(issue.number)
                }));
            }
            for done in of_kind {
                if labelled.contains(&done.run.run.issue()) {
                    // A finished run's events are read only while a person holds it up. One
                    // that cannot be read names no workspace or session; it is still held up,
                    // and the failed read is logged so a store that keeps failing shows.
                    let events = self
                        .ledger
                        .read(&done.run.run)
                        .inspect_err(|error| {
                            tracing::warn!(
                                project = %world.project.id,
                                run = %done.run.run,
                                "factory: a held-up run's events could not be read, so it names no workspace or session: {error}"
                            );
                        })
                        .ok();
                    if let Some(events) = &events {
                        desk.carry_on(&done.run.run, events)
                            .map_err(|_| Ended::Lost)?;
                    }
                    let progress = events.as_deref().map(read_progress);
                    if kind == HeldUpKind::NeedsInfo && progress.is_some() {
                        visited.insert(done.run.run.clone());
                    }
                    let resuming = self
                        .ledger
                        .resume_starting(&done.run.run)
                        .map_err(|_| Ended::Lost)?;
                    if let (false, Some(retrier), Some(seen)) = (resuming, retrier, &progress) {
                        retrier
                            .retry(&done.run.run, seen)
                            .map_err(|_| Ended::Lost)?;
                    }
                    if let (true, false, Some(events)) =
                        (kind == HeldUpKind::Stuck, resuming, &events)
                    {
                        desk.send_held(&done.run.run, events, self.config.gate_in_ci)
                            .map_err(|_| Ended::Lost)?;
                    }
                    if let (Some(director), Some(seen)) = (directing, &progress) {
                        let ready = director
                            .direct(&done.run.run, seen)
                            .map_err(|_| Ended::Lost)?;
                        drafter
                            .draft(&done.run.run, seen, ready)
                            .map_err(|_| Ended::Lost)?;
                    } else if let (true, Some(seen)) = (kind == HeldUpKind::NeedsInfo, &progress) {
                        drafter
                            .draft(&done.run.run, seen, false)
                            .map_err(|_| Ended::Lost)?;
                    }
                    let title = Some(done.run.title.clone())
                        .filter(|title| !title.is_empty())
                        .or_else(|| {
                            Some(self.title(done.run.run.issue())).filter(|title| !title.is_empty())
                        });
                    let ask = self
                        .ledger
                        .resume_asks()
                        .read(&done.run.run)
                        .map_err(|_| Ended::Lost)?;
                    let resume = ask.as_ref().and_then(|ask| {
                        let state = match ask.record.state {
                            ResumeState::Starting => HeldResumeState::Starting,
                            ResumeState::Failed { .. } => HeldResumeState::Failed,
                            _ => return None,
                        };
                        Some(HeldResume {
                            state,
                            version: ask.version,
                        })
                    });
                    let reason = match ask.map(|ask| ask.record.state) {
                        Some(ResumeState::Failed { cause, reason }) => {
                            messages::resume_failed(cause.word(), reason.as_deref().unwrap_or(""))
                        }
                        Some(ResumeState::Starting) => self
                            .notes
                            .get(&done.run.run)
                            .map(|why| world.tracker.hide(why))
                            .or_else(|| done.reason.clone())
                            .unwrap_or_default(),
                        _ => done.reason.clone().unwrap_or_default(),
                    };
                    self.results.held_up.push(HeldUp {
                        draft: directing::shown(
                            world.store,
                            &world.project.id,
                            &done.run.run,
                            progress.as_ref().and_then(|seen| seen.questions.clone()),
                            world.shared,
                        ),
                        run: done.run.run.clone(),
                        kind,
                        reason,
                        resume,
                        decision: events
                            .as_deref()
                            .and_then(super::runs::activity::decision_now),
                        code: progress.as_ref().and_then(|seen| held_code(kind, seen)),
                        workspaces: progress
                            .as_ref()
                            .map(|seen| workspaces_of(&done.run.run, seen))
                            .unwrap_or_default(),
                        pr_url: progress
                            .as_ref()
                            .and_then(|seen| seen.last_pr.as_ref())
                            .map(|pr| pr.url.clone())
                            .or_else(|| done.run.pr_url.clone()),
                        session: progress.as_ref().and_then(session_of),
                        retryable: progress.as_ref().is_some_and(super::runs::retryable),
                        approved_at: progress.as_ref().and_then(|seen| seen.approved_at.clone()),
                        machine: progress.as_ref().and_then(stuck_machine),
                        held_since: progress.as_ref().and_then(|seen| held_since(kind, seen)),
                        title,
                    });
                }
            }
            if let Some(director) = directing {
                director
                    .sweep(&left_waiting, &labelled, &newest)
                    .map_err(|_| Ended::Lost)?;
            }
            if let Some(retrier) = retrier {
                let mut idle = Vec::with_capacity(left_waiting.len());
                for record in &left_waiting {
                    let resuming = self
                        .ledger
                        .resume_starting(&record.run)
                        .map_err(|_| Ended::Lost)?;
                    if !resuming {
                        idle.push(record.clone());
                    }
                }
                retrier
                    .sweep_retries(&idle, &labelled, &newest)
                    .map_err(|_| Ended::Lost)?;
            }
            drafter
                .sweep(&drafting_now, &labelled, &newest)
                .map_err(|_| Ended::Lost)?;
        }
        drafter.unvisited(&visited).map_err(|_| Ended::Lost)?;
        drafter.cleanup().map_err(|_| Ended::Lost)?;
        with_release_manager(
            world,
            &self.memo.asked,
            self.settings,
            self.ticket,
            self.results.pass,
            |asker| asker.sweep(),
        )
        .map_err(|_| Ended::Lost)?;
        let mut done: Vec<&Done> = self.memo.finished.values().flatten().collect();
        // Newest first by where the `finished` event stands, then by run id for a tie.
        done.sort_by(|a, b| (&b.at, &b.run.run).cmp(&(&a.at, &a.run.run)));
        self.results.typical_minutes = typical_minutes(&done, |done| done.total_ms);
        self.results.typical_build_minutes = typical_minutes(&done, |done| done.build_ms);
        self.results.typical_ready_minutes = typical_minutes(&done, |done| done.ready_ms);
        self.results.finished = done.into_iter().map(|done| done.run.clone()).collect();
        Ok(known)
    }

    /// Reads into the memo each run that is not in `unfinished` and not seen finished yet. A
    /// finished run's summary never changes, so a pass over a history it has seen reads no
    /// finished run's events.
    fn see_finished(&mut self, unfinished: &BTreeSet<RunId>) -> Result<(), Ended> {
        let world = self.world;
        let repo = &world.project.repo;
        let unseen: BTreeSet<RunId> = lock(world.store)
            .runs_of(repo)?
            .into_iter()
            .filter(|id| !unfinished.contains(id) && !self.memo.finished.contains_key(id))
            .collect();
        if !unseen.is_empty() {
            self.read_finished(&unseen);
        }
        if self.config.limits.stuck_rounds > 0 {
            self.read_unread_times();
        }
        Ok(())
    }

    fn read_finished(&mut self, unseen: &BTreeSet<RunId>) {
        let world = self.world;
        for summary in self.ledger.run_summaries(unseen) {
            if summary.unreadable {
                // A finished run a newer build wrote: not shown, and not read again.
                self.memo.finished.insert(summary.id, None);
                continue;
            }
            if !summary.finished {
                continue;
            }
            // The host forgets what it kept of the run in memory.
            if let Some(host) = world.worker.host() {
                host.ended(&summary.id);
            }
            let found = self.finishing_of(&summary.id);
            let (at, ms) = found.map_or((None, None), |f| (Some(f.at), Some(f.ms)));
            let id = summary.id.clone();
            let reason = summary.reason.clone();
            let total_ms = summary.total_ms;
            let (build_ms, ready_ms) = (summary.build_ms, summary.ready_ms);
            let run = summary.state.map(|state| FinishedRun {
                title: summary.title.clone().unwrap_or_default(),
                outcome: match state {
                    State::Stuck => RunOutcome::Stuck,
                    State::NeedsInfo => RunOutcome::NeedsInfo,
                    _ => RunOutcome::PrOpen,
                },
                pr_end: summary.pr_end,
                pr_url: summary.pr_url.clone(),
                run: summary.id,
            });
            self.memo.finished.insert(
                id,
                run.map(|run| Done {
                    at,
                    ms,
                    run,
                    reason,
                    total_ms,
                    build_ms,
                    ready_ms,
                }),
            );
        }
    }

    fn read_unread_times(&mut self) {
        let unread: Vec<RunId> = self
            .memo
            .finished
            .iter()
            .filter_map(|(id, done)| {
                let done = done.as_ref()?;
                (done.run.outcome == RunOutcome::Stuck && done.ms.is_none()).then(|| id.clone())
            })
            .collect();
        for id in unread {
            if let Some(found) = self.finishing_of(&id)
                && let Some(Some(done)) = self.memo.finished.get_mut(&id)
            {
                done.ms = Some(found.ms);
            }
        }
    }

    fn finishing_of(&self, run: &RunId) -> Option<Finishing> {
        let world = self.world;
        let found = finishing(&lock(world.store), run);
        match found {
            Ok(found) => found,
            Err(error) => {
                tracing::warn!(
                    project = %world.project.id,
                    run = %run,
                    "factory: a finished run's `finished` event could not be read, so its time is unread: {error}"
                );
                None
            }
        }
    }

    fn stuck_hold(
        &mut self,
        issue: IssueKey,
        known: &[Known],
        refreshed: &mut bool,
    ) -> Result<Option<String>, Ended> {
        let rounds = self.config.limits.stuck_rounds;
        if rounds == 0 {
            return Ok(None);
        }
        if !*refreshed {
            let unfinished: BTreeSet<RunId> = known.iter().map(|k| k.info.id.clone()).collect();
            self.see_finished(&unfinished)?;
            *refreshed = true;
        }
        let endings: Vec<Option<stuck_rounds::Ending>> = self
            .memo
            .finished
            .iter()
            .filter(|(id, _)| id.issue() == issue)
            .map(|(id, done)| {
                done.as_ref().map(|done| stuck_rounds::Ending {
                    run: id.clone(),
                    outcome: done.run.outcome,
                    ms: done.ms,
                })
            })
            .collect();
        let hours = self.config.limits.stuck_window_hours;
        let Some(hold) = stuck_rounds::hold(&endings, rounds, hours, self.ledger.now_ms()) else {
            return Ok(None);
        };
        self.announce_hold(issue, &hold, rounds, hours)?;
        Ok(Some(stuck_rounds::reason(&hold, rounds, hours)))
    }

    fn announce_hold(
        &mut self,
        issue: IssueKey,
        hold: &stuck_rounds::Hold,
        rounds: u64,
        hours: u64,
    ) -> Result<(), Ended> {
        let Some(attempt) = hold.newest() else {
            return Ok(());
        };
        if self.memo.held_said.contains(&(issue, attempt)) {
            return Ok(());
        }
        let body = stuck_rounds::comment(hold, rounds, hours);
        let marked = |body: &str| stuck_rounds::marked(body, attempt);
        if self.say_once(issue, "hold comment", &body, marked)? {
            self.memo.held_said.insert((issue, attempt));
        }
        Ok(())
    }

    fn say_once(
        &self,
        issue: IssueKey,
        what: &str,
        body: &str,
        marked: impl Fn(&str) -> bool,
    ) -> Result<bool, Ended> {
        let world = self.world;
        let project = world.project;
        let comments = match world.tracker.issue_comments(&project.repo, issue) {
            Ok(comments) => comments,
            Err(error) => {
                tracing::warn!(
                    project = %project.id,
                    %issue,
                    "factory: an issue's comments could not be read, so its {what} waits for the next pass: {error}"
                );
                return Ok(false);
            }
        };
        let identity = project.identity();
        if comments.iter().any(|comment| {
            identity.is_own_comment(comment.author.as_deref()) && marked(&comment.body)
        }) {
            return Ok(true);
        }
        if world.guard.check().is_err() {
            return Err(Ended::Lost);
        }
        match post_comment_if(world.tracker, &project.repo, issue, body, marked) {
            Ok(true) => Ok(true),
            Ok(false) => {
                tracing::warn!(
                    project = %project.id,
                    %issue,
                    "factory: an issue's {what} would lose its marker once hidden (the secret store may be unreadable), so it is not posted and the next pass tries again"
                );
                Ok(false)
            }
            Err(error) => {
                tracing::warn!(
                    project = %project.id,
                    %issue,
                    "factory: an issue's {what} could not be posted, so the next pass reads its comments again: {error}"
                );
                Ok(false)
            }
        }
    }
}

struct Finishing {
    at: (u64, u64, MachineId),
    ms: u64,
}

fn finishing(store: &Store, run: &RunId) -> Result<Option<Finishing>, StoreError> {
    let mut newest: Option<Finishing> = None;
    for writer in store.run_writers(run)? {
        for (version, event) in store.run_events_by(run, writer, None)? {
            if event.event == names::FINISHED {
                let at = (event.generation, version, writer);
                if newest.as_ref().is_none_or(|old| at > old.at) {
                    newest = Some(Finishing { at, ms: event.ms });
                }
            }
        }
    }
    Ok(newest)
}

impl PassResults {
    fn live(&mut self, run: LiveRun) {
        self.runs.push(run);
    }
}

fn live_machine_of(seen: &Seen) -> Option<MachineId> {
    super::runs::progress::run_machine(seen)
        .as_deref()
        .and_then(parse_machine)
}

/// Whether a ready issue carries [`PRIORITY_HIGH`], in any case, as the whole name.
fn high_priority(issue: &IssueSummary) -> bool {
    issue
        .labels
        .iter()
        .any(|l| l.eq_ignore_ascii_case(PRIORITY_HIGH))
}

pub(crate) fn postponed(labels: &[String]) -> bool {
    labels.iter().any(|l| l.eq_ignore_ascii_case(POSTPONED))
}

/// What `repo`'s issue `issue`, whose body is `body`, waits for: its open linked blockers, else
/// the open issues its `## Depends on` text names; no blockers when nothing open blocks it.
pub(crate) fn read_blockers(
    tracker: &dyn super::github::IssueHost,
    repo: &str,
    issue: IssueKey,
    body: &str,
) -> Result<BlockerRead, TrackerError> {
    let linked = tracker.open_blockers(repo, issue)?;
    if !linked.is_empty() {
        return Ok(BlockerRead {
            blockers: linked,
            from_text: false,
        });
    }
    let text = tracker.text_blockers(repo, issue, body)?;
    Ok(BlockerRead {
        blockers: text,
        from_text: true,
    })
}

fn up_next_director(
    records: &[StoredDirector],
    repo: &str,
    issue: IssueKey,
    next: impl FnOnce() -> Option<u32>,
) -> Option<WaitingDirector> {
    let readied: Vec<_> = records
        .iter()
        .map(|held| &held.record)
        .filter(|record| {
            record.run.issue() == issue && record.run.repo().eq_ignore_ascii_case(repo)
        })
        .filter_map(|record| match record.state {
            DirectorState::Readied { attempt } => Some((attempt, &record.stop)),
            _ => None,
        })
        .collect();
    if readied.is_empty() {
        return None;
    }
    let next = next()?;
    readied
        .into_iter()
        .find(|(attempt, _)| *attempt == next)
        .map(|(_, stop)| match stop {
            DirectorStop::NeedsInfo { .. } => WaitingDirector::Answered,
            DirectorStop::StuckRetry { .. } => WaitingDirector::Retried,
        })
}

fn issue_refs(repo: &str, blockers: &[Blocker]) -> Vec<IssueRef> {
    blockers
        .iter()
        .map(|blocker| IssueRef {
            repo: (!blocker.repo.eq_ignore_ascii_case(repo)).then(|| blocker.repo.clone()),
            number: blocker.number,
        })
        .collect()
}

/// What a blocker the `## Depends on` text names carries after it.
pub(crate) const FROM_TEXT: &str = " (from Depends on, add the GitHub link)";

const UNREADABLE: &str = " (from Depends on, not readable by the factory's credential)";

/// "blocked by #2, other/repo#3", each blocker followed by `suffix`, as the runner says it.
pub(crate) fn blocked_by(repo: &str, blockers: &[super::github::Blocker], suffix: &str) -> String {
    let named: Vec<String> = blockers
        .iter()
        .map(|blocker| {
            let suffix = if blocker.readable { suffix } else { UNREADABLE };
            if blocker.repo.eq_ignore_ascii_case(repo) {
                format!("{:#}{suffix}", blocker.number)
            } else {
                format!("{}{suffix}", blocker.number.in_repo(&blocker.repo))
            }
        })
        .collect();
    format!("blocked by {}", named.join(", "))
}

/// GitHub in memory for the pass's tests and the service's: many issues of one repo.
#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) mod testing {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use serde_json::{Value, json};

    use crate::factory::github::gh::label_write_of;
    use crate::factory::github::{OtherKind, TrackerError};
    use crate::factory::runs::testing::approval_answer;
    use crate::lock::lock;

    pub(crate) const REPO: &str = "rawphp/softfac";
    pub(crate) const LOGIN: &str = "softfac-bot";
    pub(crate) const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
    pub(crate) const LABELED_AT: &str = "2026-10-04T10:00:00Z";
    pub(crate) const CONFIG: &str = "factory:\n  instructors: [tom]\n  base: main\n  provision: []\n  gate: [cargo test]\n  autonomy: pr\n  limits: { minutes: 90, gate_retries: 2, checks_minutes: 30, interruption_resumes: 2 }\n";

    // ----- GitHub in memory, many issues -----

    #[derive(Clone, Debug)]
    pub(crate) struct HubIssue {
        pub(crate) title: String,
        pub(crate) body: String,
        pub(crate) labels: Vec<String>,
        pub(crate) assignees: Vec<String>,
        pub(crate) closed: bool,
        /// Open issues a dependency link says block it.
        pub(crate) linked: Vec<u64>,
        /// Open issues of other repos a dependency link says block it.
        pub(crate) linked_in: Vec<(String, u64)>,
        /// When GitHub last changed the issue, as the search answers it.
        pub(crate) updated_at: String,
    }

    #[derive(Default)]
    pub(crate) struct HubState {
        pub(crate) issues: BTreeMap<u64, HubIssue>,
        /// `(id, issue, author, body)`.
        pub(crate) comments: Vec<(u64, u64, String, String)>,
        pub(crate) comment_times: BTreeMap<u64, String>,
        pub(crate) next_comment: u64,
        pub(crate) head: String,
        pub(crate) config: String,
        pub(crate) no_config: bool,
        /// A needle and how many calls holding it fail.
        pub(crate) failures: Vec<(String, usize)>,
        pub(crate) calls: Vec<Vec<String>>,
        /// Writes made after the guard first failed.
        pub(crate) late_writes: Vec<String>,
        /// Open draft pull requests by number, with their head branch.
        pub(crate) pulls: BTreeMap<u64, String>,
        /// The pull requests of `pulls` that are merged.
        pub(crate) merged: std::collections::BTreeSet<u64>,
        /// A needle, how many calls holding it were made before the issue closes, and the issue.
        pub(crate) close_after: Option<(String, usize, u64)>,
        /// The label writes that succeeded, by the repo they named.
        pub(crate) label_writes: BTreeMap<String, u64>,
        /// Whether the snapshot's search answers newest first, as GitHub's need not answer by
        /// number: a claim order the pass owes then cannot come from the fake's.
        pub(crate) search_newest_first: bool,
        pub(crate) hidden: Vec<String>,
        pub(crate) missing_labels: std::collections::BTreeSet<String>,
        pub(crate) other_spelling: Option<String>,
        pub(crate) tips: BTreeMap<String, String>,
        pub(crate) pull_files: BTreeMap<u64, Vec<(String, Option<String>)>>,
        pub(crate) mergeable: BTreeMap<u64, String>,
        pub(crate) merge_state: BTreeMap<u64, String>,
        pub(crate) undrafted: BTreeSet<u64>,
        pub(crate) rollup: BTreeMap<u64, serde_json::Value>,
        pub(crate) merged_at: BTreeMap<u64, String>,
        pub(crate) body_edits: BTreeMap<u64, Vec<(String, String)>>,
        pub(crate) edits_total: BTreeMap<u64, u64>,
    }

    pub(crate) const MERGED_AT: &str = "2031-05-06T07:20:00Z";

    /// GitHub as one login sees one repo, every issue kept, every call recorded.
    pub(crate) struct Hub {
        pub(crate) state: Mutex<HubState>,
        /// Set once the pass's guard has failed: a write after it is recorded as late.
        pub(crate) lost: Arc<AtomicBool>,
    }

    pub(crate) fn b64(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk.len();
            let word = (u32::from(chunk[0]) << 16)
                | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
                | u32::from(*chunk.get(2).unwrap_or(&0));
            for at in 0..4 {
                if at <= n {
                    out.push(TABLE[((word >> (18 - 6 * at)) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    impl Hub {
        pub(crate) fn new() -> Arc<Self> {
            Arc::new(Self {
                state: Mutex::new(HubState {
                    next_comment: 100,
                    head: SHA.into(),
                    config: CONFIG.into(),
                    ..HubState::default()
                }),
                lost: Arc::new(AtomicBool::new(false)),
            })
        }

        pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, HubState> {
            lock(&self.state)
        }

        /// An open issue with `labels`, nobody assigned.
        pub(crate) fn issue(&self, number: u64, labels: &[&str]) -> &Self {
            self.lock().issues.insert(
                number,
                HubIssue {
                    title: format!("Issue {number}"),
                    body: "Do the thing.".into(),
                    labels: labels.iter().map(|l| (*l).to_owned()).collect(),
                    assignees: vec![],
                    closed: false,
                    linked: vec![],
                    linked_in: vec![],
                    updated_at: LABELED_AT.into(),
                },
            );
            self
        }

        pub(crate) fn ready(&self, number: u64) -> &Self {
            self.issue(number, &["factory:ready"])
        }

        pub(crate) fn edit(&self, number: u64, change: impl FnOnce(&mut HubIssue)) {
            change(self.lock().issues.get_mut(&number).expect("an issue"));
        }

        pub(crate) fn comment_as(&self, issue: u64, author: &str, body: &str) {
            let mut state = self.lock();
            let id = state.next_comment;
            state.next_comment += 1;
            state.comments.push((id, issue, author.into(), body.into()));
        }

        pub(crate) fn comment_at(&self, issue: u64, author: &str, body: &str, at: &str) {
            let id = self.lock().next_comment;
            self.lock().comment_times.insert(id, at.into());
            self.comment_as(issue, author, body);
        }

        pub(crate) fn merge_at(&self, pr: u64, branch: &str, at: &str) {
            let mut state = self.lock();
            state.pulls.insert(pr, branch.into());
            state.merged.insert(pr);
            state.merged_at.insert(pr, at.into());
        }

        pub(crate) fn edit_body(&self, issue: u64, by: &str, at: &str) {
            self.lock()
                .body_edits
                .entry(issue)
                .or_default()
                .push((at.into(), by.into()));
        }

        fn merges_answer(state: &HubState, args: &[String]) -> String {
            let n = Self::number_arg(args).unwrap_or(0);
            let when = |pr: &u64| {
                state
                    .merged_at
                    .get(pr)
                    .cloned()
                    .unwrap_or_else(|| MERGED_AT.into())
            };
            let nodes: Vec<Value> = state
                .body_edits
                .get(&n)
                .into_iter()
                .flatten()
                .rev()
                .map(|(at, by)| {
                    json!({"editedAt": at, "editor": {"__typename": "User", "login": by}})
                })
                .collect();
            let newest = nodes.first().cloned().unwrap_or_else(|| json!({}));
            let mut repository = serde_json::Map::new();
            repository.insert(
                "issue".into(),
                json!({
                    "lastEditedAt": newest["editedAt"],
                    "editor": newest["editor"],
                    "userContentEdits": {
                        "totalCount": state.edits_total.get(&n).copied().unwrap_or(nodes.len() as u64),
                        "nodes": nodes,
                    },
                }),
            );
            let asked = args.join(" ");
            for pr in asked
                .split("pullRequest(number: ")
                .skip(1)
                .filter_map(|rest| rest.split_once(')')?.0.parse::<u64>().ok())
            {
                let merged = state.merged.contains(&pr);
                repository.insert(
                    format!("p{pr}"),
                    json!({
                        "number": pr,
                        "state": if merged { "MERGED" } else { "OPEN" },
                        "mergedAt": if merged { json!(when(&pr)) } else { Value::Null },
                    }),
                );
            }
            for (name, branch) in Self::flag_values(args, "-f")
                .iter()
                .filter_map(|flag| flag.split_once('='))
                .filter(|(name, _)| {
                    name.strip_prefix('b')
                        .is_some_and(|rest| rest.parse::<u64>().is_ok())
                })
            {
                let found: Vec<Value> = state
                    .pulls
                    .iter()
                    .filter(|(pr, head)| *head == branch && state.merged.contains(*pr))
                    .map(|(pr, _)| {
                        json!({"number": pr, "mergedAt": when(pr), "isCrossRepository": false})
                    })
                    .collect();
                repository.insert(
                    name.into(),
                    json!({"totalCount": found.len(), "nodes": found}),
                );
            }
            json!({"data": {"repository": repository}}).to_string()
        }

        pub(crate) fn fail(&self, needle: &str, times: usize) {
            self.lock().failures.push((needle.into(), times));
        }

        /// Closes `issue` once `times` calls holding `needle` were made, as a person closing it
        /// between two reads of one pass does.
        pub(crate) fn close_after(&self, needle: &str, times: usize, issue: u64) {
            self.lock().close_after = Some((needle.into(), times, issue));
        }

        pub(crate) fn calls(&self) -> Vec<Vec<String>> {
            self.lock().calls.clone()
        }

        /// The calls that change GitHub.
        pub(crate) fn writes(&self) -> Vec<String> {
            self.calls()
                .into_iter()
                .filter(|args| is_write(args))
                .map(|args| args.join(" "))
                .collect()
        }

        pub(crate) fn labels(&self, number: u64) -> Vec<String> {
            self.lock().issues[&number].labels.clone()
        }

        pub(crate) fn late_writes(&self) -> Vec<String> {
            self.lock().late_writes.clone()
        }

        pub(crate) fn other(args: &[String], message: &str) -> TrackerError {
            TrackerError::Other {
                kind: OtherKind::Failed,
                message: format!("`gh {}` failed: {message}", args.join(" ")),
            }
        }

        pub(crate) fn flag_values(args: &[String], flag: &str) -> Vec<String> {
            args.windows(2)
                .filter(|pair| pair[0] == flag)
                .map(|pair| pair[1].clone())
                .collect()
        }

        pub(crate) fn number_arg(args: &[String]) -> Option<u64> {
            Self::flag_values(args, "-F")
                .into_iter()
                .find_map(|f| f.strip_prefix("number=").and_then(|n| n.parse().ok()))
        }

        pub(crate) fn issue_json(number: u64, issue: &HubIssue) -> Value {
            json!({
                "number": number,
                "title": issue.title,
                "body": issue.body,
                "labels": issue.labels.iter().map(|n| json!({"name": n})).collect::<Vec<_>>(),
                "assignees": issue.assignees.iter().map(|n| json!({"login": n})).collect::<Vec<_>>(),
                "state": if issue.closed { "CLOSED" } else { "OPEN" },
                "author": {"login": "tom"},
            })
        }

        pub(crate) fn answer(&self, args: &[String]) -> Result<String, TrackerError> {
            let mut state = self.lock();
            if let Some((needle, times, issue)) = state.close_after.clone() {
                let made = state
                    .calls
                    .iter()
                    .filter(|call| call.join(" ").contains(&needle))
                    .count();
                if made >= times
                    && let Some(issue) = state.issues.get_mut(&issue)
                {
                    issue.closed = true;
                }
            }
            state.calls.push(args.to_vec());
            if is_write(args) && self.lost.load(Ordering::SeqCst) {
                state.late_writes.push(args.join(" "));
            }
            let joined = args.join(" ");
            if let Some(at) = state
                .failures
                .iter()
                .position(|(needle, times)| *times > 0 && joined.contains(needle.as_str()))
            {
                state.failures[at].1 -= 1;
                return Err(Self::other(args, "injected failure"));
            }
            let word = |at: usize| args.get(at).map(String::as_str);
            let number = |at: usize| word(at).and_then(|n| n.parse::<u64>().ok());
            match (word(0), word(1)) {
                (Some("issue"), Some("list")) => {
                    let label = Self::flag_values(args, "--label").pop().unwrap_or_default();
                    let rows: Vec<Value> = state
                        .issues
                        .iter()
                        .filter(|(_, issue)| !issue.closed && issue.labels.contains(&label))
                        .map(|(n, issue)| Self::issue_json(*n, issue))
                        .collect();
                    Ok(Value::Array(rows).to_string())
                }
                (Some("issue"), Some("view")) => {
                    let n = number(2).unwrap_or(0);
                    let issue = state
                        .issues
                        .get(&n)
                        .ok_or_else(|| Self::other(args, "no such issue"))?;
                    Ok(Self::issue_json(n, issue).to_string())
                }
                (Some("label"), Some("create")) => {
                    let label = word(2).unwrap_or_default();
                    if let Some(other) = &state.other_spelling
                        && other.eq_ignore_ascii_case(label)
                    {
                        return Err(Self::other(args, &format!("label with name \"{label}\" already exists")));
                    }
                    state.missing_labels.remove(label);
                    Ok(String::new())
                }
                (Some("issue"), Some("edit")) => {
                    let n = number(2).unwrap_or(0);
                    let unknown = Self::flag_values(args, "--add-label")
                        .into_iter()
                        .find(|label| state.missing_labels.contains(label));
                    let issue = state
                        .issues
                        .get_mut(&n)
                        .ok_or_else(|| Self::other(args, "no such issue"))?;
                    for label in Self::flag_values(args, "--add-label") {
                        if unknown.is_none() && !issue.labels.contains(&label) {
                            issue.labels.push(label);
                        }
                    }
                    for label in Self::flag_values(args, "--remove-label") {
                        issue.labels.retain(|l| *l != label);
                    }
                    if let Some(label) = unknown {
                        return Err(Self::other(args, &format!("'{label}' not found")));
                    }
                    for login in Self::flag_values(args, "--add-assignee") {
                        if !issue.assignees.contains(&login) {
                            issue.assignees.push(login);
                        }
                    }
                    for login in Self::flag_values(args, "--remove-assignee") {
                        issue.assignees.retain(|l| *l != login);
                    }
                    Ok(String::new())
                }
                (Some("issue"), Some("comment")) => {
                    let n = number(2).unwrap_or(0);
                    let body = Self::flag_values(args, "--body").pop().unwrap_or_default();
                    let id = state.next_comment;
                    state.next_comment += 1;
                    state.comments.push((id, n, LOGIN.into(), body));
                    Ok(String::new())
                }
                (Some("api"), Some("graphql")) if is_search(args) => {
                    // The snapshot's search: the open issues with any label the query names, a
                    // page of `SEARCH_PAGE` at a time, the cursor the index of the next.
                    let flag = |name: &str| {
                        Self::flag_values(args, "-f")
                            .into_iter()
                            .find_map(|f| f.strip_prefix(name).map(str::to_owned))
                    };
                    let q = flag("q=").unwrap_or_default();
                    let labels: Vec<&str> = q
                        .split_whitespace()
                        .filter_map(|part| part.strip_prefix("label:"))
                        .flat_map(|list| list.split(','))
                        .collect();
                    let from: usize = flag("after=").and_then(|n| n.parse().ok()).unwrap_or(0);
                    let mut found: Vec<(&u64, &HubIssue)> = state
                        .issues
                        .iter()
                        .filter(|(_, issue)| {
                            !issue.closed && issue.labels.iter().any(|l| labels.contains(&l.as_str()))
                        })
                        .collect();
                    if state.search_newest_first {
                        found.reverse();
                    }
                    let matching: Vec<Value> = found
                        .into_iter()
                        .map(|(n, issue)| {
                            json!({
                                "number": n,
                                "title": issue.title,
                                "body": issue.body,
                                "updatedAt": issue.updated_at,
                                "author": {"login": "tom"},
                                "assignees": {"nodes": issue.assignees.iter().map(|l| json!({"login": l})).collect::<Vec<_>>()},
                                "labels": {"nodes": issue.labels.iter().map(|l| json!({"name": l})).collect::<Vec<_>>()},
                            })
                        })
                        .collect();
                    let to = (from + SEARCH_PAGE).min(matching.len());
                    let more = to < matching.len();
                    Ok(json!({"data": {
                        "search": {
                            "pageInfo": {"hasNextPage": more, "endCursor": more.then(|| to.to_string())},
                            "nodes": matching.get(from..to).unwrap_or_default(),
                        },
                        "rateLimit": {"cost": 1, "remaining": 4999, "limit": 5000, "resetAt": "2026-10-04T11:00:00Z"},
                    }})
                    .to_string())
                }
                (Some("api"), Some("graphql")) if joined.contains("closedByPullRequestsReferences") => {
                    Ok(json!({"data": {"repository": {"issue": {"closedByPullRequestsReferences": {"nodes": []}}}}}).to_string())
                }
                (Some("api"), Some("graphql")) if joined.contains("nameWithOwner") => {
                    Ok(json!({"data": {"repository": {"nameWithOwner": REPO}}}).to_string())
                }
                (Some("api"), Some("graphql")) if joined.contains("resource(url:") => {
                    // The batched read of issues' labels: each issue the hub has, or null. Each
                    // URL comes as a `uN=<url>` variable.
                    let mut data = serde_json::Map::new();
                    for url in Self::flag_values(args, "-f").iter().filter_map(|v| v.strip_prefix('u')?.split_once('=').map(|(_, url)| url)) {
                        let n: u64 = url.rsplit('/').next().and_then(|n| n.parse().ok()).unwrap_or(0);
                        let found = state.issues.get(&n).map_or(Value::Null, |issue| {
                            json!({
                                "number": n,
                                "state": if issue.closed { "CLOSED" } else { "OPEN" },
                                "labels": {"nodes": issue.labels.iter().map(|l| json!({"name": l})).collect::<Vec<_>>()},
                            })
                        });
                        data.insert(format!("i{n}"), found);
                    }
                    Ok(json!({"data": data}).to_string())
                }
                (Some("api"), Some("graphql")) if joined.contains("mergedAt") => {
                    Ok(Self::merges_answer(&state, args))
                }
                (Some("api"), Some("graphql")) => {
                    let _ = Self::number_arg(args);
                    Ok(approval_answer(LABELED_AT, "tom", &[]))
                }
                (Some("api"), Some("-X")) => {
                    let path = word(3).unwrap_or_default();
                    let id: u64 = path.rsplit('/').next().and_then(|id| id.parse().ok()).unwrap_or(0);
                    let body = Self::flag_values(args, "-f")
                        .pop()
                        .and_then(|f| f.strip_prefix("body=").map(str::to_owned))
                        .unwrap_or_default();
                    if let Some(row) = state.comments.iter_mut().find(|row| row.0 == id) {
                        row.3 = body;
                    }
                    Ok(String::new())
                }
                (Some("api"), Some(path))
                    if state.hidden.iter().any(|repo| path.starts_with(&format!("repos/{repo}/"))) =>
                {
                    Err(TrackerError::NotFound {
                        command: format!("gh {}", args.join(" ")),
                        status: 1,
                        stderr: "gh: Not Found (HTTP 404)".into(),
                    })
                }
                (Some("api"), Some(path)) if path.starts_with("repos/") && !path.starts_with(&format!("repos/{REPO}")) => {
                    // An issue of another repo, named by a Depends on: open.
                    Ok(json!({"state": "open"}).to_string())
                }
                (Some("api"), Some(path)) => {
                    let rest = path.strip_prefix(&format!("repos/{REPO}")).unwrap_or(path);
                    if rest.is_empty() {
                        return Ok(json!({"default_branch": "main"}).to_string());
                    }
                    if rest == "/labels?per_page=100" {
                        let names = crate::factory::lifecycle::State::ALL
                            .iter()
                            .map(|state| state.label())
                            .filter(|name| !state.missing_labels.contains(*name))
                            .chain(state.other_spelling.as_deref());
                        return Ok(Value::Array(names.map(|name| json!({"name": name})).collect()).to_string());
                    }
                    if rest == "/git/ref/heads/main" {
                        return Ok(json!({"object": {"sha": state.head, "type": "commit"}}).to_string());
                    }
                    if let Some(tip) = rest
                        .strip_prefix("/git/ref/heads/")
                        .and_then(|branch| state.tips.get(branch))
                    {
                        return Ok(json!({"object": {"sha": tip, "type": "commit"}}).to_string());
                    }
                    if rest.starts_with("/git/ref/heads/") {
                        return Err(TrackerError::NotFound {
                            command: format!("gh {}", args.join(" ")),
                            status: 1,
                            stderr: "HTTP 404: Not Found".into(),
                        });
                    }
                    if let Some(query) = rest.strip_prefix("/contents/.dw/config.yml?ref=") {
                        if query != state.head {
                            return Err(Self::other(args, "no such commit"));
                        }
                        if state.no_config {
                            return Err(TrackerError::NotFound {
                                command: format!("gh {}", args.join(" ")),
                                status: 1,
                                stderr: "HTTP 404: Not Found".into(),
                            });
                        }
                        let bytes = state.config.as_bytes();
                        return Ok(json!({"type": "file", "size": bytes.len(), "encoding": "base64", "content": b64(bytes)}).to_string());
                    }
                    let parts: Vec<&str> = rest.trim_start_matches('/').split('/').collect();
                    match parts.as_slice() {
                        ["issues", n, comments] if comments.starts_with("comments") => {
                            let n: u64 = n.parse().unwrap_or(0);
                            let rows: Vec<Value> = state
                                .comments
                                .iter()
                                .filter(|row| row.1 == n)
                                .map(|(id, _, author, body)| {
                                    let at = state.comment_times.get(id).map_or("2026-01-01T00:00:00Z", String::as_str);
                                    json!({"id": id, "user": {"login": author, "type": "User"}, "body": body, "created_at": at, "updated_at": at})
                                })
                                .collect();
                            Ok(Value::Array(rows).to_string())
                        }
                        ["issues", n, "dependencies", "blocked_by"] => {
                            let n: u64 = n.parse().unwrap_or(0);
                            let issue = &state.issues[&n];
                            let rows: Vec<Value> = issue
                                .linked
                                .iter()
                                .map(|b| (REPO.to_owned(), *b))
                                .chain(issue.linked_in.iter().cloned())
                                .map(|(repo, b)| json!({"number": b, "state": "open", "repository_url": format!("https://api.github.com/repos/{repo}")}))
                                .collect();
                            Ok(Value::Array(rows).to_string())
                        }
                        ["pulls", n, files] if files.starts_with("files") => {
                            let n: u64 = n.parse().unwrap_or(0);
                            let rows: Vec<Value> = state
                                .pull_files
                                .get(&n)
                                .into_iter()
                                .flatten()
                                .map(|(filename, previous)| json!({"filename": filename, "previous_filename": previous}))
                                .collect();
                            Ok(Value::Array(rows).to_string())
                        }
                        ["issues", n] => {
                            let n: u64 = n.parse().unwrap_or(0);
                            let open = state.issues.get(&n).is_some_and(|issue| !issue.closed);
                            Ok(json!({"state": if open { "open" } else { "closed" }}).to_string())
                        }
                        _ => Err(Self::other(args, "the hub does not know this path")),
                    }
                }
                (Some("pr"), Some("list")) => Ok("[]".into()),
                (Some("pr"), Some("ready")) => {
                    state.undrafted.insert(number(2).unwrap_or(0));
                    Ok(String::new())
                }
                (Some("pr"), Some("view")) => {
                    let n = number(2).unwrap_or(0);
                    let head = state
                        .pulls
                        .get(&n)
                        .ok_or_else(|| Self::other(args, "Could not resolve to a PullRequest"))?;
                    let merged = state.merged.contains(&n);
                    Ok(json!({
                        "number": n,
                        "title": format!("Issue {n}"),
                        "body": "",
                        "url": crate::factory::pull_url(REPO, n),
                        "isDraft": !merged && !state.undrafted.contains(&n),
                        "state": if merged { "MERGED" } else { "OPEN" },
                        "headRefName": head,
                        "isCrossRepository": false,
                        "baseRefName": "main",
                        "headRefOid": SHA,
                        "mergeable": state.mergeable.get(&n).map_or("MERGEABLE", String::as_str),
                        "mergeStateStatus": state.merge_state.get(&n).map_or("CLEAN", String::as_str),
                        "statusCheckRollup": state.rollup.get(&n).cloned().unwrap_or_else(|| json!([])),
                        "reviewDecision": "",
                        "additions": 0,
                        "deletions": 0,
                        "changedFiles": 0,
                        "files": [],
                        "createdAt": LABELED_AT,
                    })
                    .to_string())
                }
                _ => Err(Self::other(args, "the hub does not know this call")),
            }
        }
    }

    /// Whether `args` change GitHub.
    pub(crate) fn is_write(args: &[String]) -> bool {
        let word = |at: usize| args.get(at).map(String::as_str);
        matches!(
            (word(0), word(1)),
            (Some("issue"), Some("edit" | "comment" | "close"))
                | (Some("pr"), Some("ready" | "comment" | "edit"))
                | (Some("api"), Some("-X"))
                | (Some("label"), Some("create"))
        )
    }

    /// How many issues a page of the hub's search holds, as GitHub's does.
    pub(crate) const SEARCH_PAGE: usize = 100;

    /// Whether `args` are the snapshot's search.
    pub(crate) fn is_search(args: &[String]) -> bool {
        args.iter().any(|arg| arg.contains("search(type: ISSUE"))
    }

    impl crate::factory::github::Gh for Hub {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            let answer = self.answer(args);
            // Counted as the `gh` seam counts them: a label write that succeeded.
            if answer.is_ok()
                && let Some(repo) = label_write_of(args)
            {
                *self.lock().label_writes.entry(repo.to_owned()).or_insert(0) += 1;
            }
            answer
        }

        fn label_writes(&self, repo: &str) -> u64 {
            self.lock().label_writes.get(repo).copied().unwrap_or(0)
        }
    }
}

/// Whether a newer session is owed or on its way, so that the run's listed session is the old
/// one: a resume owed, a relaunch decided and not yet named by a launch, or a feedback round with
/// no session launched. A run whose session was lost with nothing decided (a launch, then the
/// move to building, then nothing) is not.
///
/// The interruption arm is `progress::resume_owed`, the rule the resume step sends a resume by:
/// an interruption not yet `sent`. `stop.rs`'s `building` uses a wider rule (`relaunch || !sent`)
/// on purpose, for its own skip; it must not be copied here, because `relaunch` stays true after
/// the relaunched session has launched.
fn relaunching(seen: &Seen, events: &[foundry_proto::factory::RunEvent]) -> bool {
    super::runs::progress::resume_owed(seen)
        || super::runs::progress::pending_relaunch(seen).is_some()
        || feedback::round_pending(events)
}

/// The minutes a run has worked: its finished stretches and the one under way at `now_ms`, less
/// the part of them in the `excused` spans a host left out (P2c, "Claiming"), by
/// `progress::worked_ms_at`, the measure `building::time_limit_at` holds a run to.
fn minutes_used(seen: &Seen, now_ms: u64, excused: &[(u64, u64)]) -> u64 {
    super::runs::progress::worked_ms_at(seen, now_ms, excused) / 60_000
}

fn held_since(kind: HeldUpKind, seen: &Seen) -> Option<u64> {
    match kind {
        HeldUpKind::Stuck => seen.stuck_ms,
        HeldUpKind::NeedsInfo => seen.questions_ms,
    }
}

fn held_code(kind: HeldUpKind, seen: &Seen) -> Option<StuckCode> {
    match kind {
        HeldUpKind::Stuck => super::runs::recorded_code(seen),
        HeldUpKind::NeedsInfo => None,
    }
}

const TYPICAL_OF: usize = 20;
const TYPICAL_FROM: usize = 3;

fn typical_minutes(newest_first: &[&Done], took: impl Fn(&Done) -> Option<u64>) -> Option<u32> {
    let mut minutes: Vec<u64> = newest_first
        .iter()
        .filter(|done| done.run.outcome == RunOutcome::PrOpen)
        .filter_map(|done| took(done))
        .take(TYPICAL_OF)
        .map(|ms| ms.saturating_add(30_000) / 60_000)
        .collect();
    if minutes.len() < TYPICAL_FROM {
        return None;
    }
    minutes.sort_unstable();
    let middle = minutes.len() / 2;
    let median = if minutes.len() % 2 == 1 {
        minutes[middle]
    } else {
        (minutes[middle - 1] + minutes[middle]).div_ceil(2)
    };
    u32::try_from(median).ok()
}

pub(crate) fn claim_mode(shared: &SharedSettings, host: Option<HostKind>) -> TurnMode {
    if host == Some(HostKind::Vims) && super::vims::rules::relay(shared) {
        TurnMode::Relay
    } else {
        TurnMode::Headless
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
