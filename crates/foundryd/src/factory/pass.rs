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
//! 4. An issue in `triage` or `building` whose newest claim comment by the factory (the
//!    project's login or its App bot, `newest_claim`) is not Foundry's (the runner's marker, or a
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
//!    are not paused and `placing::place_run` has a machine. The label orders the project's own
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
//!    project: finishing work already started comes first.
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
//! did not spend it, so two passes never both take the last slot. Every pick of a machine, a
//! claim's, a resume's or a feedback round's, is made under the same lock, counting every run
//! the book holds on each machine, and the book holds the run there from that moment
//! ([`Booking`]), so two passes never both take a machine's last session either. The run is
//! held until its claim makes no run, or, before the session it was placed for is launched, its
//! ledger records no placement since the pick (the step ended before it wrote the machine), the
//! round's machine is given up, or the run finishes or stops stuck or for questions; or until
//! the pick's own view of the fleet holds a sample of the machine newer than the record of that
//! session: the machine writes its records in order and each sample counts its live sessions,
//! so that sample counts the session. The ledger names the machine of every placement whose
//! session has not launched, a claim's or a round's, so a book seeded after a restart holds
//! those again.
//!
//! The book also decides who has the stronger claim to the next run. A project's score is
//! `(runs + 1) / weight`, where `runs` is what it holds across the fleet and the weight comes
//! from its priority (High 4, Normal 2, Low 1): the lower score is the stronger ([`stronger`],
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

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use foundry_proto::factory::{
    ActingAs, FactoryBody, FactoryRecord, FactoryStatus, FinishedRun, ForeignClaim, HeldUp,
    HeldUpKind, LiveRun, NotHolding, Priority, RunId, RunOnHost, RunOutcome, Waiting,
};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
use foundry_proto::settings::SharedSettings;

use super::config::{self, ProjectConfig};
use super::github::{
    Claim, Commenting, IssueSnapshot, IssueSummary, Listing, TrackerError, newest_claim,
};
use super::lease::LeaseState;
use super::ledger::Ledger;
use super::ledger::events::names;
use super::ledger::list::{RunInfo, holds_slot};
use super::lifecycle::State;
use super::placing::{self, Reserved, Slots};
use super::runs::building::{self, BuildStep, LimitStep};
use super::runs::feedback::{self, FeedbackStep};
use super::runs::gating::{self, GateStep};
use super::runs::progress::{
    Seen, newest_round_machine, read_placement, read_progress, sessions_of, stuck_machine,
    workspaces_of,
};
use super::runs::resume::{self, ResumeStep};
use super::runs::start::{self, ClaimOutcome, StartStep};
use super::runs::stop::{self, ReconcileStep, StopStep};
use super::runs::{
    KeptRead, RUN_READS_BACKSTOP, RunContext, RunError, RunProject, RunReads, RunSettings,
    run_config,
};
use super::status::{self, PassResults};
use super::worker::{FleetView, Guard, HostPlace, Target, Turn, Worker};
use crate::clock::Clock;
use crate::store::{Applied, Store, StoreError};

/// Passes that fail in a row before the status says the factory is idle.
pub const IDLE_AFTER_FAILURES: u32 = 3;

/// How often the finished runs are swept by the reconcile, which reads the issue of a stuck run
/// that keeps a workspace: the runner's `STUCK_READ_EVERY_MS`.
pub const STUCK_READ_EVERY: Duration = Duration::from_secs(10 * 60);

/// The label that parks a ready issue: matched in any case, as the whole name.
pub const POSTPONED: &str = "postponed";

/// The label that has a ready issue claimed before its project's other ready issues: matched in
/// any case, as the whole name.
pub const PRIORITY_HIGH: &str = "priority:high";

/// What a ready issue whose older run is gating waits for.
pub const GATE_RUNNING: &str = "the gate of an earlier run of the issue is running";

/// What a ready issue waits for while an earlier run of it has events this build cannot read.
pub const UNREADABLE_RUN: &str = "an earlier run's events cannot be read by this build";

/// What the sweep says of a run whose events this build cannot read.
const UNREADABLE_SWEPT: &str = "its events cannot be read by this build: the sweep left it";

/// What a ready issue waits for when no run slot is free.
pub const NO_SLOT: &str = "no run slot is free";

/// How old the project's issue snapshot may be, on the pass clock, before a pass reads it again.
pub const SNAPSHOT_EVERY: Duration = Duration::from_secs(60);

/// The oldest snapshot the claims start a claim from.
pub const SNAPSHOT_CLAIM_AGE: Duration = Duration::from_secs(120);

/// How long a ready issue's blockers, as last read, are kept while its `updatedAt` stays put: a
/// linked blocker or a named issue can close without moving it.
pub const BLOCKERS_EVERY: Duration = Duration::from_secs(300);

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
    pub worker: &'a dyn Worker,
    /// What the fleet shows this pass.
    pub view: &'a dyn FleetView,
    /// The ledger; the pass writes under the generation the guard answers.
    pub ledger: &'a Ledger,
    /// Where the status is written.
    pub store: &'a Mutex<Store>,
    /// This machine.
    pub me: MachineId,
    /// The shared settings: the fleet's and the project's factory settings, the limits.
    pub shared: &'a SharedSettings,
    /// What every project's pass shares: the fleet's slots and reservations.
    pub book: &'a Book,
    /// The clock that counts through sleep.
    pub clock: &'a dyn Clock,
}

/// Whether the host refused the run's create, so it holds no run slot while it waits to send it
/// again (P2c, "Claiming"). `place` is where the run stands on its host: `None` for the fleet.
fn refused_on_host(place: Option<&HostPlace>) -> bool {
    place.is_some_and(|place| place.slotless)
}

/// Whether a run holds a run slot: its events say so, and its host has not refused its create.
/// The book, the retry of a refused create and the Factory view all count by this.
fn holds_run_slot(info: &RunInfo, place: Option<&HostPlace>) -> bool {
    holds_slot(info) && !refused_on_host(place)
}

/// What one project's passes keep from one to the next.
#[derive(Debug, Default)]
pub struct Memo {
    /// The config read, and the commit of the default branch it was read at.
    config: Option<(String, Result<ProjectConfig, String>)>,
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
    /// The runs seen finished, by run id: a finished run's summary never changes, so its
    /// events are read once. `None` for one this build cannot show.
    finished: BTreeMap<RunId, Option<Done>>,
    /// The project's open `factory:*` issues as the last search that went well read them. Read
    /// again by the first pass with none, with one [`SNAPSHOT_EVERY`] old, or with one the
    /// tracker has made a label write of the repo since. Dropped with the memo when this
    /// machine stops acting. Shared with each run step's context for the pass.
    snapshot: Option<Arc<IssueSnapshot>>,
    /// The ready issues last read as blocked, by issue number. A verdict is reused while the
    /// issue's `updatedAt` in the snapshot is the one it was read at, for [`BLOCKERS_EVERY`].
    /// An issue read clear has no entry: it goes on to its claim, which reads it live whatever
    /// a kept verdict says, so a clear one would never be used. An issue that leaves the ready
    /// list loses its entry.
    blockers: BTreeMap<u64, KeptRead<String>>,
    /// What the run steps keep from one pass to the next, by run: each run's context shares
    /// it. A run that is no longer unfinished loses its entry.
    reads: Arc<Mutex<RunReads>>,
    /// The newest claim comment of the factory (the login or its App bot) the comments of an
    /// issue in `triage` or `building` that no run holds last showed, by issue number: reused while the issue's
    /// `updatedAt` in the snapshot is the one they were read at, for [`RUN_READS_BACKSTOP`]. An
    /// issue that leaves both listings loses its entry.
    claims: BTreeMap<u64, KeptRead<Option<Claim>>>,
    /// Passes in a row on which a step of a project on a host waited on a refusal for quota,
    /// credit or a member's limit.
    waiting_passes: u32,
    /// Passes in a row on which the project's host did not answer.
    silent_passes: u32,
}

impl Memo {
    /// The claim kept for `issue`, when the snapshot holds the issue at the `updatedAt` its
    /// comments were read at, less than [`RUN_READS_BACKSTOP`] before `now`: `None` reads them.
    fn kept_claim(&self, issue: u64, now: Duration) -> Option<Option<Claim>> {
        let snapped = self.snapshot.as_ref()?.issue(issue)?;
        let kept = self.claims.get(&issue)?;
        kept.holds(&snapped.updated_at, now, RUN_READS_BACKSTOP)
            .then(|| kept.found.clone())
    }

    /// Keeps the claim a read of `issue`'s comments found, beside the issue's `updatedAt` in
    /// the snapshot. An issue the snapshot does not hold keeps nothing, and loses what it had.
    fn keep_claim(&mut self, issue: u64, claim: &Option<Claim>, now: Duration) {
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
    run: FinishedRun,
    /// Why a run that finished `stuck` or `needs-info` waits for a person.
    reason: Option<String>,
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
    /// The status written.
    pub status: Option<FactoryStatus>,
}

/// The fleet's slots and reservations, shared by every project's pass.
///
/// Each project's entry is what its runs hold: set from its ledger at the start and the end of
/// each pass ([`Book::begin`], [`Book::finish`]), and raised in between, under the book's lock,
/// by each slot a claim, a gate or a feedback round takes ([`Book::take_run`],
/// [`Book::take_gate`]): a slot is taken only while the whole fleet's count is under its
/// limit, so two projects' passes never both take the last one. The book also holds each run a
/// pass placed on a machine whose samples may not count its session yet, which every project's
/// placement counts. A project's entry is seeded from its ledger when the service starts it
/// ([`seed`]), so its runs count before its first pass has begun. A pass holds a [`Ticket`];
/// once its project is forgotten (turned off, or this machine stops acting) or seeded again
/// (started again) the ticket is stale and nothing it does changes the book.
#[derive(Debug, Default)]
pub struct Book {
    state: Mutex<BookState>,
}

#[derive(Debug, Default)]
struct BookState {
    held: BTreeMap<ProjectId, Held>,
    /// The runs each project's passes placed whose sessions the machines' samples may not count.
    holds: BTreeMap<ProjectId, Vec<Hold>>,
    /// Raised by every [`Book::forget`], so a pass begun before it changes nothing after it.
    epochs: BTreeMap<ProjectId, u64>,
    /// How many claims [`Book::grant`] has counted, ever. Each grant stamps its project with
    /// this count, so the project granted a run least recently has the smallest stamp.
    grants: u64,
    /// The grant count at each project's latest grant.
    granted: BTreeMap<ProjectId, u64>,
    /// The projects whose claim step ended with an unblocked ready issue unclaimed.
    waiting: BTreeMap<ProjectId, Mark>,
    /// What each project saw of the others' marks at the end of its own passes: for a rival, each
    /// waiting project's mark pass and how many of the rival's passes have seen that same pass.
    seen: BTreeMap<ProjectId, BTreeMap<ProjectId, (u64, u32)>>,
}

/// A project's claim that it is waiting: the pass that set it, the login its runs act as, and
/// its name, which a rival's `kept for` reason gives.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Mark {
    pass: u64,
    login: String,
    name: String,
}

/// A project's claim to the next run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Claimant {
    pub project: ProjectId,
    pub priority: Priority,
    /// What the project holds in the [`Book`], across the whole fleet.
    pub runs: u32,
    /// The grant count at its latest grant, or `None` when it was never granted a run.
    pub granted: Option<u64>,
}

/// How `a`'s claim to the next run ranks against `b`'s: `Less` when `a` is the stronger.
///
/// The score is `(runs + 1) / weight`, the lower the stronger, compared as products in integers.
/// A tie goes to the project with fewer runs, then to the one granted a run least recently (one
/// never granted is the oldest), then to the lower id. So no two projects are level, and the
/// strongest of any set is well defined.
fn claim_order(a: &Claimant, b: &Claimant) -> Ordering {
    let left = (u64::from(a.runs) + 1) * u64::from(b.priority.weight());
    let right = (u64::from(b.runs) + 1) * u64::from(a.priority.weight());
    left.cmp(&right)
        .then(a.runs.cmp(&b.runs))
        .then(a.granted.cmp(&b.granted))
        .then(a.project.cmp(&b.project))
}

/// Whether `a` has the stronger claim to the next run than `b`.
pub(super) fn stronger(a: &Claimant, b: &Claimant) -> bool {
    claim_order(a, b).is_lt()
}

/// What one project holds of the fleet, as its ledger shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Held {
    runs: u32,
    gates: u32,
    /// What the ledger says of each unfinished run, for the holds of its runs on machines.
    placing: Vec<Placing>,
}

impl Held {
    /// What the book keeps of it: the slots.
    fn slots(&self) -> Held {
        Held {
            runs: self.runs,
            gates: self.gates,
            ..Held::default()
        }
    }
}

/// What a project's ledger says of one unfinished run, for its holds on machines.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Placing {
    run: RunId,
    /// How many sessions its events record launched.
    launches: usize,
    /// The workspace and the session of the newest of them.
    session: Option<(WorkspaceId, SessionId)>,
    /// The owner and the version of that session's record, as the pass's view shows it.
    record: Option<(MachineId, u64)>,
    state: Option<State>,
    /// How many placements its events record: its claim, each machine the claim moved to, and
    /// each machine a resume or a feedback round picked for it.
    placements: usize,
    /// The newest of them was a machine given up before its session started.
    given_up: bool,
    /// The machine of its newest placement while that placement's session has not started and
    /// it was not given up ([`Pass::placed`]).
    placed: Option<MachineId>,
}

/// A run placed on a machine, which every pick counts one session fuller there until the
/// machine's samples count the run's session.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Hold {
    machine: MachineId,
    /// The run it was picked for; `None` for a claim's pick until the claim has made its run.
    run: Option<RunId>,
    /// The sessions the run had launched when it was placed: the next is the one placed here.
    launches: usize,
    /// The run's state when it was placed.
    state: Option<State>,
    /// The placements the run's events recorded when it was picked: the pick is recorded once
    /// they record more.
    placements: usize,
    /// Once the ledger shows that session launched: its workspace and its id.
    session: Option<(WorkspaceId, SessionId)>,
    /// Once a view shows that session's record: its version, or 0 when another machine owns
    /// it. A sample of the machine newer than it counts the session.
    session_at: Option<u64>,
}

impl Hold {
    /// A hold on `machine` that no run is named for yet.
    fn picked(machine: MachineId) -> Self {
        Hold {
            machine,
            run: None,
            launches: 0,
            state: None,
            placements: 0,
            session: None,
            session_at: None,
        }
    }

    /// Notes its session's record, by its owner and version.
    fn noted(&mut self, (owner, version): (MachineId, u64)) {
        self.session_at = Some(if owner == self.machine { version } else { 0 });
    }

    /// Notes its session's record when `view` shows it. The workspace answers one of its
    /// sessions, which may be another, such as an earlier one with a turn: the session is then
    /// noted only once it has ended, when nothing of it runs on the machine.
    fn note(&mut self, view: &dyn FleetView) {
        if self.session_at.is_some() {
            return;
        }
        let Some((workspace, id)) = self.session else {
            return;
        };
        match view.session_of(workspace) {
            Some(record) if record.body.id == id => {
                self.noted((record.owner, record.version));
            }
            _ if matches!(
                view.session_state(id),
                Some(
                    foundry_proto::state::SessionState::Finished
                        | foundry_proto::state::SessionState::Failed
                )
            ) =>
            {
                self.session_at = Some(0);
            }
            _ => {}
        }
    }

    /// Whether a pick that reads `view` counts it: until `view` holds a sample of the machine
    /// newer than its session's record.
    fn counts(&self, view: &dyn FleetView) -> bool {
        match (self.session_at, placing::sampled(view, self.machine)) {
            (Some(at), Some(newest)) => newest <= at,
            _ => true,
        }
    }
}

/// The book as the [`placing::Shares`] of one step's picks: each pick counts every hold, and
/// what it picks is held for the ticket's project, under the book's lock, in the name of the
/// step's run. A claim's step has no run yet: its hold is named once the claim has made one
/// ([`Book::claimed`]).
struct Booking<'a> {
    book: &'a Book,
    ticket: Ticket,
    step: Option<Step>,
}

/// The run a step of the pass works, as the pass's read of its ledger shows it.
#[derive(Clone, Debug)]
struct Step {
    run: RunId,
    launches: usize,
    placements: usize,
    state: Option<State>,
}

impl Step {
    fn of(k: &Known) -> Self {
        let (launches, _) = launched(&k.events);
        Step {
            run: k.info.id.clone(),
            launches,
            placements: placements(&k.events).0,
            state: k.info.state,
        }
    }
}

impl placing::Shares for Booking<'_> {
    fn choose(
        &self,
        view: &dyn FleetView,
        hold: bool,
        choose: &mut dyn FnMut(&placing::Count<'_>) -> Option<MachineId>,
    ) {
        let mut state = self.book.lock();
        let on = state.counted(view);
        let picked = choose(&|machine| on.get(&machine).copied().unwrap_or(0));
        if hold
            && state.current(self.ticket)
            && let Some(machine) = picked
        {
            let holds = state.holds.entry(self.ticket.project).or_default();
            let Some(step) = &self.step else {
                holds.push(Hold::picked(machine));
                return;
            };
            // A run has one placement waiting for its launch at most: this pick replaces an
            // earlier one of the run that has not launched.
            holds.retain(|hold| {
                hold.run.as_ref() != Some(&step.run) || hold.launches != step.launches
            });
            holds.push(Hold {
                run: Some(step.run.clone()),
                launches: step.launches,
                state: step.state,
                placements: step.placements,
                ..Hold::picked(machine)
            });
        }
    }
}

/// One pass's hold on its project's entry in the [`Book`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    project: ProjectId,
    epoch: u64,
}

impl BookState {
    fn current(&self, ticket: Ticket) -> bool {
        self.epochs.get(&ticket.project).copied().unwrap_or(0) == ticket.epoch
    }

    fn total(&self, of: impl Fn(&Held) -> u32) -> u32 {
        self.held
            .values()
            .fold(0u32, |sum, held| sum.saturating_add(of(held)))
    }

    /// `project`'s holds follow `held`, what its ledger shows. A run finished is held no more,
    /// and so is one whose session it was placed for has not launched when the ledger records
    /// no placement since the pick (the step that picked ended before it wrote the machine),
    /// the newest placement was given up, or the run stopped stuck or for questions. One whose
    /// session the ledger shows launched now is noted with it, and with its record when the
    /// pass's view shows that. A run the ledger shows placed, by its claim or by a round, that
    /// no hold waiting for that launch names is held. A hold whose claim is under way, with no
    /// run named, is kept.
    fn follow(&mut self, project: ProjectId, held: &Held) {
        let holds = self.holds.entry(project).or_default();
        holds.retain_mut(|hold| {
            let Some(run) = &hold.run else {
                return true;
            };
            let Some(now) = held.placing.iter().find(|p| &p.run == run) else {
                return false;
            };
            if now.launches > hold.launches {
                if hold.session.is_none() {
                    hold.session = now.session;
                }
                if hold.session_at.is_none()
                    && hold.session == now.session
                    && let Some(record) = now.record
                {
                    hold.noted(record);
                }
                return true;
            }
            if now.placements <= hold.placements || now.given_up {
                return false;
            }
            now.state == hold.state || !matches!(now.state, Some(State::Stuck | State::NeedsInfo))
        });
        for now in &held.placing {
            if let Some(machine) = now.placed
                && !holds.iter().any(|hold| hold.run.as_ref() == Some(&now.run))
            {
                holds.push(Hold {
                    run: Some(now.run.clone()),
                    launches: now.launches,
                    state: now.state,
                    placements: now.placements.saturating_sub(1),
                    ..Hold::picked(machine)
                });
            }
        }
    }

    /// A pass of `project` begins or ends: no step of it is under way, so a hold that names no
    /// run is let go.
    fn between_passes(&mut self, project: ProjectId) {
        if let Some(holds) = self.holds.get_mut(&project) {
            holds.retain(|hold| hold.run.is_some());
        }
    }

    /// How many holds each machine has that a pick reading `view` counts, each hold first noting
    /// its session's record when `view` shows it.
    fn counted(&mut self, view: &dyn FleetView) -> BTreeMap<MachineId, u32> {
        let mut on = BTreeMap::new();
        for hold in self.holds.values_mut().flatten() {
            hold.note(view);
        }
        for hold in self
            .holds
            .values()
            .flatten()
            .filter(|hold| hold.counts(view))
        {
            let n: &mut u32 = on.entry(hold.machine).or_insert(0);
            *n = n.saturating_add(1);
        }
        on
    }

    /// `project`'s claim to the next run, with the priority `shared` gives it.
    fn claimant(&self, project: ProjectId, shared: &SharedSettings) -> Claimant {
        Claimant {
            project,
            priority: shared.priority_of(project),
            runs: self.held.get(&project).map_or(0, |held| held.runs),
            granted: self.granted.get(&project).copied(),
        }
    }
}

impl Book {
    fn lock(&self) -> std::sync::MutexGuard<'_, BookState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The ticket of a pass of `project` that is about to check its lease. Taken before that
    /// check, so a project forgotten after it (the service releases the lease, then forgets)
    /// leaves the ticket stale.
    fn ticket(&self, project: ProjectId) -> Ticket {
        let epoch = self.lock().epochs.get(&project).copied().unwrap_or(0);
        Ticket { project, epoch }
    }

    /// The ticket's pass begins, its project holding `held`: its entry is set, and its holds
    /// follow `held`. `false` for a stale ticket, which writes nothing.
    fn begin(&self, ticket: Ticket, held: Held) -> bool {
        let mut state = self.lock();
        if !state.current(ticket) {
            return false;
        }
        state.between_passes(ticket.project);
        state.follow(ticket.project, &held);
        state.held.insert(ticket.project, held.slots());
        true
    }

    /// The pass ends, its project holding `held`.
    fn finish(&self, ticket: Ticket, held: Held) {
        let mut state = self.lock();
        if state.current(ticket) {
            state.between_passes(ticket.project);
            state.follow(ticket.project, &held);
            state.held.insert(ticket.project, held.slots());
        }
    }

    /// Partway through the pass, its project holds `held`, which its ledger shows now.
    fn update(&self, ticket: Ticket, held: Held) {
        let mut state = self.lock();
        if state.current(ticket) {
            state.follow(ticket.project, &held);
            state.held.insert(ticket.project, held.slots());
        }
    }

    /// The claim under way of the ticket's project made `run`, which its hold now names: the
    /// one hold of the project with no run named, as a pass makes one claim at a time.
    fn claimed(&self, ticket: Ticket, run: &RunId) {
        let mut book = self.lock();
        if !book.current(ticket) {
            return;
        }
        if let Some(hold) = book
            .holds
            .get_mut(&ticket.project)
            .and_then(|holds| holds.iter_mut().find(|hold| hold.run.is_none()))
        {
            hold.run = Some(run.clone());
            hold.state = Some(State::Triage);
        }
    }

    /// The claim under way of the ticket's project made no run: its machine is held no more.
    fn unclaimed(&self, ticket: Ticket) {
        let mut state = self.lock();
        if state.current(ticket)
            && let Some(holds) = state.holds.get_mut(&ticket.project)
        {
            holds.retain(|hold| hold.run.is_some());
        }
    }

    /// Takes one of the fleet's `max` run slots for the ticket's project, when one is free.
    fn take_run(&self, ticket: Ticket, max: u32) -> bool {
        let mut state = self.lock();
        if !state.current(ticket) || state.total(|h| h.runs) >= max {
            return false;
        }
        let held = state.held.entry(ticket.project).or_default();
        held.runs = held.runs.saturating_add(1);
        true
    }

    /// A claim of the ticket's project was made: the grant count rises and the project is
    /// stamped with it, which the score's tie-break reads. Only a claim that is made counts, not
    /// one whose placement or start failed and gave its slot back. Nothing for a stale ticket.
    fn grant(&self, ticket: Ticket) {
        let mut state = self.lock();
        if state.current(ticket) {
            state.grants = state.grants.saturating_add(1);
            let grants = state.grants;
            state.granted.insert(ticket.project, grants);
        }
    }

    /// The ticket's project is waiting: its pass `pass` left an unblocked ready issue unclaimed
    /// (see the module's step 6). A new mark replaces the old. Nothing for a stale ticket.
    fn wait(&self, ticket: Ticket, pass: u64, login: &str, name: &str) {
        let mut state = self.lock();
        if state.current(ticket) {
            state.waiting.insert(
                ticket.project,
                Mark {
                    pass,
                    login: login.to_owned(),
                    name: name.to_owned(),
                },
            );
        }
    }

    /// The ticket's project is not waiting. Nothing for a stale ticket.
    fn stop_waiting(&self, ticket: Ticket) {
        let mut state = self.lock();
        if state.current(ticket) {
            state.waiting.remove(&ticket.project);
        }
    }

    /// The ticket's pass ran to its end: it has now seen every other project's mark once more.
    /// A mark whose pass number is the one it saw last time counts again; a new one starts at
    /// one; a project that no longer waits is dropped. Nothing for a stale ticket.
    fn passed(&self, ticket: Ticket) {
        let mut state = self.lock();
        if !state.current(ticket) {
            return;
        }
        let rival = ticket.project;
        let before = state.seen.remove(&rival).unwrap_or_default();
        let now: BTreeMap<ProjectId, (u64, u32)> = state
            .waiting
            .iter()
            .filter(|(project, _)| **project != rival)
            .map(|(project, mark)| {
                let count = match before.get(project) {
                    Some((pass, count)) if *pass == mark.pass => count.saturating_add(1),
                    _ => 1,
                };
                (*project, (mark.pass, count))
            })
            .collect();
        if !now.is_empty() {
            state.seen.insert(rival, now);
        }
    }

    /// The login and name of each waiting project, other than the ticket's own, that has a
    /// stronger claim to the next run than the ticket's project. A mark the ticket's project has
    /// seen unchanged across two of its own passes is left out, so a hung pass holds no one up.
    /// Empty for a stale ticket.
    fn stronger_waiting(&self, ticket: Ticket, shared: &SharedSettings) -> Vec<(String, String)> {
        let state = self.lock();
        if !state.current(ticket) {
            return Vec::new();
        }
        let own = state.claimant(ticket.project, shared);
        let seen = state.seen.get(&ticket.project);
        state
            .waiting
            .iter()
            .filter(|(project, _)| **project != ticket.project)
            .filter(|(project, mark)| {
                let expired = seen
                    .and_then(|seen| seen.get(*project))
                    .is_some_and(|(pass, count)| *pass == mark.pass && *count >= 2);
                !expired && stronger(&state.claimant(**project, shared), &own)
            })
            .map(|(_, mark)| (mark.login.clone(), mark.name.clone()))
            .collect()
    }

    /// The pass that set `project`'s mark, when it waits.
    #[cfg(test)]
    fn waiting_pass(&self, project: ProjectId) -> Option<u64> {
        self.lock().waiting.get(&project).map(|mark| mark.pass)
    }

    /// How many of the fleet's `max` run slots are free now.
    pub(super) fn runs_free(&self, max: u32) -> u32 {
        max.saturating_sub(self.lock().total(|h| h.runs))
    }

    /// Gives back a run slot taken and not spent.
    fn give_run(&self, ticket: Ticket) {
        let mut state = self.lock();
        if state.current(ticket)
            && let Some(held) = state.held.get_mut(&ticket.project)
        {
            held.runs = held.runs.saturating_sub(1);
        }
    }

    /// Takes one of the fleet's `max` gate slots, when one is free.
    fn take_gate(&self, ticket: Ticket, max: u32) -> bool {
        let mut state = self.lock();
        if !state.current(ticket) || state.total(|h| h.gates) >= max {
            return false;
        }
        let held = state.held.entry(ticket.project).or_default();
        held.gates = held.gates.saturating_add(1);
        true
    }

    /// Gives back a gate slot taken and not spent.
    fn give_gate(&self, ticket: Ticket) {
        let mut state = self.lock();
        if state.current(ticket)
            && let Some(held) = state.held.get_mut(&ticket.project)
        {
            held.gates = held.gates.saturating_sub(1);
        }
    }

    /// The project is about to run here, or to run again: its entry is `held`, what its ledger
    /// holds, and a pass begun before this changes nothing after it. Its runs count against
    /// the fleet's limit from now, before its first pass reaches [`Book::begin`], which is the
    /// count every other project's pass claims against.
    fn seed(&self, project: ProjectId, held: Held) {
        let mut state = self.lock();
        state.between_passes(project);
        state.follow(project, &held);
        state.held.insert(project, held.slots());
        let epoch = state.epochs.entry(project).or_insert(0);
        *epoch = epoch.saturating_add(1);
    }

    /// The project no longer runs here: it holds nothing of the fleet, and a pass of it still
    /// under way changes nothing here.
    pub fn forget(&self, project: ProjectId) {
        let mut state = self.lock();
        state.held.remove(&project);
        state.holds.remove(&project);
        state.waiting.remove(&project);
        state.granted.remove(&project);
        state.seen.remove(&project);
        for seen in state.seen.values_mut() {
            seen.remove(&project);
        }
        let epoch = state.epochs.entry(project).or_insert(0);
        *epoch = epoch.saturating_add(1);
    }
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
        }
    }
}

impl From<TrackerError> for Failure {
    fn from(error: TrackerError) -> Self {
        Failure {
            logged: matches!(error, TrackerError::Paused { .. }),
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
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_pass(world, memo, pass, ticket)
    }));
    match ran {
        Ok(report) => report,
        Err(_) => {
            // A step that ran before the panic may have recorded a run that holds a slot: the
            // book is set from the ledger, as after any failed pass. A ledger that cannot be
            // read leaves it to the next pass.
            if let Ok(known) = known_of(world.ledger, &world.project.repo) {
                world.book.finish(
                    ticket,
                    Pass::holding(&known, Some(world.view), Some(world.worker)),
                );
            }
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
    failed(world, memo, PassReport::default(), pass, error.into())
}

fn run_pass(world: &World<'_>, memo: &mut Memo, pass: u64, ticket: Ticket) -> PassReport {
    let mut report = PassReport::default();
    let project = world.project.id;
    if matches!(world.lease, LeaseState::NoToken) {
        world.book.stop_waiting(ticket);
        let why = NotHolding::NoToken {
            login: world.project.login.clone(),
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
        Ok(config) => config,
        Err(error) => {
            if world.guard.check().is_ok() {
                world.worker.tidy();
            }
            return failed(world, memo, report, pass, error);
        }
    };
    // 2. The lease.
    let Ok(generation) = world.guard.check() else {
        // Only the passes that hold the lease count toward the idle reason.
        memo.failures = 0;
        memo.failed = None;
        world.book.stop_waiting(ticket);
        not_holding(world, &mut report, pass);
        return report;
    };
    report.generation = Some(generation);
    // What the project's host still owes on ended runs' workspaces is carried on each pass that
    // holds the lease, whatever the config says: a workspace left running costs money.
    world.worker.tidy();
    let config = match config {
        Ok(config) => config,
        Err(idle) => {
            // A config that does not load is the project's, not a failed pass.
            memo.failures = 0;
            memo.failed = None;
            let mut results = PassResults::new(project);
            results.pass = pass;
            results.generation = generation;
            results.idle = Some(world.tracker.hide(&idle));
            results.to_remove = world.worker.to_remove().unwrap_or_default();
            memo.last = Some(results.clone());
            write(world, &mut report, status::build(results));
            return report;
        }
    };
    let mut results = PassResults::new(project);
    results.pass = pass;
    results.generation = generation;
    results.owner_ignored = config.owner_set;
    let ledger = world.ledger.at(generation);
    let settings = RunSettings {
        fleet: world.shared.factory.clone().unwrap_or_default(),
        // A project on a host is paused by its host setting, where a fleet project is paused by
        // its factory setting.
        project: match world.project.host {
            Some(_) => foundry_proto::factory::ProjectFactory {
                paused: world
                    .shared
                    .project_host
                    .get(&project)
                    .is_some_and(|host| host.paused),
                ..Default::default()
            },
            None => world
                .shared
                .project_factory
                .get(&project)
                .cloned()
                .unwrap_or_default(),
        },
        machines: world.shared.machines.clone(),
    };
    let mut one = Pass {
        world,
        config: &config,
        ledger: &ledger,
        settings: &settings,
        results,
        report,
        memo,
        titles: BTreeMap::new(),
        ticket,
    };
    match one.go() {
        Ok(()) => {
            let Pass {
                mut results,
                mut report,
                memo,
                ..
            } = one;
            // The host's workspaces as they stand once the pass has acted. A pass that fails
            // repeats these, as it repeats the rest of the last good results.
            results.to_remove = world.worker.to_remove().unwrap_or_default();
            memo.failures = 0;
            memo.failed = None;
            memo.last = Some(results.clone());
            memo.online = Some(world.view_online());
            write(world, &mut report, status::build(results));
            report
        }
        Err(Ended::Lost) => {
            // What the pass placed stays held as its ledger shows it, and a session it launched
            // is noted, so the hold ends once a sample shows it even if no pass of this project
            // begins again here.
            if let Ok(known) = one.known() {
                world.book.finish(
                    ticket,
                    Pass::holding(&known, Some(world.view), Some(world.worker)),
                );
            }
            let mut report = one.report;
            report.lease_lost = true;
            world.book.stop_waiting(ticket);
            not_holding(world, &mut report, pass);
            report
        }
        Err(Ended::Failed(error)) => {
            // A step that failed may have recorded a run that holds a slot: the book is set
            // from the ledger before the next pass, so that no other project's pass claims it.
            if let Ok(known) = one.known() {
                world.book.finish(
                    ticket,
                    Pass::holding(&known, Some(world.view), Some(world.worker)),
                );
            }
            let Pass { report, memo, .. } = one;
            failed(world, memo, report, pass, error)
        }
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
}

/// The pass count for this pass: one more than the last, which at the first pass is the count
/// of the newest status this machine wrote for the project, so it rises across a restart.
fn next_pass(world: &World<'_>, memo: &mut Memo) -> u64 {
    let last = *memo.pass.get_or_insert_with(|| {
        let store = world.store.lock().unwrap_or_else(PoisonError::into_inner);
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
                login: world.project.login.clone(),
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
        LeaseState::Unknown { reason } => idle_not_holding(project, (*reason).to_owned()),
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
        .unwrap_or_else(|| PassResults::new(world.project.id));
    results.pass = pass;
    results.generation = generation;
    // The host's workspaces as the worker's records hold them now, which needs no read of
    // GitHub or the host; only a worker that read no records leaves the last good list.
    if let Some(listed) = world.worker.to_remove() {
        results.to_remove = listed;
    }
    if memo.failures >= IDLE_AFTER_FAILURES {
        results.idle = Some(format!(
            "{} passes in a row failed; the last: {error}",
            memo.failures
        ));
    }
    write(world, &mut report, status::build(results));
    report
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
    let written = store.own_next_factory_version().and_then(|version| {
        store.apply_factory(
            &FactoryRecord {
                owner: me,
                version,
                body: FactoryBody::Status(status),
            },
            me,
        )
    });
    match written {
        Ok(Applied::Stored) => Ok(()),
        Ok(other) => Err(format!("the status was not stored: {other:?}")),
        Err(error) => Err(format!("the status could not be written: {error}")),
    }
}

/// Writes `status` as this machine's record, and keeps it on the report.
fn write(world: &World<'_>, report: &mut PassReport, mut status: FactoryStatus) {
    status.credential = world.credential.clone();
    let mut store = world.store.lock().unwrap_or_else(PoisonError::into_inner);
    if let Err(error) = store_status(&mut store, world.me, status.clone()) {
        tracing::warn!(project = %status.project, "factory: {error}");
    }
    report.status = Some(status);
}

/// The project's config: the copy of an unmoved head, else read at the head. `Ok(Err(why))` is
/// a file that is missing or does not load, which leaves the project idle; `Err` is a tracker
/// error, which ends the pass.
fn read_config(
    world: &World<'_>,
    memo: &mut Memo,
) -> Result<Result<ProjectConfig, String>, Failure> {
    let repo = &world.project.repo;
    let tracker = world.tracker;
    let branch = tracker.default_branch(repo)?;
    let head = tracker.branch_tip(repo, &branch)?;
    if let Some((at, config)) = &memo.config
        && *at == head
    {
        return Ok(config.clone());
    }
    let config = config::read_at(tracker, repo, &branch, &head)?;
    memo.config = Some((head, config.clone()));
    Ok(config)
}

/// One pass that holds the lease.
struct Pass<'a, 'w> {
    world: &'a World<'w>,
    config: &'a ProjectConfig,
    ledger: &'a Ledger,
    settings: &'a RunSettings,
    results: PassResults,
    report: PassReport,
    memo: &'a mut Memo,
    /// Each issue's title, from the listings read.
    titles: BTreeMap<u64, String>,
    /// The pass's hold on the book, taken before the lease was checked.
    ticket: Ticket,
}

/// Why no machine can take a claim: `waiting behind <names>` when every machine was kept for a
/// stronger waiting project, else the refusals as they are, the kept ones among them.
fn no_machine_reason(refused: &placing::Refused) -> String {
    if refused.all_kept {
        format!("waiting behind {}", refused.kept_for.join(", "))
    } else {
        format!("no machine can take it now: {}", refused.reasons.join("; "))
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
fn launched(
    events: &[foundry_proto::factory::RunEvent],
) -> (usize, Option<(WorkspaceId, SessionId)>) {
    let mut count = 0;
    let mut newest = None;
    for event in events.iter().filter(|e| e.event == names::SESSION_LAUNCHED) {
        count += 1;
        let id = |key: &str| {
            event
                .data
                .get(key)
                .and_then(serde_json::Value::as_str)
                .and_then(|text| text.parse::<uuid::Uuid>().ok())
        };
        newest = id("worktree")
            .zip(id("thread_id"))
            .map(|(workspace, session)| (WorkspaceId(workspace), SessionId(session)));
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

/// Sets `project`'s entry of `book` from what its runs in `ledger` hold. The service does this
/// when it starts the project's tasks, whether the first time or after the project's token
/// changed, so that the project's runs are counted before its first pass has read anything.
/// A project that is no longer watched is [`Book::forget`]ten instead.
pub fn seed(
    book: &Book,
    ledger: &Ledger,
    project: ProjectId,
    repo: &str,
) -> Result<(), StoreError> {
    let held = Pass::holding(&known_of(ledger, repo)?, None, None);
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
        tracker: world.tracker,
        worker: world.worker,
        view: world.view,
        ledger,
        guard: world.guard,
        project: world.project,
        config,
        settings,
        clock: world.clock,
        snapshot: memo.snapshot.clone(),
        reads: memo.reads.clone(),
    }
}

impl<'a, 'w> Pass<'a, 'w> {
    fn ctx(&self, config: &'a ProjectConfig) -> RunContext<'a> {
        context(self.world, self.ledger, self.settings, config, self.memo)
    }

    fn note(&mut self, run: &RunId, said: impl Into<String>) {
        self.report.runs.push((run.clone(), said.into()));
    }

    fn title(&self, issue: u64) -> String {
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
        let held = Self::holding(&known, Some(self.world.view), Some(self.world.worker));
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

    /// What this project's runs hold of the fleet, by their events, with the records of their
    /// sessions that `view` shows.
    fn holding(known: &[Known], view: Option<&dyn FleetView>, worker: Option<&dyn Worker>) -> Held {
        let place = |k: &Known| worker.and_then(|worker| worker.host_place(&k.info.id));
        Held {
            runs: count(
                known
                    .iter()
                    .filter(|k| holds_run_slot(&k.info, place(k).as_ref()))
                    .count(),
            ),
            gates: count(
                known
                    .iter()
                    .filter(|k| gating::gate_holds_slot(&k.events))
                    .count(),
            ),
            placing: known
                .iter()
                .map(|k| {
                    let (launches, session) = launched(&k.events);
                    let (placements, given_up, waiting) = placements(&k.events);
                    let record = session.zip(view).and_then(|((workspace, id), view)| {
                        let record = view.session_of(workspace)?;
                        (record.body.id == id).then_some((record.owner, record.version))
                    });
                    Placing {
                        run: k.info.id.clone(),
                        launches,
                        session,
                        record,
                        state: k.info.state,
                        placements,
                        given_up,
                        placed: Self::placed(k, waiting),
                    }
                })
                .collect(),
        }
    }

    fn go(&mut self) -> Result<(), Ended> {
        let world = self.world;
        let known = self.known()?;
        // The fleet's slots: this project's runs hold what their events say, and every other
        // project's entry in the book holds theirs.
        let held = Self::holding(&known, Some(world.view), Some(world.worker));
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
        // What the run steps keep is for the unfinished runs only.
        self.memo
            .reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|run| known.iter().any(|k| k.info.id == *run));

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
            let said = match start::advance(&ctx, &run) {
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
            if !k.info.confirmed {
                continue;
            }
            let pending = feedback::round_pending(&k.events);
            if pending || k.info.state == Some(State::PrOpen) {
                later.push(k);
                continue;
            }
            let step = booking(Some(Step::of(k)));
            let worked =
                self.with_retry_slot(run, |pass| pass.work_run(k, &mut Reserved::sharing(&step)));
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
            let fed = self.with_retry_slot(&k.info.id, |pass| {
                pass.feedback(k, &mut Reserved::sharing(&step))
            });
            let said = match fed {
                Ok(said) => said,
                Err(error) => ending(error)?,
            };
            self.note(&k.info.id, said);
        }

        // 6. The claims.
        let claims = booking(None);
        self.claims(&known, &mut Reserved::sharing(&claims))?;

        // 7. The sweeps: orphans for a machine heard from again, and finished runs.
        self.sweep()?;
        self.host_idle();

        // 8. What the status says. Nothing is written after its read of the ledger, so the book
        // is set from the same read.
        let after = self.results_of()?;
        world.book.finish(
            ticket,
            Self::holding(&after, Some(world.view), Some(world.worker)),
        );
        // The pass ran to its end: the marks of the other projects are seen once more.
        world.book.passed(ticket);
        Ok(())
    }

    fn ticket(&self) -> Ticket {
        self.ticket
    }

    /// Works `run`'s step with `step`. A run or feedback round whose create the host refused
    /// holds no slot: it takes one first, so the host may send the create again, and gives it
    /// back in the same pass when the retry was not sent.
    fn with_retry_slot<T>(&mut self, run: &RunId, step: impl FnOnce(&mut Self) -> T) -> T {
        let world = self.world;
        let took = self.slotless(run)
            && world
                .book
                .take_run(self.ticket, self.settings.fleet.max_runs);
        if took {
            world.worker.grant(run);
        }
        let stepped = step(self);
        if took && self.slotless(run) {
            world.book.give_run(self.ticket);
            // The grant goes with the slot: no later step of the pass sends on it.
            world.worker.revoke(run);
        }
        stepped
    }

    /// Whether `run` is on a host and its create was refused, so it holds no slot.
    fn slotless(&self, run: &RunId) -> bool {
        let place = self
            .world
            .project
            .host
            .and_then(|_| self.world.worker.host_place(run));
        refused_on_host(place.as_ref())
    }

    /// The runs in the order a pass works them. On a host the order is, stable: a run at rest
    /// with no gate in flight, whose next start is a wake; a run whose gate is in flight or whose
    /// pull request is reported; then the rest.
    fn in_order<'k>(&self, known: &'k [Known]) -> Vec<&'k Known> {
        let mut order: Vec<&Known> = known.iter().collect();
        if self.world.project.host.is_some() {
            let class = |k: &&Known| {
                let gating = gating::gate_running(&k.events);
                let rested = self
                    .world
                    .worker
                    .host_place(&k.info.id)
                    .is_some_and(|place| place.rested);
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

    /// What a project on a host says of itself once its pass has acted. A condition that fails
    /// leaves it idle at once, as each pass checks again. A step that waits on a refusal for
    /// quota, credit or a member's limit raises "factory idle" with the host's reason on the
    /// third pass of the wait and not the second, and so do three passes on which the host did
    /// not answer.
    fn host_idle(&mut self) {
        let world = self.world;
        let Some(kind) = world.project.host else {
            return;
        };
        let state = world.worker.host_state().unwrap_or_default();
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
        let idle = if let Some(why) = state.refused {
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
        if let Some(idle) = idle {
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
                let claim = newest_claim(
                    &comments,
                    &world.project.login,
                    world.project.bot.as_deref(),
                );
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
                ..
            }) if world.project.host != Some(kind) => Ok(Found::Foreign),
            Some(Claim::Foundry { run, .. })
                if run.repo().eq_ignore_ascii_case(repo) && run.issue() == issue.number =>
            {
                Ok(Found::Ours(run))
            }
            Some(_) => Ok(Found::Foreign),
            None => {
                let next = self.ledger.next_attempt(repo, issue.number)?;
                for attempt in (1..=next).rev() {
                    let name = format!("fac/{}-{attempt}", issue.number);
                    if world
                        .view
                        .workspace_named(world.project.id, &name)
                        .is_some()
                        && let Ok(run) = RunId::new(repo, issue.number, attempt)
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
            state: state
                .label()
                .strip_prefix("factory:")
                .unwrap_or(state.label())
                .to_owned(),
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
        let excused = self
            .world
            .worker
            .host_place(&k.info.id)
            .map(|place| place.excused)
            .unwrap_or_default();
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
        let config = run_config(self.config, k.info.base.as_deref());
        let ctx = context(self.world, self.ledger, self.settings, &config, self.memo);
        let gate_holds = k.info.pr_reported || k.seen.pass.is_some();
        // A session that may be at work on a machine cut off for 15 minutes is an interruption
        // with its pull request reported too (#367): the resume step has the run, and a gate in
        // flight, which is not read while the session may be at work, does not hide it.
        let resume_has_it = gate_holds && resume::takes_from_the_gate(&ctx, &k.events);
        if gating::gate_running(&k.events) && !resume_has_it {
            let unmade = !gating::gate_holds_slot(&k.events);
            // A gate at a host not yet made waits on its build workspace's pause, on room or on
            // a gate slot, with the run's clock running: `limits.minutes` ends a wait that never
            // ends, as it does a build.
            if unmade && let Some(said) = self.time_limit(&ctx, k)? {
                return Ok(said);
            }
            // Its slot is already counted: a gate in flight is polled, not placed. A gate at a
            // host not yet made holds none, so the pass takes one for it to be made with.
            return self.gate(&ctx, run, unmade);
        }
        if k.seen.stop_requested && matches!(state, Some(State::Building | State::Stuck)) {
            match stop::advance(&ctx, run)? {
                StopStep::Skipped { .. } => {}
                StopStep::GateHolds => return self.gate(&ctx, run, true),
                StopStep::Stuck { .. } => return Ok("stuck: stopped by hand".into()),
                other => return Ok(format!("stop: {other:?}")),
            }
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
            match resume::advance(&ctx, run)? {
                ResumeStep::Skipped { .. } | ResumeStep::Moved { .. } => {}
                ResumeStep::NeedsMachine(_) => {
                    return match placing::place_run(
                        world.view,
                        world.shared,
                        &world.project.login,
                        reserved,
                    ) {
                        // Its machine is reserved now, whatever the ledger shows of it later.
                        Ok(target) => {
                            Ok(format!("resume: {:?}", resume::placed(&ctx, run, target)?))
                        }
                        Err(reasons) => Ok(format!(
                            "the resume waits for a machine: {}",
                            reasons.join("; ")
                        )),
                    };
                }
                other => return Ok(format!("resume: {other:?}")),
            }
        }
        if !matches!(state, None | Some(State::Triage | State::NeedsInfo)) {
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
                Ok(format!("start: {:?}", start::advance(&ctx, run)?))
            }
            Some(State::Building) => {
                let step = building::advance(&ctx, run)?;
                let mut said = format!("build: {step:?}");
                if let BuildStep::ReadyForGate { .. } = step {
                    said = format!("{said}; {}", self.gate(&ctx, run, true)?);
                }
                let forwarded = feedback::forward(&ctx, run)?;
                if forwarded.comments > 0 || forwarded.body_edit {
                    said = format!("{said}; forwarded {forwarded:?}");
                }
                Ok(said)
            }
            Some(State::NeedsInfo | State::Stuck) => {
                Ok(format!("build: {:?}", building::advance(&ctx, run)?))
            }
            Some(other) => Ok(format!("left in {}", other.label())),
        }
    }

    /// The gate step of `run`, with what it says.
    /// A gate slot of the fleet is taken for the step, and given back when it placed no gate.
    fn gate(
        &mut self,
        ctx: &RunContext<'_>,
        run: &RunId,
        may_place: bool,
    ) -> Result<String, RunError> {
        let book = self.world.book;
        let ticket = self.ticket();
        let taken = may_place && book.take_gate(ticket, self.settings.fleet.max_gates);
        let mut slots = Slots {
            runs_free: 0,
            gates_free: u32::from(taken),
        };
        let step = gating::advance(ctx, run, self.world.shared, &mut slots);
        if taken && slots.gates_free > 0 {
            book.give_gate(ticket);
        }
        let step = step?;
        if let GateStep::BackingOff { .. } = step {
            self.results.gate_infra.push(run.clone());
        }
        Ok(format!("gate: {step:?}"))
    }

    /// The feedback step of a run in `pr-open`, or one a round owns.
    /// A run slot of the fleet is taken only once feedback is found and a round can start, and
    /// given back when no round took it.
    fn feedback(&mut self, k: &Known, reserved: &mut Reserved<'_>) -> Result<String, RunError> {
        let run = &k.info.id;
        let config = run_config(self.config, k.info.base.as_deref());
        let ctx = context(self.world, self.ledger, self.settings, &config, self.memo);
        if k.info.state == Some(State::PrOpen) {
            match stop::reconcile(&ctx, run)? {
                ReconcileStep::Unchanged
                | ReconcileStep::Skipped { .. }
                | ReconcileStep::Archived { .. } => {}
                other => return Ok(format!("reconcile: {other:?}")),
            }
        }
        let book = self.world.book;
        let ticket = self.ticket();
        // First with no slot: the read of GitHub, when one is due, then holds none of the
        // fleet's, so another project's claim is not held up by a slow `gh`. A read that finds
        // nothing starts no round and is done. One that found feedback and had no slot to start
        // its round says `no run slot is free` (and records what it found, so the next read
        // goes to that round): only then is a slot taken, if one is free, and the step run once
        // more. Only a run in `pr-open` can start a round; one under way holds its slot already.
        let mut none = Slots {
            runs_free: 0,
            gates_free: 0,
        };
        let mut step = feedback::advance(&ctx, run, self.world.shared, &mut none, reserved)?;
        if k.info.state == Some(State::PrOpen)
            && matches!(&step, FeedbackStep::Waiting { reason } if reason == feedback::NO_SLOT)
            && book.take_run(ticket, self.settings.fleet.max_runs)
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
            let waiting = Waiting {
                issue: run.issue(),
                title: self.title(run.issue()),
                reason: reason.clone(),
                run: Some(run.clone()),
            };
            self.results.feedback_waiting.push(waiting);
        }
        Ok(format!("feedback: {step:?}"))
    }

    /// Step 6: ready issues claimed, `priority:high` ones first and each group oldest first,
    /// while a slot is free and placement has a machine.
    fn claims(&mut self, known: &[Known], reserved: &mut Reserved<'_>) -> Result<(), Ended> {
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
        // Why a claim of this pass that took a new slot found no machine, and whether some
        // machine was kept for a stronger waiting project. Each later issue waits with it, save
        // one whose claim takes no new slot when a machine was kept: no machine is kept from
        // that claim, and its own refusal is not kept here, as it would hide the kept machines
        // from the later claims that take a new slot.
        let mut no_machine: Option<(String, bool)> = None;
        // Whether an unblocked ready issue was left for want of a slot or a machine, which makes
        // the project a waiting one. A claim that placement gave a machine and that was then
        // skipped, refused, abandoned or failed does not: keeping machines back for it would
        // not help it.
        let mut left = false;
        // What the host says of the project is read before the loop and again after a claim,
        // which may have left a step waiting.
        let mut host_state = world.project.host.and(world.worker.host_state());
        for issue in issues {
            let n = issue.number;
            self.titles.insert(n, issue.title.clone());
            let of_issue: Vec<&Known> = known.iter().filter(|k| k.info.id.issue() == n).collect();
            let wait = |pass: &mut Self, reason: String| {
                let waiting = Waiting {
                    issue: n,
                    title: issue.title.clone(),
                    reason,
                    run: None,
                };
                pass.report.waiting.push(waiting.clone());
                pass.results.ready.push(waiting);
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
            // A project on a host claims only while the host answers: its workspace is made
            // there, and a claim now would only wait on it (a part of #364's rules).
            if let Some(kind) = world.project.host
                && !world.view.online(Target::Host(kind))
            {
                wait(
                    self,
                    format!("host {kind} does not answer, so nothing is claimed"),
                );
                continue;
            }
            // Nor while a condition of the host fails, a step of the project waits on a refusal, or
            // the host has no room for the machine of the build template: the issue stays in
            // `ready`, with no comment and no workspace. These are waits and not
            // `leave`s: keeping a machine back for the project would not help it.
            if let Some(kind) = world.project.host {
                let state = host_state.clone().unwrap_or_default();
                if let Some(why) = state.refused {
                    wait(self, why);
                    continue;
                }
                if let Some(why) = state.waits {
                    wait(
                        self,
                        format!(
                            "a step waits on {}, so nothing new is claimed: {why}",
                            kind.display_name()
                        ),
                    );
                    continue;
                }
            }
            if stale {
                wait(self, STALE_SNAPSHOT.into());
                continue;
            }
            if issue
                .labels
                .iter()
                .any(|l| l.eq_ignore_ascii_case(POSTPONED))
            {
                wait(self, "labelled postponed, so it is not claimed".into());
                continue;
            }
            // Room for the build template's machine is counted only for an issue that could be
            // claimed, since each count asks Vims.
            if world.project.host.is_some()
                && let Err(why) = world.worker.room(false)
            {
                wait(self, why);
                continue;
            }
            // The issue's own triage runs that have no session end with this claim, and leave
            // their slot to it.
            let freed = of_issue
                .iter()
                .filter(|k| {
                    holds_slot(&k.info)
                        && matches!(k.info.state, None | Some(State::Triage))
                        && !k.info.session
                })
                .count();
            if let Some((reason, kept)) = &no_machine
                && !(freed > 0 && *kept)
            {
                leave(self, reason.clone());
                continue;
            }
            // Read before the blockers, so an issue the limit holds back costs no read. Such an
            // issue counts as unblocked for the waiting mark, unless a verdict kept from an
            // earlier read, which costs none, still says it is blocked.
            if freed == 0 && book.runs_free(max) == 0 {
                let kept_blocked = self
                    .memo
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.issue(n))
                    .zip(self.memo.blockers.get(&n))
                    .is_some_and(|(snapped, kept)| {
                        kept.holds(&snapped.updated_at, world.clock.now(), BLOCKERS_EVERY)
                    });
                if kept_blocked {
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
            // Blocked as last read, with the issue unchanged since and the read recent: it
            // waits, with no read. Otherwise the issue is about to be claimed, and is read live,
            // once. The body is the snapshot's, as #412 asks; #463 has the claim check its live
            // body's Depends on.
            let kept = self
                .memo
                .blockers
                .get(&n)
                .filter(|kept| kept.holds(&snapped.updated_at, now, BLOCKERS_EVERY))
                .map(|kept| kept.found.clone());
            let blocked = match kept {
                Some(blocked) => Some(blocked),
                None => {
                    let blocked = read_blockers(world.tracker, &repo, n, &snapped.body)?;
                    match &blocked {
                        Some(text) => {
                            let read = KeptRead::new(text.clone(), &snapped.updated_at, now);
                            self.memo.blockers.insert(n, read);
                        }
                        None => {
                            self.memo.blockers.remove(&n);
                        }
                    }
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
            let stronger = if taken {
                book.stronger_waiting(ticket, world.shared)
            } else {
                Vec::new()
            };
            if taken && !book.take_run(ticket, max) {
                leave(self, NO_SLOT.into());
                continue;
            }
            let give_back = |book: &Book| {
                if taken {
                    book.give_run(ticket);
                }
            };
            let kept: Vec<placing::Kept> = stronger
                .iter()
                .map(|(login, name)| placing::Kept {
                    login: login.clone(),
                    name: name.clone(),
                })
                .collect();
            // Placement is not asked for a project on a host: its claim is at the host. A
            // machine of the fleet is picked and held under the book's lock: another project's
            // pass may have placed a run on it since this one began.
            let placed = match world.project.host {
                Some(kind) => Ok(Target::Host(kind)),
                None => placing::place_claim(
                    world.view,
                    world.shared,
                    &world.project.login,
                    reserved,
                    &kept,
                ),
            };
            let target = match placed {
                Ok(target) => target,
                Err(refused) => {
                    give_back(book);
                    let reason = no_machine_reason(&refused);
                    if taken {
                        no_machine = Some((reason.clone(), !refused.kept_for.is_empty()));
                    }
                    leave(self, reason);
                    continue;
                }
            };
            let ctx = self.ctx(self.config);
            let outcome = match start::claim(&ctx, n, target) {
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
                    let ctx = self.ctx(self.config);
                    let started = start::advance(&ctx, &run);
                    let said = match started {
                        Ok(step) => match step {
                            StartStep::Started { .. } => "claimed, session started".to_owned(),
                            other => format!("claimed on {target}: {other:?}"),
                        },
                        Err(error) => format!("claimed on {target}; {}", ending(error)?),
                    };
                    self.note(&run, said);
                    host_state = world.project.host.and(world.worker.host_state());
                }
                ClaimOutcome::Skipped { reason } => {
                    book.unclaimed(ticket);
                    give_back(book);
                    wait(self, reason);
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
                .projects
                .iter()
                .find(|p| p.id == world.project.id)
                .map_or(repo.as_str(), |p| p.name.as_str());
            book.wait(ticket, self.results.pass, &world.project.login, name);
        }
        Ok(())
    }

    /// Step 7: finished runs swept by the reconcile every [`STUCK_READ_EVERY`], and the
    /// orphans of every run archived when a machine is heard from again.
    fn sweep(&mut self) -> Result<(), Ended> {
        let world = self.world;
        let now = world.clock.now();
        let online = world.view_online();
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
        let runs = world
            .store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .runs_of(&repo)?;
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
                    || world
                        .store
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .run_has_event(&run, names::FINISHED)?);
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

    /// The live runs, the held-up runs and the finished runs, for the status.
    /// Answers the unfinished runs it read.
    fn results_of(&mut self) -> Result<Vec<Known>, Ended> {
        let world = self.world;
        let known = self.known()?;
        let now_ms = self.ledger.now_ms();
        let unfinished: BTreeSet<RunId> = known.iter().map(|k| k.info.id.clone()).collect();
        for k in &known {
            let run = k.info.id.clone();
            match k.info.state {
                Some(State::Stuck | State::NeedsInfo) => {
                    let kind = if k.info.state == Some(State::Stuck) {
                        HeldUpKind::Stuck
                    } else {
                        HeldUpKind::NeedsInfo
                    };
                    self.results.held_up.push(HeldUp {
                        run,
                        kind,
                        reason: k.seen.stuck.clone().unwrap_or_default(),
                        workspaces: workspaces_of(&k.seen),
                        pr_url: k.seen.last_pr.as_ref().map(|pr| pr.url.clone()),
                        sessions: sessions_of(&k.seen),
                        retryable: super::runs::retryable(&k.seen),
                        approved_at: k.seen.approved_at.clone(),
                        machine: stuck_machine(&k.seen),
                    });
                }
                _ if k.info.unreadable || !k.info.confirmed => {}
                state => {
                    let machine = live_machine_of(&k.seen).unwrap_or(world.me);
                    let place = world
                        .project
                        .host
                        .and_then(|_| world.worker.host_place(&run));
                    let excused = place
                        .as_ref()
                        .map(|place| place.excused.clone())
                        .unwrap_or_default();
                    let host = world.project.host.map(|kind| {
                        let place = place.clone();
                        RunOnHost {
                            kind,
                            workspace: place.as_ref().map_or_else(
                                || super::runs::progress::build_name(&run),
                                |place| place.workspace.clone(),
                            ),
                            unreachable: !world.view.online(Target::Host(kind)),
                            waits_on: place.and_then(|place| place.waits_on),
                        }
                    });
                    let used = super::runs::progress::next_gate_attempt(&k.seen).saturating_sub(1);
                    self.results.live(LiveRun {
                        title: self.title(run.issue()),
                        step: state
                            .map_or("claimed", |s| {
                                s.label().strip_prefix("factory:").unwrap_or(s.label())
                            })
                            .to_owned(),
                        machine,
                        gate_retries_used: used,
                        minutes_used: minutes_used(&k.seen, now_ms, &excused),
                        workspaces: workspaces_of(&k.seen),
                        sessions: sessions_of(&k.seen),
                        // A run whose create the host refused holds no slot, as `holding` counts.
                        holds_slot: holds_run_slot(&k.info, place.as_ref()),
                        holds_gate: gating::gate_holds_slot(&k.events),
                        relaunching: relaunching(&k.seen, &k.events),
                        host,
                        gating: state == Some(State::Building) && k.seen.pr_reported,
                        pr_url: k.seen.last_pr.as_ref().map(|pr| pr.url.clone()),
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
        let mut newest: BTreeMap<u64, &RunId> = BTreeMap::new();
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
        for (kind, state) in [
            (HeldUpKind::Stuck, State::Stuck),
            (HeldUpKind::NeedsInfo, State::NeedsInfo),
        ] {
            let of_kind: Vec<&Done> = waiting
                .iter()
                .filter(|(_, k)| *k == kind)
                .map(|(done, _)| *done)
                .collect();
            if of_kind.is_empty() {
                continue;
            }
            let repo = &world.project.repo;
            let listing = self.listing(state);
            let mut labelled: BTreeSet<u64> =
                listing.items.iter().map(|issue| issue.number).collect();
            if listing.cut {
                // A cut listing leaves issues out. Those this kind's runs are on are read
                // together, 100 to a call, and judged as the listing judges them: open and
                // carrying the label.
                let missing: Vec<u64> = of_kind
                    .iter()
                    .map(|done| done.run.run.issue())
                    .filter(|issue| !labelled.contains(issue))
                    .collect();
                let read = world.tracker.issue_labels(repo, &missing)?;
                labelled.extend(read.values().filter_map(|issue| {
                    let carries = issue.labels.iter().any(|label| label == state.label());
                    (!issue.closed && carries).then_some(issue.number)
                }));
            }
            for done in of_kind {
                if labelled.contains(&done.run.run.issue()) {
                    // A finished run's events are read only while a person holds it up. One
                    // that cannot be read names no workspace or session; it is still held up,
                    // and the failed read is logged so a store that keeps failing shows.
                    let progress = self
                        .ledger
                        .read(&done.run.run)
                        .inspect_err(|error| {
                            tracing::warn!(
                                project = %world.project.id,
                                run = %done.run.run,
                                "factory: a held-up run's events could not be read, so it names no workspace or session: {error}"
                            );
                        })
                        .map(|events| read_progress(&events))
                        .ok();
                    self.results.held_up.push(HeldUp {
                        run: done.run.run.clone(),
                        kind,
                        reason: done.reason.clone().unwrap_or_default(),
                        workspaces: progress.as_ref().map(workspaces_of).unwrap_or_default(),
                        pr_url: progress
                            .as_ref()
                            .and_then(|seen| seen.last_pr.as_ref())
                            .map(|pr| pr.url.clone())
                            .or_else(|| done.run.pr_url.clone()),
                        sessions: progress.as_ref().map(sessions_of).unwrap_or_default(),
                        retryable: progress.as_ref().is_some_and(super::runs::retryable),
                        approved_at: progress.as_ref().and_then(|seen| seen.approved_at.clone()),
                        machine: progress.as_ref().and_then(stuck_machine),
                    });
                }
            }
        }
        let mut done: Vec<&Done> = self.memo.finished.values().flatten().collect();
        // Newest first by where the `finished` event stands, then by run id for a tie.
        done.sort_by(|a, b| (&b.at, &b.run.run).cmp(&(&a.at, &a.run.run)));
        self.results.finished = done.into_iter().map(|done| done.run.clone()).collect();
        Ok(known)
    }

    /// Reads into the memo each run that is not in `unfinished` and not seen finished yet. A
    /// finished run's summary never changes, so a pass over a history it has seen reads no
    /// finished run's events.
    fn see_finished(&mut self, unfinished: &BTreeSet<RunId>) -> Result<(), Ended> {
        let world = self.world;
        let repo = &world.project.repo;
        let unseen: BTreeSet<RunId> = world
            .store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .runs_of(repo)?
            .into_iter()
            .filter(|id| !unfinished.contains(id) && !self.memo.finished.contains_key(id))
            .collect();
        if unseen.is_empty() {
            return Ok(());
        }
        for summary in self.ledger.run_summaries(&unseen) {
            if summary.unreadable {
                // A finished run a newer build wrote: not shown, and not read again.
                self.memo.finished.insert(summary.id, None);
                continue;
            }
            if !summary.finished {
                continue;
            }
            // The host forgets what it kept of the run in memory.
            world.worker.ended(&summary.id);
            let at = finishing(
                &world.store.lock().unwrap_or_else(PoisonError::into_inner),
                &summary.id,
            );
            let id = summary.id.clone();
            let reason = summary.reason.clone();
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
            self.memo
                .finished
                .insert(id, run.map(|run| Done { at, run, reason }));
        }
        Ok(())
    }
}

/// Where the newest `finished` event of `run` stands: its lease generation, its record's
/// version and its writer. A writer's versions only rise, and a later lease holder writes at a
/// higher generation, so this orders every machine's finished runs, which no clock does.
fn finishing(store: &Store, run: &RunId) -> Option<(u64, u64, MachineId)> {
    let mut newest = None;
    for writer in store.run_writers(run).ok()? {
        for (version, event) in store.run_events_by(run, writer, None).ok()? {
            if event.event == names::FINISHED {
                newest = newest.max(Some((event.generation, version, writer)));
            }
        }
    }
    newest
}

impl PassResults {
    fn live(&mut self, run: LiveRun) {
        self.runs.push(run);
    }
}

/// The machine of a run's newest workspace: the machine its newest round named, when that
/// round's workspace is the newest listed; otherwise the claim's. `None` when neither parses.
fn live_machine_of(seen: &super::runs::progress::Seen) -> Option<MachineId> {
    newest_round_machine(seen).or_else(|| seen.machine.as_deref().and_then(machine_id))
}

/// A machine id as the ledger writes one.
fn machine_id(text: &str) -> Option<MachineId> {
    uuid::Uuid::parse_str(text).ok().map(MachineId)
}

/// Whether a ready issue carries [`PRIORITY_HIGH`], in any case, as the whole name.
fn high_priority(issue: &IssueSummary) -> bool {
    issue
        .labels
        .iter()
        .any(|l| l.eq_ignore_ascii_case(PRIORITY_HIGH))
}

/// What `repo`'s issue `issue`, whose body is `body`, waits for: its open linked blockers, else
/// the open issues its `## Depends on` text names; `None` when nothing open blocks it.
fn read_blockers(
    tracker: &dyn Commenting,
    repo: &str,
    issue: u64,
    body: &str,
) -> Result<Option<String>, TrackerError> {
    let linked = tracker.open_blockers(repo, issue)?;
    if !linked.is_empty() {
        return Ok(Some(blocked_by(repo, &linked, "")));
    }
    let text = tracker.text_blockers(repo, issue, body)?;
    Ok((!text.is_empty()).then(|| blocked_by(repo, &text, FROM_TEXT)))
}

/// What a blocker the `## Depends on` text names carries after it.
pub(crate) const FROM_TEXT: &str = " (from Depends on, add the GitHub link)";

/// "blocked by #2, other/repo#3", each blocker followed by `suffix`, as the runner says it.
pub(crate) fn blocked_by(repo: &str, blockers: &[super::github::Blocker], suffix: &str) -> String {
    let named: Vec<String> = blockers
        .iter()
        .map(|blocker| {
            if blocker.repo.eq_ignore_ascii_case(repo) {
                format!("#{}{suffix}", blocker.number)
            } else {
                format!("{}#{}{suffix}", blocker.repo, blocker.number)
            }
        })
        .collect();
    format!("blocked by {}", named.join(", "))
}

/// GitHub in memory for the pass's tests and the service's: many issues of one repo.
#[cfg(test)]
pub(crate) mod testing {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};

    use serde_json::{Value, json};

    use crate::factory::github::gh::label_write_of;
    use crate::factory::github::{OtherKind, Tracker, TrackerError};
    use crate::factory::runs::testing::approval_answer;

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
        pub(crate) next_comment: u64,
        pub(crate) head: String,
        pub(crate) config: String,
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
    }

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
            self.state.lock().unwrap_or_else(PoisonError::into_inner)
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
                (Some("issue"), Some("edit")) => {
                    let n = number(2).unwrap_or(0);
                    let issue = state
                        .issues
                        .get_mut(&n)
                        .ok_or_else(|| Self::other(args, "no such issue"))?;
                    for label in Self::flag_values(args, "--add-label") {
                        if !issue.labels.contains(&label) {
                            issue.labels.push(label);
                        }
                    }
                    for label in Self::flag_values(args, "--remove-label") {
                        issue.labels.retain(|l| *l != label);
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
                (Some("api"), Some(path)) if path.starts_with("repos/") && !path.starts_with(&format!("repos/{REPO}")) => {
                    // An issue of another repo, named by a Depends on: open.
                    Ok(json!({"state": "open"}).to_string())
                }
                (Some("api"), Some(path)) => {
                    let rest = path.strip_prefix(&format!("repos/{REPO}")).unwrap_or(path);
                    if rest.is_empty() {
                        return Ok(json!({"default_branch": "main"}).to_string());
                    }
                    if rest == "/git/ref/heads/main" {
                        return Ok(json!({"object": {"sha": state.head, "type": "commit"}}).to_string());
                    }
                    if rest.starts_with("/git/ref/heads/") {
                        // A run's branch, pushed by no one in these tests.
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
                                .map(|(id, _, author, body)| json!({"id": id, "user": {"login": author}, "body": body}))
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
                        ["issues", n] => {
                            let n: u64 = n.parse().unwrap_or(0);
                            let open = state.issues.get(&n).is_some_and(|issue| !issue.closed);
                            Ok(json!({"state": if open { "open" } else { "closed" }}).to_string())
                        }
                        _ => Err(Self::other(args, "the hub does not know this path")),
                    }
                }
                (Some("pr"), Some("list")) => Ok("[]".into()),
                (Some("pr"), Some("view")) => {
                    let n = number(2).unwrap_or(0);
                    let head = state
                        .pulls
                        .get(&n)
                        .ok_or_else(|| Self::other(args, "Could not resolve to a PullRequest"))?;
                    let merged = state.merged.contains(&n);
                    Ok(json!({
                        "number": n,
                        "isDraft": !merged,
                        "state": if merged { "MERGED" } else { "OPEN" },
                        "headRefName": head,
                        "isCrossRepository": false,
                        "baseRefName": "main",
                        "headRefOid": SHA,
                        "mergeable": "MERGEABLE",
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

    impl Tracker for Hub {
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use foundry_proto::factory::{
        FactorySettings, FactoryStatus, HostKind, HostWorkspace, MachineHeld, NotHolding, Priority,
        ProjectFactory, RunId, SessionTurn,
    };
    use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
    use foundry_proto::record::{MachineSample, Record, Session, Workspace};
    use foundry_proto::settings::{Limits, Machine, SharedSettings};
    use foundry_proto::state::{SessionState, TerminalState};

    use super::*;
    use crate::clock::FakeClock;
    use crate::factory::github::Hiding;
    use crate::factory::lease::LeaseState;
    use crate::factory::ledger::Ledger;
    use crate::factory::ledger::events::{Cause, CauseStep, Event};
    use crate::factory::ledger::testing::open_store;
    use crate::factory::messages::Message;
    use crate::factory::runs::RunProject;
    use crate::factory::worker::{
        AlwaysHeld, Call, CreateWorkspace, FakeWorker, Guard, HostCall, LeaseLost, Lost, StoreView,
        Target, Worker, WorkerError,
    };
    use crate::sessions::factory::{FactoryStart, SendRefused};
    use crate::sessions::turns::TurnText;
    use crate::store::Store;

    use super::testing::{CONFIG, Hub, LABELED_AT, LOGIN, REPO, SHA};
    const SHA2: &str = "89abcdef0123456789abcdef0123456789abcdef";

    fn me() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x1))
    }

    fn builder_machine() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x2))
    }

    fn project_id() -> ProjectId {
        ProjectId(uuid::Uuid::from_u128(0x7001))
    }

    fn other_project() -> ProjectId {
        ProjectId(uuid::Uuid::from_u128(0x7002))
    }

    // ----- a guard that is lost after a number of checks -----

    /// Holds the lease for `checks` checks, then loses it, and says so to the hub and the
    /// worker, so a change made after it is seen.
    struct HeldFor {
        left: AtomicUsize,
        lost: Arc<AtomicBool>,
    }

    impl Guard for HeldFor {
        fn check(&self) -> Result<u64, LeaseLost> {
            let taken = self
                .left
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                    left.checked_sub(1)
                });
            match taken {
                Ok(_) => Ok(1),
                Err(_) => {
                    self.lost.store(true, Ordering::SeqCst);
                    Err(LeaseLost {
                        reason: "the test's guard ran out of checks".into(),
                    })
                }
            }
        }
    }

    /// What a test runs after an archive call, with the workspace archived.
    type ArchiveHook = Box<dyn Fn(WorkspaceId) + Send + Sync>;

    /// What a test answers for a run's place on its host in the fake worker's stead.
    type PlaceHook = Box<dyn Fn(&RunId) -> Option<crate::factory::worker::HostPlace> + Send + Sync>;

    /// The fake worker, with every call made after the guard first failed recorded as late.
    struct Watched {
        inner: FakeWorker,
        lost: Arc<AtomicBool>,
        late: Mutex<Vec<String>>,
        /// Run after each archive call, with the workspace archived.
        after_archive: Mutex<Option<ArchiveHook>>,
        /// When set, answers [`Worker::host_place`] instead of the fake worker.
        place_from: Mutex<Option<PlaceHook>>,
    }

    impl Watched {
        fn note(&self, what: &str) {
            if self.lost.load(Ordering::SeqCst) {
                self.late.lock().unwrap().push(what.into());
            }
        }
    }

    impl Worker for Watched {
        fn create(&self, m: Target, r: CreateWorkspace) -> Result<WorkspaceId, WorkerError> {
            self.note("create");
            self.inner.create(m, r)
        }
        fn start_session(
            &self,
            w: WorkspaceId,
            s: FactoryStart,
            f: Message,
        ) -> Result<SessionId, WorkerError> {
            self.note("start_session");
            self.inner.start_session(w, s, f)
        }
        fn send(&self, s: SessionId, m: Message, o: Option<u64>) -> Result<u64, SendRefused> {
            self.note("send");
            self.inner.send(s, m, o)
        }
        fn turn(&self, s: SessionId, n: u64) -> Result<TurnText, WorkerError> {
            self.inner.turn(s, n)
        }
        fn tail(&self, t: TerminalId) -> Result<String, WorkerError> {
            self.inner.tail(t)
        }
        fn end_sessions(&self, w: WorkspaceId) -> Result<(), WorkerError> {
            self.note("end_sessions");
            self.inner.end_sessions(w)
        }
        fn archive(&self, w: WorkspaceId) -> Result<(), WorkerError> {
            self.note("archive");
            let archived = self.inner.archive(w);
            if let Some(hook) = self.after_archive.lock().unwrap().as_ref() {
                hook(w);
            }
            archived
        }
        fn advance(&self, w: WorkspaceId) -> Result<(), WorkerError> {
            self.note("advance");
            self.inner.advance(w)
        }
        fn rest(&self, w: WorkspaceId) -> Result<(), WorkerError> {
            self.note("rest");
            self.inner.rest(w)
        }
        fn wake(&self, w: WorkspaceId) -> Result<(), WorkerError> {
            self.note("wake");
            self.inner.wake(w)
        }
        fn keep(&self, w: WorkspaceId) -> Result<(), WorkerError> {
            self.note("keep");
            self.inner.keep(w)
        }
        fn tidy(&self) {
            self.note("tidy");
            self.inner.tidy();
        }
        fn to_remove(&self) -> Option<Vec<HostWorkspace>> {
            self.inner.to_remove()
        }
        fn room(&self, gate: bool) -> Result<(), String> {
            self.inner.room(gate)
        }
        fn gate_room(&self, run: &RunId, k: u32) -> Result<(), String> {
            self.inner.gate_room(run, k)
        }
        fn host_state(&self) -> Option<crate::factory::worker::HostState> {
            self.inner.host_state()
        }
        fn host_place(&self, run: &RunId) -> Option<crate::factory::worker::HostPlace> {
            match self.place_from.lock().unwrap().as_ref() {
                Some(place) => place(run),
                None => self.inner.host_place(run),
            }
        }
        fn grant(&self, run: &RunId) {
            self.inner.grant(run);
        }
        fn revoke(&self, run: &RunId) {
            self.inner.revoke(run);
        }
        fn ended(&self, run: &RunId) {
            self.inner.ended(run);
        }
    }

    // ----- the rig -----

    struct Rig {
        _dir: tempfile::TempDir,
        store: Arc<Mutex<Store>>,
        ledger: Ledger,
        hub: Arc<Hub>,
        tracker: Hiding,
        worker: Watched,
        view: StoreView,
        guard: Box<dyn Guard>,
        lease: LeaseState,
        clock: Arc<FakeClock>,
        project: RunProject,
        shared: SharedSettings,
        book: Arc<Book>,
        memo: Memo,
        credential: Option<ActingAs>,
        /// Whether the host of a project on one answers this pass; `None` leaves the fleet's
        /// view as it is, which reads every host as not answering.
        host_online: Option<bool>,
    }

    /// The fleet's view with a host that answers, or does not.
    struct HostOnline<'a>(&'a StoreView, bool);

    impl FleetView for HostOnline<'_> {
        fn workspaces_named(&self, p: ProjectId, n: &str) -> Vec<&Record<Workspace>> {
            self.0.workspaces_named(p, n)
        }
        fn archived(&self, w: WorkspaceId) -> bool {
            self.0.archived(w)
        }
        fn session_of(&self, w: WorkspaceId) -> Option<Record<Session>> {
            self.0.session_of(w)
        }
        fn session_state(&self, s: SessionId) -> Option<SessionState> {
            self.0.session_state(s)
        }
        fn terminal(&self, t: TerminalId) -> Option<(TerminalState, Option<i32>)> {
            self.0.terminal(t)
        }
        fn session_turn(&self, s: SessionId) -> Option<&SessionTurn> {
            self.0.session_turn(s)
        }
        fn online(&self, target: Target) -> bool {
            match target {
                Target::Host(_) => self.1,
                Target::Machine(_) => self.0.online(target),
            }
        }
        fn unreachable_for(&self, target: Target) -> Duration {
            self.0.unreachable_for(target)
        }
        fn samples(&self) -> &[Record<MachineSample>] {
            self.0.samples()
        }
        fn held(&self, target: Target) -> Option<&MachineHeld> {
            self.0.held(target)
        }
    }

    fn limits(max_sessions: u32) -> Limits {
        Limits {
            max_sessions,
            max_load_per_core: 1.0,
            min_free_disk: 10_000_000_000,
        }
    }

    fn sample(owner: MachineId, sessions: u32) -> Record<MachineSample> {
        Record {
            owner,
            version: 3,
            deleted: false,
            body: MachineSample {
                load_per_core: 0.1,
                free_memory: 8_000_000_000,
                free_disk: 100_000_000_000,
                sessions,
                update_refused: None,
                version: None,
                update_ready: None,
            },
        }
    }

    /// A fleet of this machine and one builder that holds the login and the skill.
    fn fleet() -> StoreView {
        StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 0))
            .held(
                builder_machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    ..Default::default()
                },
            )
            .build()
    }

    impl Rig {
        fn new() -> Self {
            let (dir, store) = open_store();
            // Stamped by the wall clock, which the time limit reads.
            let ledger = Ledger::new(
                store.clone(),
                me(),
                1,
                crate::factory::ledger::testing::shown(),
            );
            let hub = Hub::new();
            let tracker = Hiding::new(hub.clone(), Arc::new(|text: &str| text.to_string()));
            let lost = hub.lost.clone();
            let mut shared = SharedSettings {
                machines: [(me(), "coordinator"), (builder_machine(), "builder")]
                    .into_iter()
                    .map(|(id, name)| Machine {
                        id,
                        name: name.into(),
                        address: String::new(),
                        key: String::new(),
                    })
                    .collect(),
                limits: [(me(), limits(0)), (builder_machine(), limits(8))]
                    .into_iter()
                    .collect(),
                factory: Some(FactorySettings::default()),
                ..SharedSettings::default()
            };
            shared.project_factory.insert(
                project_id(),
                ProjectFactory {
                    on: true,
                    logins: vec![LOGIN.into()],
                    paused: false,
                    ..Default::default()
                },
            );
            Self {
                _dir: dir,
                store,
                ledger,
                hub,
                tracker,
                worker: Watched {
                    inner: FakeWorker::new(),
                    lost,
                    late: Mutex::new(vec![]),
                    after_archive: Mutex::new(None),
                    place_from: Mutex::new(None),
                },
                view: fleet(),
                guard: Box::new(AlwaysHeld(1)),
                lease: LeaseState::Held { generation: 1 },
                clock: Arc::new(FakeClock::new()),
                project: RunProject {
                    id: project_id(),
                    repo: REPO.into(),
                    login: LOGIN.into(),
                    logins: vec![LOGIN.into()],
                    bot: None,
                    host: None,
                },
                shared,
                book: Arc::new(Book::default()),
                memo: Memo::default(),
                credential: None,
                host_online: None,
            }
        }

        fn fleet_settings(&mut self, change: impl FnOnce(&mut FactorySettings)) {
            change(
                self.shared
                    .factory
                    .get_or_insert_with(FactorySettings::default),
            );
        }

        fn project_settings(&mut self, change: impl FnOnce(&mut ProjectFactory)) {
            change(self.shared.project_factory.get_mut(&project_id()).unwrap());
        }

        fn guard_for(&mut self, checks: usize) {
            self.guard = Box::new(HeldFor {
                left: AtomicUsize::new(checks),
                lost: self.hub.lost.clone(),
            });
        }

        fn pass(&mut self) -> PassReport {
            let hosted = HostOnline(&self.view, self.host_online.unwrap_or(false));
            let view: &dyn FleetView = match self.host_online {
                Some(_) => &hosted,
                None => &self.view,
            };
            let world = World {
                credential: self.credential.clone(),
                project: &self.project,
                lease: &self.lease,
                guard: self.guard.as_ref(),
                tracker: &self.tracker,
                worker: &self.worker,
                view,
                ledger: &self.ledger,
                store: &self.store,
                me: me(),
                shared: &self.shared,
                book: &self.book,
                clock: &*self.clock,
            };
            run(&world, &mut self.memo)
        }

        /// The status this machine wrote for the project.
        fn status(&self) -> FactoryStatus {
            let statuses = self.store.lock().unwrap().statuses(project_id()).unwrap();
            statuses
                .into_iter()
                .find(|(writer, _)| *writer == me())
                .map(|(_, status)| status)
                .expect("a status")
        }

        fn creates(&self) -> Vec<CreateWorkspace> {
            self.worker
                .inner
                .calls()
                .into_iter()
                .filter_map(|call| match call {
                    Call::Create { request, .. } => Some(request),
                    _ => None,
                })
                .collect()
        }

        fn claimed_issues(&self) -> Vec<u64> {
            self.hub
                .writes()
                .iter()
                .filter(|w| w.contains("foundry:claim"))
                .filter_map(|w| w.split_whitespace().nth(2).and_then(|n| n.parse().ok()))
                .collect()
        }

        /// A run of `issue` in the ledger: claimed on the builder and approved, in `state`.
        fn run_in(&self, issue: u64, attempt: u32, state: State) -> RunId {
            let run = RunId::new(REPO, issue, attempt).unwrap();
            let cause = Cause::new(CauseStep::Start, "test");
            self.ledger
                .write(
                    &run,
                    &Event::StepChanged {
                        step: format!("approved {LABELED_AT}"),
                    },
                    &cause,
                )
                .unwrap();
            self.ledger
                .write(
                    &run,
                    &Event::Claimed {
                        machine: builder_machine().to_string(),
                        github_user: LOGIN.into(),
                    },
                    &cause,
                )
                .unwrap();
            if state != State::Ready {
                self.ledger
                    .write(
                        &run,
                        &Event::StateChanged {
                            from: State::Ready,
                            to: State::Triage,
                        },
                        &cause,
                    )
                    .unwrap();
            }
            if !matches!(state, State::Ready | State::Triage) {
                self.ledger
                    .write(
                        &run,
                        &Event::StateChanged {
                            from: State::Triage,
                            to: state,
                        },
                        &cause,
                    )
                    .unwrap();
            }
            run
        }
    }

    fn waiting_reason(report: &PassReport, issue: u64) -> Option<String> {
        report
            .waiting
            .iter()
            .find(|w| w.issue == issue)
            .map(|w| w.reason.clone())
    }

    // ----- the acceptance cases of the plan -----

    mod the_lease {
        use super::*;

        #[test]
        fn a_project_with_no_token_writes_no_token_and_touches_nothing_on_github() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.lease = LeaseState::NoToken;
            rig.guard = Box::new(Lost);
            let report = rig.pass();
            assert!(rig.hub.calls().is_empty(), "{:?}", rig.hub.calls());
            assert!(rig.worker.inner.calls().is_empty());
            let status = rig.status();
            assert!(!status.holds);
            assert_eq!(
                status.not_holding,
                Some(NotHolding::NoToken {
                    login: LOGIN.into()
                })
            );
            assert_eq!(report.generation, None);
        }

        #[test]
        fn a_project_whose_lease_another_machine_holds_writes_who_holds_it_and_claims_nothing() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.lease = LeaseState::HeldBy {
                machine: builder_machine(),
                generation: 4,
            };
            rig.guard = Box::new(Lost);
            rig.pass();
            assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
            let status = rig.status();
            assert!(!status.holds);
            assert_eq!(
                status.not_holding,
                Some(NotHolding::HeldBy {
                    machine: builder_machine(),
                    generation: 4
                })
            );
        }

        #[test]
        fn a_pass_that_holds_the_lease_carries_on_what_its_host_owes_once_and_one_that_does_not_never()
         {
            let tidies = |rig: &Rig| {
                rig.worker
                    .inner
                    .host_calls()
                    .iter()
                    .filter(|(_, call)| *call == HostCall::Tidy)
                    .count()
            };
            let mut rig = Rig::new();
            rig.pass();
            assert_eq!(tidies(&rig), 1);
            rig.pass();
            assert_eq!(tidies(&rig), 2);
            // Whatever the config says: one that cannot be read.
            rig.hub.fail("git/ref/heads/main", 1);
            rig.pass();
            assert_eq!(tidies(&rig), 3);
            rig.lease = LeaseState::Unknown { reason: "x" };
            rig.guard = Box::new(Lost);
            rig.pass();
            assert_eq!(tidies(&rig), 3);
            // And one that does not load.
            let mut rig = Rig::new();
            rig.hub.lock().config = format!("{CONFIG}  autonomy: nonsense\n");
            rig.pass();
            assert!(rig.status().idle.is_some());
            assert_eq!(tidies(&rig), 1);
        }

        #[test]
        fn the_status_lists_the_workspaces_its_host_still_has_to_remove() {
            let mut rig = Rig::new();
            rig.pass();
            assert!(rig.status().to_remove.is_empty());
            let left = HostWorkspace {
                kind: HostKind::Vims,
                run: RunId::new(REPO, 4, 1).unwrap(),
                name: "fac/4-1".into(),
                waits_on: Some(
                    "Vims cannot be reached, so the workspace may still be running".into(),
                ),
            };
            // Read from the worker when the status is written, after the pass has acted.
            rig.worker.inner.on_to_remove(Some(vec![left.clone()]));
            rig.pass();
            assert_eq!(rig.status().to_remove, vec![left.clone()]);
            // A pass that fails lists what its worker's records hold now: here the workspace
            // went during the failing pass.
            rig.worker.inner.on_to_remove(Some(Vec::new()));
            rig.hub.fail("git/ref/heads/main", 1);
            rig.pass();
            assert!(rig.status().holds);
            assert!(rig.status().to_remove.is_empty());
            // One whose worker read no records repeats the last good pass's list.
            rig.worker.inner.on_to_remove(Some(vec![left.clone()]));
            rig.pass();
            rig.worker.inner.on_to_remove(None);
            rig.hub.fail("git/ref/heads/main", 1);
            rig.pass();
            assert_eq!(rig.status().to_remove, vec![left.clone()]);
            // A pass that fails with no good pass before it still lists what the records hold.
            let mut rig = Rig::new();
            rig.worker.inner.on_to_remove(Some(vec![left.clone()]));
            rig.hub.fail("git/ref/heads/main", 1);
            rig.pass();
            assert!(rig.status().holds);
            assert_eq!(rig.status().to_remove, vec![left.clone()]);
            // And a pass whose config does not load.
            let mut rig = Rig::new();
            rig.worker.inner.on_to_remove(Some(vec![left.clone()]));
            rig.hub.lock().config = format!("{CONFIG}  autonomy: nonsense\n");
            rig.pass();
            assert!(rig.status().idle.is_some());
            assert_eq!(rig.status().to_remove, vec![left]);
            // A status that does not hold the lease lists none.
            rig.lease = LeaseState::Unknown { reason: "x" };
            rig.guard = Box::new(Lost);
            rig.pass();
            assert!(rig.status().to_remove.is_empty());
        }

        #[test]
        fn every_status_a_pass_writes_names_the_credential_it_acted_with() {
            let app = ActingAs::App {
                slug: "original-solutions-foundry".into(),
            };
            let login = ActingAs::Login {
                login: LOGIN.into(),
            };
            let mut rig = Rig::new();
            rig.pass();
            assert_eq!(rig.status().credential, None);
            for credential in [app, login] {
                rig.credential = Some(credential.clone());
                rig.pass();
                assert_eq!(rig.status().credential, Some(credential.clone()));
                // The status of a pass that is not holding says it too.
                rig.lease = LeaseState::Unknown { reason: "x" };
                rig.guard = Box::new(Lost);
                rig.pass();
                assert_eq!(rig.status().credential, Some(credential));
                rig.lease = LeaseState::Held { generation: 1 };
                rig.guard = Box::new(AlwaysHeld(1));
            }
        }

        #[test]
        fn a_lease_with_no_known_holder_is_not_holding_with_the_reason_as_idle() {
            let mut rig = Rig::new();
            rig.lease = LeaseState::Unknown {
                reason: "the lease ref could not be read",
            };
            rig.guard = Box::new(Lost);
            rig.pass();
            let status = rig.status();
            assert!(!status.holds);
            assert_eq!(status.not_holding, None);
            assert_eq!(
                status.idle.as_deref(),
                Some("the lease ref could not be read")
            );
        }

        #[test]
        fn a_guard_that_fails_in_the_middle_of_a_pass_stops_every_further_change() {
            // Every cut point, from the first check to past the last: no change on GitHub or of
            // a worker is made once the guard has failed, and the pass says the lease was lost.
            let orphaned = |rig: &mut Rig| {
                // A finished run whose workspace a machine heard from again still holds.
                let run = rig.run_in(4, 1, State::Building);
                rig.ledger
                    .write(
                        &run,
                        &Event::Finished {
                            outcome: crate::factory::ledger::events::Outcome::PrOpen,
                            total_ms: 0,
                            gate_attempts: 0,
                            review_cycles: None,
                            pr_url: None,
                            pr_end: None,
                        },
                        &Cause::new(CauseStep::Start, "test"),
                    )
                    .unwrap();
                rig.view = StoreView::builder()
                    .online(me())
                    .online(builder_machine())
                    .sample(sample(builder_machine(), 0))
                    .held(
                        builder_machine(),
                        MachineHeld {
                            logins: vec![LOGIN.into()],
                            skill: true,
                            ..Default::default()
                        },
                    )
                    .workspace(Record {
                        owner: builder_machine(),
                        version: 1,
                        deleted: false,
                        body: Workspace {
                            id: WorkspaceId(uuid::Uuid::from_u128(0x44)),
                            project: project_id(),
                            name: "fac/4-1".into(),
                            branch: "fac/4-1".into(),
                            base: "main".into(),
                            setup: None,
                        },
                    })
                    .build();
            };
            let mut whole = Rig::new();
            for n in [5, 6, 7] {
                whole.hub.ready(n);
            }
            orphaned(&mut whole);
            whole.pass();
            assert!(
                whole
                    .worker
                    .inner
                    .calls()
                    .iter()
                    .any(|call| matches!(call, Call::Archive { .. })),
                "the whole pass archives the orphan"
            );
            let writes = whole.hub.writes().len();
            assert!(writes > 0);
            for checks in 0..=writes + 20 {
                let mut rig = Rig::new();
                for n in [5, 6, 7] {
                    rig.hub.ready(n);
                }
                orphaned(&mut rig);
                rig.guard_for(checks);
                let report = rig.pass();
                assert!(
                    rig.hub.late_writes().is_empty(),
                    "after {checks} checks: {:?}",
                    rig.hub.late_writes()
                );
                assert!(
                    rig.worker.late.lock().unwrap().is_empty(),
                    "after {checks} checks: {:?}",
                    rig.worker.late.lock().unwrap()
                );
                if rig.hub.lost.load(Ordering::SeqCst) {
                    // Lost at the pass's own check of the lease, or in the middle of it.
                    assert!(
                        report.lease_lost || report.generation.is_none(),
                        "after {checks} checks"
                    );
                    assert!(!rig.status().holds, "after {checks} checks");
                }
            }
        }
    }

    // ----- claiming new issues -----

    mod claiming_new_issues {
        use super::*;

        #[test]
        fn a_claims_status_comment_names_the_machine_by_the_shared_settings_name() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5]);
            let writes = rig.hub.writes();
            assert!(
                writes.iter().any(|w| w.contains("- Machine: builder")),
                "{writes:?}"
            );
        }

        #[test]
        fn ready_issues_are_claimed_oldest_first() {
            let mut rig = Rig::new();
            for n in [9, 5, 7] {
                rig.hub.ready(n);
            }
            let report = rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5, 7, 9]);
            assert_eq!(
                report.claimed,
                [5, 7, 9]
                    .iter()
                    .map(|n| RunId::new(REPO, *n, 1).unwrap())
                    .collect::<Vec<_>>()
            );
            for n in [5, 7, 9] {
                assert!(rig.hub.labels(n).contains(&"factory:triage".to_string()));
            }
        }

        #[test]
        fn no_more_issues_are_claimed_than_max_concurrent_runs_allows() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 2);
            for n in [5, 6, 7] {
                rig.hub.ready(n);
            }
            let report = rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5, 6]);
            assert_eq!(waiting_reason(&report, 7).as_deref(), Some(NO_SLOT));
        }

        #[test]
        fn runs_that_are_already_active_use_up_the_slots() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 2);
            rig.hub.issue(3, &["factory:building"]);
            rig.run_in(3, 1, State::Building);
            for n in [5, 6] {
                rig.hub.ready(n);
            }
            rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5]);
        }

        #[test]
        fn a_run_in_any_watched_repo_uses_a_slot() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            let other = rig.book.ticket(other_project());
            assert!(rig.book.begin(
                other,
                Held {
                    runs: 1,
                    gates: 0,
                    ..Held::default()
                },
            ));
            rig.hub.ready(5);
            let report = rig.pass();
            assert!(rig.claimed_issues().is_empty());
            assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
        }

        #[test]
        fn an_issue_that_was_not_claimed_does_not_use_a_slot() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            rig.hub.ready(5);
            rig.hub
                .edit(5, |issue| issue.assignees = vec!["someone".into()]);
            rig.hub.ready(6);
            let report = rig.pass();
            assert_eq!(rig.claimed_issues(), vec![6]);
            assert!(
                waiting_reason(&report, 5).is_some_and(|r| r.contains("already assigned")),
                "{report:?}"
            );
        }

        #[test]
        fn a_claimed_issue_gets_a_line_naming_its_run() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            let report = rig.pass();
            let run = RunId::new(REPO, 5, 1).unwrap();
            assert!(
                report
                    .runs
                    .iter()
                    .any(|(r, said)| *r == run && said.contains("claimed")),
                "{report:?}"
            );
        }

        #[test]
        fn a_claim_refused_for_no_room_says_it_waits_counts_no_error_and_claims_nothing_more_from_that_repo()
         {
            let mut rig = Rig::new();
            rig.view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), 8))
                .held(
                    builder_machine(),
                    MachineHeld {
                        logins: vec![LOGIN.into()],
                        skill: true,
                        ..Default::default()
                    },
                )
                .build();
            for n in [5, 6] {
                rig.hub.ready(n);
            }
            let report = rig.pass();
            assert!(rig.claimed_issues().is_empty());
            assert!(
                rig.hub
                    .writes()
                    .iter()
                    .all(|w| !w.contains("foundry:claim"))
            );
            assert_eq!(report.failed, None);
            for n in [5, 6] {
                assert!(
                    waiting_reason(&report, n).is_some_and(|r| r.contains("no machine")),
                    "{report:?}"
                );
            }
        }

        #[test]
        fn a_repo_whose_ready_issues_cannot_be_listed_is_an_error_and_the_others_go_on() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.hub.fail("factory:ready", 1);
            let report = rig.pass();
            assert!(report.failed.is_some());
            assert!(rig.claimed_issues().is_empty());
            // The next pass of the project goes on.
            let report = rig.pass();
            assert_eq!(report.failed, None);
            assert_eq!(rig.claimed_issues(), vec![5]);
        }

        #[test]
        fn a_repo_whose_config_cannot_be_loaded_is_reported_and_skipped_while_others_go_on() {
            let mut rig = Rig::new();
            rig.hub.lock().config = "factory: [not, a, map]\n".into();
            rig.hub.ready(5);
            let report = rig.pass();
            assert!(rig.claimed_issues().is_empty());
            assert!(rig.hub.writes().is_empty());
            assert_eq!(report.failed, None);
            let status = rig.status();
            assert!(status.holds);
            assert!(
                status
                    .idle
                    .as_deref()
                    .is_some_and(|i| i.contains(".dw/config.yml")),
                "{status:?}"
            );
        }
    }

    mod a_repo_whose_config_is_read {
        use super::*;

        #[test]
        fn the_config_is_read_again_only_when_the_default_branch_moved() {
            let mut rig = Rig::new();
            let reads = |rig: &Rig| {
                rig.hub
                    .calls()
                    .iter()
                    .filter(|args| args.iter().any(|a| a.contains("contents/.dw/config.yml")))
                    .count()
            };
            rig.pass();
            rig.pass();
            assert_eq!(reads(&rig), 1);
            rig.hub.lock().head = SHA2.into();
            rig.pass();
            assert_eq!(reads(&rig), 2);
        }

        #[test]
        fn three_stale_passes_in_a_row_raise_the_item_and_the_next_good_load_clears_it() {
            let mut rig = Rig::new();
            rig.pass();
            assert_eq!(rig.status().idle, None);
            rig.hub.fail("git/ref/heads/main", 3);
            rig.pass();
            rig.pass();
            assert_eq!(rig.status().idle, None, "two failed passes raise nothing");
            rig.pass();
            assert!(rig.status().holds);
            assert!(
                rig.status().idle.is_some(),
                "the third failed pass sets idle"
            );
            rig.pass();
            assert_eq!(rig.status().idle, None);
        }

        #[test]
        fn a_repo_that_sets_factory_owner_is_claimed_from_and_the_status_says_it_is_ignored() {
            let mut rig = Rig::new();
            rig.hub.lock().config = format!("{CONFIG}  owner: another-machine\n");
            rig.hub.ready(5);
            rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5]);
            assert!(rig.status().owner_ignored);
        }
    }

    mod a_ready_issue_whose_older_run_is_gating {
        use super::*;

        #[test]
        fn is_not_claimed_again_says_gate_running_and_is_neither_blocked_nor_held_back() {
            let mut rig = Rig::new();
            let run = rig.run_in(5, 1, State::Building);
            rig.ledger
                .write(
                    &run,
                    &Event::StepChanged {
                        step: format!("gate-requested 1 1 {SHA} {SHA} {}", builder_machine()),
                    },
                    &Cause::new(CauseStep::Gate, "test"),
                )
                .unwrap();
            rig.hub.ready(5);
            let report = rig.pass();
            assert!(rig.claimed_issues().is_empty());
            assert_eq!(waiting_reason(&report, 5).as_deref(), Some(GATE_RUNNING));
            assert!(
                !rig.hub
                    .calls()
                    .iter()
                    .any(|args| args.iter().any(|a| a.contains("5/dependencies")))
            );
        }
    }

    mod claims_that_have_no_run_in_the_ledger {
        use super::*;

        #[test]
        fn a_triage_issue_of_ours_with_no_run_is_resumed_and_is_not_a_new_claim() {
            let mut rig = Rig::new();
            let run = RunId::new(REPO, 5, 1).unwrap();
            rig.hub.issue(5, &["factory:triage"]);
            rig.hub
                .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                5,
                LOGIN,
                &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
            );
            let report = rig.pass();
            assert!(rig.claimed_issues().is_empty());
            assert!(report.claimed.is_empty());
            assert!(report.foreign.is_empty());
            // The takeover recorded the claim and the build workspace was asked of its machine.
            assert!(!rig.ledger.read(&run).unwrap().is_empty());
            assert_eq!(
                rig.creates()
                    .iter()
                    .map(|c| c.name.clone())
                    .collect::<Vec<_>>(),
                vec!["fac/5-1".to_string()]
            );
        }

        #[test]
        fn a_run_named_by_a_workspace_and_no_event_is_carried_on_by_its_claim() {
            let mut rig = Rig::new();
            let run = RunId::new(REPO, 5, 1).unwrap();
            rig.hub.issue(5, &["factory:triage"]);
            rig.hub
                .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                5,
                LOGIN,
                &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
            );
            // The claim's build workspace, with its setup terminal, is on the machine the comment
            // names: a record with no setup would have the create asked again.
            rig.view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .workspace(Record {
                    owner: builder_machine(),
                    version: 1,
                    deleted: false,
                    body: Workspace {
                        id: WorkspaceId(uuid::Uuid::from_u128(0x77)),
                        project: project_id(),
                        name: "fac/5-1".into(),
                        branch: "fac/5-1".into(),
                        base: "main".into(),
                        setup: Some(TerminalId(uuid::Uuid::from_u128(0x78))),
                    },
                })
                .build();
            rig.pass();
            assert!(!rig.ledger.read(&run).unwrap().is_empty());
            assert!(
                rig.creates().iter().all(|c| c.name != "fac/5-1"),
                "no second workspace: {:?}",
                rig.creates()
            );
        }
    }

    mod two_factories_at_once {
        use super::*;

        #[test]
        fn a_foreign_claim_is_listed_and_its_issue_untouched() {
            let mut rig = Rig::new();
            rig.hub.issue(4, &["factory:building"]);
            rig.hub
                .edit(4, |issue| issue.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                4,
                LOGIN,
                "Claimed by machine vps.\n\n<!-- softfac:claim vps -->",
            );
            let report = rig.pass();
            assert_eq!(
                report.foreign,
                vec![ForeignClaim {
                    issue: 4,
                    title: "Issue 4".into(),
                    state: "building".into(),
                }]
            );
            assert_eq!(rig.status().foreign, report.foreign);
            assert!(
                rig.hub
                    .writes()
                    .iter()
                    .all(|w| !w.contains(" 4 ") && !w.contains("/4/")),
                "{:?}",
                rig.hub.writes()
            );
            assert!(rig.creates().is_empty());
        }

        /// The login's newest claim comment on issue 5 is a Foundry claim, of a run of issue 9
        /// or of another repo (copied, or edited by hand): it is a foreign claim. No run is
        /// carried on from it.
        #[test]
        fn a_foundry_claim_naming_another_issue_or_repo_is_foreign() {
            for named in [
                RunId::new(REPO, 9, 1).unwrap(),
                RunId::new("rawphp/elsewhere", 5, 1).unwrap(),
            ] {
                let mut rig = Rig::new();
                rig.hub.issue(5, &["factory:triage"]);
                rig.hub
                    .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
                rig.hub.comment_as(
                    5,
                    LOGIN,
                    &crate::factory::github::claim_comment(
                        &named,
                        &Target::Machine(builder_machine()),
                    ),
                );
                let report = rig.pass();
                assert_eq!(report.failed, None, "{named}: {report:?}");
                assert_eq!(
                    report.foreign.iter().map(|c| c.issue).collect::<Vec<_>>(),
                    vec![5],
                    "{named}"
                );
                assert!(rig.ledger.read(&named).unwrap().is_empty(), "{named}");
                assert!(
                    rig.ledger
                        .read(&RunId::new(REPO, 5, 1).unwrap())
                        .unwrap()
                        .is_empty(),
                    "{named}"
                );
                assert!(rig.creates().is_empty(), "{named}: {:?}", rig.creates());
                assert!(
                    rig.hub.writes().iter().all(|w| !w.contains(" 5 ")),
                    "{named}: {:?}",
                    rig.hub.writes()
                );
            }
        }

        /// The login's newest claim comment is Foundry's claim of this issue's run at a host,
        /// which this build makes no workspace on: it is a foreign claim, as it was before a
        /// claim could name a host. No run is carried on from it.
        #[test]
        fn a_foundry_claim_at_a_host_is_foreign() {
            let mut rig = Rig::new();
            let run = RunId::new(REPO, 5, 1).unwrap();
            rig.hub.issue(5, &["factory:triage"]);
            rig.hub
                .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                5,
                LOGIN,
                &crate::factory::github::claim_comment(
                    &run,
                    &Target::Host(foundry_proto::factory::HostKind::Vims),
                ),
            );
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(
                report.foreign,
                vec![ForeignClaim {
                    issue: 5,
                    title: "Issue 5".into(),
                    state: "triage".into(),
                }]
            );
            assert!(rig.ledger.read(&run).unwrap().is_empty());
            assert!(rig.creates().is_empty(), "{:?}", rig.creates());
            assert!(
                rig.hub.writes().iter().all(|w| !w.contains(" 5 ")),
                "{:?}",
                rig.hub.writes()
            );
        }

        /// On a project that is on Vims, Foundry's claim at the host is the project's own: no
        /// foreign claim is reported, and the run is carried on from it.
        #[test]
        fn a_foundry_claim_at_the_projects_own_host_is_not_foreign() {
            let mut rig = Rig::new();
            rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
            let run = RunId::new(REPO, 5, 1).unwrap();
            rig.hub.issue(5, &["factory:triage"]);
            rig.hub
                .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                5,
                LOGIN,
                &crate::factory::github::claim_comment(
                    &run,
                    &Target::Host(foundry_proto::factory::HostKind::Vims),
                ),
            );
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(report.foreign, vec![], "{report:?}");
        }

        /// On a project now on Vims, its own claim at a fleet machine is a fleet run from
        /// before Vims was turned on (#555 refuses the turn-on while one has not ended). It is
        /// the project's own, not foreign, and its workspace is asked of that machine.
        #[test]
        fn a_vims_projects_own_claim_at_a_machine_is_its_own_and_carried_on_there() {
            let mut rig = Rig::new();
            rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
            rig.host_online = Some(true);
            let run = RunId::new(REPO, 5, 1).unwrap();
            rig.hub.issue(5, &["factory:triage"]);
            rig.hub
                .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                5,
                LOGIN,
                &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
            );
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(report.foreign, vec![], "{report:?}");
            let targets: Vec<Target> = rig
                .worker
                .inner
                .calls()
                .into_iter()
                .filter_map(|call| match call {
                    Call::Create { target, .. } => Some(target),
                    _ => None,
                })
                .collect();
            assert_eq!(
                targets,
                vec![Target::Machine(builder_machine())],
                "{report:?}"
            );
        }

        /// A claim at another kind of host than the project's own is still another factory's.
        #[test]
        fn a_fleet_project_still_reads_a_claim_at_a_host_as_foreign() {
            let mut rig = Rig::new();
            assert_eq!(rig.project.host, None);
            let run = RunId::new(REPO, 5, 1).unwrap();
            rig.hub.issue(5, &["factory:triage"]);
            rig.hub
                .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                5,
                LOGIN,
                &crate::factory::github::claim_comment(
                    &run,
                    &Target::Host(foundry_proto::factory::HostKind::Vims),
                ),
            );
            let report = rig.pass();
            assert_eq!(report.foreign.len(), 1, "{report:?}");
        }

        /// A project on Vims claims at its host, and placement is asked of no machine: a
        /// machine of the fleet is online and would be placed on if it were asked, and the claim
        /// names `vims` and no machine.
        #[test]
        fn a_vims_project_claims_at_its_host_with_no_placement() {
            let mut rig = Rig::new();
            rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
            rig.host_online = Some(true);
            rig.hub.ready(5);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(rig.claimed_issues(), vec![5], "{:?}", rig.hub.writes());
            assert_eq!(report.claimed.len(), 1);
            let claim: Vec<String> = rig
                .hub
                .writes()
                .into_iter()
                .filter(|w| w.contains("foundry:claim"))
                .collect();
            assert!(claim.iter().all(|w| w.contains(" vims -->")), "{claim:?}");
            let machine = builder_machine().to_string();
            assert!(
                rig.hub.writes().iter().all(|w| !w.contains(&machine)),
                "{:?}",
                rig.hub.writes()
            );
        }

        /// A project on a host claims nothing while the host does not answer, and each ready
        /// issue says so.
        #[test]
        fn a_vims_project_claims_nothing_while_vims_does_not_answer() {
            let mut rig = Rig::new();
            rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
            rig.host_online = Some(false);
            rig.hub.ready(5);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(rig.claimed_issues().is_empty());
            let reason = waiting_reason(&report, 5).expect("a reason");
            assert!(reason.contains("does not answer"), "{reason}");
        }

        /// A project on a host is paused by its own host setting, as a fleet project is by its
        /// factory setting.
        #[test]
        fn a_paused_vims_project_claims_nothing_and_says_why() {
            use foundry_proto::factory::{HostOptions, ProjectHost, VimsOptions};
            let mut rig = Rig::new();
            rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
            rig.host_online = Some(true);
            rig.shared.project_host.insert(
                project_id(),
                ProjectHost {
                    on: true,
                    paused: true,
                    login: LOGIN.into(),
                    options: HostOptions::Vims(VimsOptions::default()),
                },
            );
            rig.hub.ready(5);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(rig.claimed_issues().is_empty());
            assert_eq!(
                waiting_reason(&report, 5).as_deref(),
                Some("claims are paused for this project")
            );
        }

        /// A fleet project with no machine to place on claims nothing, as before.
        #[test]
        fn a_fleet_project_with_no_machine_still_claims_nothing() {
            let mut rig = Rig::new();
            rig.view = StoreView::default();
            rig.hub.ready(5);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(rig.claimed_issues().is_empty());
        }

        /// The project's GitHub App bot posts claim comments as the factory's login did: the
        /// pass finds a claim of ours in one, and a claim of another factory's in another.
        /// With no App held for the owner they are another login's comments, no claim at all.
        #[test]
        fn a_claim_comment_the_projects_app_bot_posted_is_found_as_the_logins_own() {
            const BOT: &str = "original-solutions-foundry[bot]";
            let run = RunId::new(REPO, 5, 1).unwrap();
            let claim = |rig: &Rig| {
                rig.hub.issue(5, &["factory:triage"]);
                rig.hub.issue(4, &["factory:building"]);
                for number in [4, 5] {
                    rig.hub
                        .edit(number, |issue| issue.assignees = vec![LOGIN.into()]);
                }
                rig.hub.comment_as(
                    5,
                    BOT,
                    &crate::factory::github::claim_comment(
                        &run,
                        &Target::Machine(builder_machine()),
                    ),
                );
                rig.hub.comment_as(
                    4,
                    BOT,
                    "Claimed by machine vps.\n\n<!-- softfac:claim vps -->",
                );
            };
            let mut rig = Rig::new();
            rig.project.bot = Some(BOT.into());
            claim(&rig);
            let report = rig.pass();
            assert_eq!(
                report.foreign.iter().map(|f| f.issue).collect::<Vec<_>>(),
                vec![4]
            );
            assert!(!rig.ledger.read(&run).unwrap().is_empty());

            let mut rig = Rig::new();
            claim(&rig);
            let report = rig.pass();
            assert!(report.foreign.is_empty(), "{:?}", report.foreign);
            assert!(rig.ledger.read(&run).unwrap().is_empty());
        }

        #[test]
        fn a_claim_marker_in_another_logins_comment_is_no_claim_of_ours() {
            let mut rig = Rig::new();
            let run = RunId::new(REPO, 4, 1).unwrap();
            rig.hub.issue(4, &["factory:triage"]);
            rig.hub.comment_as(
                4,
                "mallory",
                &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
            );
            let report = rig.pass();
            // No claim of the login is on the issue, so it is neither ours nor foreign.
            assert!(report.foreign.is_empty());
            assert!(rig.ledger.read(&run).unwrap().is_empty());
            assert!(rig.creates().is_empty());
        }
    }

    mod blockers_kept_between_passes {
        use super::*;
        use crate::factory::runs::testing::any_issue_views;

        const DEPENDS_ON_2: &str = "Do it.\n\n## Depends on\n\n#2\n";

        /// The calls that read issue 5's blockers: its dependency links, and the state of the
        /// issue its Depends on names.
        fn blocker_reads(rig: &Rig) -> usize {
            rig.hub
                .calls()
                .iter()
                .filter(|args| {
                    args.iter().any(|a| {
                        a.contains("issues/5/dependencies")
                            || *a == format!("repos/{REPO}/issues/2")
                    })
                })
                .count()
        }

        /// Issue 5 ready, its Depends on naming the open issue 2.
        fn rig_waiting_on_its_text() -> Rig {
            let rig = Rig::new();
            rig.hub.ready(5);
            rig.hub.issue(2, &[]);
            rig.hub.edit(5, |i| i.body = DEPENDS_ON_2.into());
            rig
        }

        #[test]
        fn an_issue_whose_depends_on_names_an_open_issue_waits_with_its_body_from_the_snapshot() {
            let mut rig = rig_waiting_on_its_text();
            let report = rig.pass();
            assert!(
                waiting_reason(&report, 5).is_some_and(|r| r.contains("Depends on")),
                "{report:?}"
            );
            assert_eq!(
                any_issue_views(&rig.hub.calls()),
                0,
                "{:?}",
                rig.hub.calls()
            );
            assert!(rig.claimed_issues().is_empty());
        }

        #[test]
        fn its_blockers_are_read_again_only_after_five_minutes_or_when_it_changes() {
            let mut rig = rig_waiting_on_its_text();
            rig.pass();
            let first = blocker_reads(&rig);
            assert_eq!(first, 2, "{:?}", rig.hub.calls());

            // Ten passes inside five minutes of the read, the issue unchanged.
            for _ in 0..10 {
                rig.clock.advance(Duration::from_secs(29));
                let report = rig.pass();
                assert!(
                    waiting_reason(&report, 5).is_some_and(|r| r.contains("Depends on")),
                    "{report:?}"
                );
            }
            assert_eq!(blocker_reads(&rig), first);

            // 301 seconds after the read.
            rig.clock.advance(Duration::from_secs(301 - 290));
            rig.pass();
            assert_eq!(blocker_reads(&rig), 2 * first);

            // The issue changed: the next snapshot shows it, and the blockers are read again.
            rig.hub
                .edit(5, |i| i.updated_at = "2026-10-04T10:30:00Z".into());
            rig.clock.advance(SNAPSHOT_EVERY);
            let report = rig.pass();
            assert_eq!(blocker_reads(&rig), 3 * first);
            assert!(waiting_reason(&report, 5).is_some_and(|r| r.contains("Depends on")));
            assert_eq!(any_issue_views(&rig.hub.calls()), 0);
        }

        /// Issue 5 waits on #2, then #2 closes and `move_on` lets the kept verdict lapse: the next
        /// pass reads again, finds nothing open, claims 5 and keeps no verdict for it.
        fn a_lapsed_verdict_releases_it_once_its_blocker_closes(move_on: impl FnOnce(&mut Rig)) {
            let mut rig = rig_waiting_on_its_text();
            let report = rig.pass();
            assert!(waiting_reason(&report, 5).is_some_and(|r| r.contains("Depends on")));

            rig.hub.edit(2, |i| i.closed = true);
            move_on(&mut rig);
            let report = rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
            assert_eq!(waiting_reason(&report, 5), None, "{report:?}");
            assert!(
                !rig.memo.blockers.contains_key(&5),
                "{:?}",
                rig.memo.blockers
            );
        }

        #[test]
        fn a_blocked_issue_is_claimed_once_its_blocker_closes_and_five_minutes_pass() {
            a_lapsed_verdict_releases_it_once_its_blocker_closes(|rig| {
                rig.clock.advance(Duration::from_secs(301));
            });
        }

        #[test]
        fn a_blocked_issue_is_claimed_once_its_blocker_closes_and_it_changes() {
            a_lapsed_verdict_releases_it_once_its_blocker_closes(|rig| {
                rig.hub
                    .edit(5, |i| i.updated_at = "2026-10-04T10:30:00Z".into());
                rig.clock.advance(SNAPSHOT_EVERY);
            });
        }

        #[test]
        fn an_issue_read_clear_is_read_again_live_before_the_claim() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.hub.issue(2, &[]);
            // Nothing blocks it, but no machine can take it: it is read clear, keeps no verdict
            // and is not claimed.
            rig.view = StoreView::builder().online(me()).build();
            let report = rig.pass();
            assert!(
                waiting_reason(&report, 5).is_some_and(|r| r.contains("no machine")),
                "{report:?}"
            );
            assert!(!rig.memo.blockers.contains_key(&5));

            // A link blocks it now, and its `updatedAt` has not moved.
            rig.hub.edit(5, |i| i.linked = vec![2]);
            rig.view = fleet();
            rig.clock.advance(Duration::from_secs(30));
            let report = rig.pass();
            assert!(rig.claimed_issues().is_empty());
            assert_eq!(waiting_reason(&report, 5).as_deref(), Some("blocked by #2"));

            // The live read kept what it found: the next pass shows it without a read.
            let reads = blocker_reads(&rig);
            rig.clock.advance(Duration::from_secs(30));
            let report = rig.pass();
            assert_eq!(blocker_reads(&rig), reads);
            assert_eq!(waiting_reason(&report, 5).as_deref(), Some("blocked by #2"));
        }

        #[test]
        fn with_no_slot_free_no_blocker_is_read() {
            let mut rig = rig_waiting_on_its_text();
            rig.fleet_settings(|f| f.max_runs = 0);
            for _ in 0..3 {
                let report = rig.pass();
                assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
                rig.clock.advance(Duration::from_secs(301));
            }
            assert_eq!(blocker_reads(&rig), 0);
        }

        #[test]
        fn an_issue_that_leaves_the_ready_list_loses_its_kept_verdict() {
            let mut rig = rig_waiting_on_its_text();
            rig.pass();
            assert!(rig.memo.blockers.contains_key(&5));
            rig.hub
                .edit(5, |i| i.labels = vec!["factory:needs-info".into()]);
            rig.clock.advance(SNAPSHOT_EVERY);
            rig.pass();
            assert!(!rig.memo.blockers.contains_key(&5));
        }
    }

    mod issues_labelled_postponed {
        use super::*;

        #[test]
        fn a_ready_issue_labelled_postponed_is_not_claimed_and_its_blockers_are_not_read() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:ready", "postponed"]);
            let report = rig.pass();
            assert!(rig.claimed_issues().is_empty());
            assert!(waiting_reason(&report, 5).is_some_and(|r| r.contains("postponed")));
            assert!(
                !rig.hub
                    .calls()
                    .iter()
                    .any(|args| args.iter().any(|a| a.contains("dependencies")))
            );
        }

        #[test]
        fn the_label_matches_in_any_case_and_only_as_the_whole_name() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:ready", "Postponed"]);
            rig.hub.issue(6, &["factory:ready", "postponed-later"]);
            rig.pass();
            assert_eq!(rig.claimed_issues(), vec![6]);
        }

        #[test]
        fn a_postponed_issue_takes_no_slot_and_is_not_counted_against_the_limit() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            rig.hub.issue(5, &["factory:ready", "postponed"]);
            rig.hub.ready(6);
            rig.pass();
            assert_eq!(rig.claimed_issues(), vec![6]);
        }
    }

    mod issues_labelled_priority_high {
        use super::*;

        /// Ready issues #5, #7 labelled `label` and #9, with one run slot, the search answering
        /// them newest first.
        fn rig_with_seven_labelled(label: &str) -> Rig {
            let mut rig = Rig::new();
            rig.hub.lock().search_newest_first = true;
            rig.fleet_settings(|f| f.max_runs = 1);
            rig.hub.ready(5);
            rig.hub.issue(7, &["factory:ready", label]);
            rig.hub.ready(9);
            rig
        }

        #[test]
        fn a_high_issue_is_claimed_before_the_older_ready_issues_of_its_project() {
            let mut rig = rig_with_seven_labelled(PRIORITY_HIGH);
            rig.pass();
            assert_eq!(rig.claimed_issues(), vec![7]);
        }

        #[test]
        fn a_blocked_high_issue_waits_with_its_reason_and_the_oldest_other_is_claimed() {
            let mut rig = rig_with_seven_labelled(PRIORITY_HIGH);
            rig.hub.issue(2, &[]);
            rig.hub.edit(7, |issue| issue.linked = vec![2]);
            let report = rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5]);
            assert!(
                waiting_reason(&report, 7).is_some_and(|r| r.contains("#2")),
                "{report:?}"
            );
        }

        #[test]
        fn a_postponed_high_issue_waits_as_postponed_and_the_oldest_other_is_claimed() {
            let mut rig = rig_with_seven_labelled(PRIORITY_HIGH);
            rig.hub.edit(7, |issue| issue.labels.push(POSTPONED.into()));
            let report = rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5]);
            assert!(waiting_reason(&report, 7).is_some_and(|r| r.contains("postponed")));
        }

        #[test]
        fn a_high_issue_whose_older_run_is_gating_waits_for_it_and_the_oldest_other_is_claimed() {
            let mut rig = rig_with_seven_labelled(PRIORITY_HIGH);
            // The gating run holds a slot of its own: one more is left for the claim.
            rig.fleet_settings(|f| f.max_runs = 2);
            let run = rig.run_in(7, 1, State::Building);
            rig.ledger
                .write(
                    &run,
                    &Event::StepChanged {
                        step: format!("gate-requested 1 1 {SHA} {SHA} {}", builder_machine()),
                    },
                    &Cause::new(CauseStep::Gate, "test"),
                )
                .unwrap();
            let report = rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5]);
            assert_eq!(waiting_reason(&report, 7).as_deref(), Some(GATE_RUNNING));
        }

        #[test]
        fn the_label_matches_in_any_case() {
            let mut rig = rig_with_seven_labelled("Priority:High");
            rig.pass();
            assert_eq!(rig.claimed_issues(), vec![7]);
        }

        #[test]
        fn the_label_matches_only_as_the_whole_name() {
            let mut rig = rig_with_seven_labelled("priority:higher");
            rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5]);
        }

        #[test]
        fn the_status_lists_the_ready_queue_in_claim_order() {
            let mut rig = rig_with_seven_labelled(PRIORITY_HIGH);
            rig.hub.issue(3, &["factory:ready", PRIORITY_HIGH]);
            rig.fleet_settings(|f| f.max_runs = 0);
            rig.pass();
            let queue: Vec<u64> = rig.status().ready.iter().map(|w| w.issue).collect();
            assert_eq!(queue, vec![3, 7, 5, 9]);
        }
    }

    mod issues_blocked_by_an_open_issue {
        use super::*;

        #[test]
        fn an_issue_blocked_by_an_open_issue_is_not_claimed() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.hub.issue(2, &[]);
            rig.hub.edit(5, |issue| issue.linked = vec![2]);
            let report = rig.pass();
            assert!(rig.claimed_issues().is_empty());
            assert!(
                waiting_reason(&report, 5).is_some_and(|r| r.contains("#2")),
                "{report:?}"
            );
        }

        #[test]
        fn a_blocked_issue_uses_no_slot_and_the_pass_goes_on_to_the_next() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            rig.hub.ready(5);
            rig.hub.issue(2, &[]);
            rig.hub.edit(5, |issue| issue.linked = vec![2]);
            rig.hub.ready(6);
            rig.pass();
            assert_eq!(rig.claimed_issues(), vec![6]);
        }

        #[test]
        fn with_no_slot_free_no_blockers_are_read_and_every_issue_left_is_counted() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 0);
            for n in [5, 6] {
                rig.hub.ready(n);
            }
            let report = rig.pass();
            assert!(
                !rig.hub
                    .calls()
                    .iter()
                    .any(|args| args.iter().any(|a| a.contains("dependencies")))
            );
            for n in [5, 6] {
                assert_eq!(waiting_reason(&report, n).as_deref(), Some(NO_SLOT));
            }
        }

        #[test]
        fn an_issue_whose_blockers_cannot_be_read_is_not_claimed_and_the_pass_goes_on() {
            // The plan's rule: a tracker error ends the project's pass, which goes on next pass.
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.hub.fail("dependencies", 1);
            let report = rig.pass();
            assert!(report.failed.is_some());
            assert!(rig.claimed_issues().is_empty());
            rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5]);
        }
    }

    mod issues_whose_depends_on_text_names_an_open_issue {
        use super::*;

        #[test]
        fn an_issue_whose_depends_on_names_an_open_issue_is_not_claimed() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.hub.issue(2, &[]);
            rig.hub.edit(5, |issue| {
                issue.body = "Do it.\n\n## Depends on\n\n#2\n".into()
            });
            let report = rig.pass();
            assert!(rig.claimed_issues().is_empty());
            assert!(
                waiting_reason(&report, 5).is_some_and(|r| r.contains("Depends on")),
                "{report:?}"
            );
        }

        #[test]
        fn an_issue_whose_depends_on_names_nothing_open_is_claimed_as_normal() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.hub.issue(2, &[]);
            rig.hub.edit(2, |issue| issue.closed = true);
            rig.hub.edit(5, |issue| {
                issue.body = "Do it.\n\n## Depends on\n\n#2\n".into()
            });
            rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5]);
        }

        #[test]
        fn an_issue_blocked_by_a_link_does_not_have_its_depends_on_read() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.hub.issue(2, &[]);
            rig.hub.edit(5, |issue| issue.linked = vec![2]);
            rig.pass();
            assert!(!rig.hub.calls().iter().any(|args| {
                args.len() == 2 && args[0] == "api" && args[1] == format!("repos/{REPO}/issues/2")
            }));
        }
    }

    mod the_limit_said_out_loud {
        use super::*;

        #[test]
        fn issues_left_unclaimed_because_the_limit_is_reached_wait_with_why() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            for n in [5, 6, 7] {
                rig.hub.ready(n);
            }
            rig.pass();
            let ready = rig.status().ready;
            assert_eq!(
                ready
                    .iter()
                    .map(|w| (w.issue, w.reason.as_str()))
                    .collect::<Vec<_>>(),
                vec![(6, NO_SLOT), (7, NO_SLOT)]
            );
        }
    }

    mod the_hand_pause {
        use super::*;

        #[test]
        fn with_the_pause_no_ready_issue_of_any_repo_is_claimed_and_one_line_says_so() {
            for fleet in [true, false] {
                let mut rig = Rig::new();
                if fleet {
                    rig.fleet_settings(|f| f.paused = true);
                } else {
                    rig.project_settings(|p| p.paused = true);
                }
                for n in [5, 6] {
                    rig.hub.ready(n);
                }
                let report = rig.pass();
                assert!(rig.claimed_issues().is_empty());
                for n in [5, 6] {
                    assert!(
                        waiting_reason(&report, n).is_some_and(|r| r.contains("paused")),
                        "{report:?}"
                    );
                }
            }
        }

        #[test]
        fn a_paused_project_claims_nothing_and_its_runs_carry_on() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5]);
            let before = rig.creates().len();
            rig.project_settings(|p| p.paused = true);
            rig.hub.ready(6);
            let report = rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5], "nothing more is claimed");
            let run = RunId::new(REPO, 5, 1).unwrap();
            assert!(
                report.runs.iter().any(|(r, _)| *r == run),
                "the run is worked: {report:?}"
            );
            assert!(
                report
                    .runs
                    .iter()
                    .any(|(r, said)| *r == run && said.starts_with("start:")),
                "its start step ran: {report:?}"
            );
            let _ = before;
        }
    }

    mod runs_that_are_confirmed_and_still_in_triage {
        use super::*;

        #[test]
        fn a_triage_run_is_worked_before_new_issues_are_claimed() {
            let mut rig = Rig::new();
            rig.hub.issue(3, &["factory:triage"]);
            rig.hub
                .edit(3, |issue| issue.assignees = vec![LOGIN.into()]);
            rig.run_in(3, 1, State::Triage);
            rig.hub.ready(5);
            rig.pass();
            let names: Vec<String> = rig.creates().iter().map(|c| c.name.clone()).collect();
            assert_eq!(names, vec!["fac/3-1".to_string(), "fac/5-1".to_string()]);
        }
    }

    mod following_a_building_run {
        use super::*;

        pub(super) fn building_with_report(rig: &mut Rig) -> RunId {
            let run = rig.run_in(5, 1, State::Building);
            let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
            let session = SessionId(uuid::Uuid::from_u128(0x56));
            let cause = Cause::new(CauseStep::Start, "test");
            rig.ledger
                .write(
                    &run,
                    &Event::StepChanged {
                        step: format!("workspace-created {workspace}"),
                    },
                    &cause,
                )
                .unwrap();
            rig.ledger
                .write(
                    &run,
                    &Event::SessionLaunched {
                        thread_id: session.to_string(),
                        worktree: None,
                        branch: Some("fac/5-1".into()),
                        model_instance: None,
                        model: None,
                        model_options: None,
                        resumed_from: None,
                        base: Some("main".into()),
                        title: Some("Issue 5".into()),
                    },
                    &cause,
                )
                .unwrap();
            rig.view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), 1))
                .held(
                    builder_machine(),
                    MachineHeld {
                        logins: vec![LOGIN.into()],
                        skill: true,
                        ..Default::default()
                    },
                )
                .workspace(Record {
                    owner: builder_machine(),
                    version: 1,
                    deleted: false,
                    body: Workspace {
                        id: workspace,
                        project: project_id(),
                        name: "fac/5-1".into(),
                        branch: "fac/5-1".into(),
                        base: "main".into(),
                        setup: None,
                    },
                })
                .session(Record {
                    owner: builder_machine(),
                    version: 2,
                    deleted: false,
                    body: Session {
                        id: session,
                        workspace,
                        terminal: TerminalId(uuid::Uuid::from_u128(0x57)),
                        model: "opus".into(),
                        state: SessionState::Idle,
                        name: None,
                    },
                })
                .turn(SessionTurn {
                    session,
                    workspace,
                    project: project_id(),
                    turn: 1,
                    prompts: 1,
                    question: false,
                })
                .build();
            rig.hub.issue(5, &["factory:building"]);
            rig.hub
                .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
            run
        }

        #[test]
        fn a_session_that_reports_its_pull_request_has_its_gate_started_in_the_same_pass() {
            let mut rig = Rig::new();
            let run = building_with_report(&mut rig);
            rig.hub.lock().pulls.insert(12, "fac/5-1".into());
            rig.worker.inner.on_turn(Ok(TurnText {
                message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
                question: None,
            }));
            let report = rig.pass();
            let said: Vec<&String> = report
                .runs
                .iter()
                .filter(|(r, _)| *r == run)
                .map(|(_, s)| s)
                .collect();
            assert!(
                said.iter().any(|s| s.contains("gate")),
                "the gate step ran for the run: {report:?}"
            );
        }

        #[test]
        fn a_building_run_is_gating_in_its_status_once_its_session_reports_its_pull_request() {
            let mut rig = Rig::new();
            let run = building_with_report(&mut rig);
            rig.hub.lock().pulls.insert(12, "fac/5-1".into());
            rig.worker.inner.on_turn(Ok(TurnText {
                message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
                question: None,
            }));
            rig.pass();
            let status = rig.status();
            let live = status.runs.iter().find(|r| r.run == run);
            let live = live.unwrap_or_else(|| panic!("the run is live: {status:?}"));
            assert_eq!(
                live.step, "building",
                "the label stays building through the gate"
            );
            assert!(live.gating, "{live:?}");
            assert_eq!(
                live.pr_url.as_deref(),
                Some(format!("https://github.com/{REPO}/pull/12").as_str()),
                "a live run names the pull request its session reported"
            );
        }

        #[test]
        fn a_run_whose_gate_sent_it_back_is_no_longer_gating_and_still_names_its_pull_request() {
            let mut rig = Rig::new();
            let run = building_with_report(&mut rig);
            rig.hub.lock().pulls.insert(12, "fac/5-1".into());
            rig.worker.inner.on_turn(Ok(TurnText {
                message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
                question: None,
            }));
            rig.pass();
            let gating = |rig: &Rig| {
                let status = rig.status();
                let live = status.runs.iter().find(|r| r.run == run).cloned();
                live.unwrap_or_else(|| panic!("the run is live: {status:?}"))
            };
            assert!(gating(&rig).gating, "the report puts it at its gate");
            rig.ledger
                .write(
                    &run,
                    &Event::GateSentBack {
                        attempt: 1,
                        run_ordinal: 1,
                    },
                    &Cause::new(CauseStep::Gate, "test"),
                )
                .unwrap();
            rig.pass();
            let live = gating(&rig);
            assert_eq!(live.step, "building");
            assert!(
                !live.gating,
                "the session fixes what the gate sent back: {live:?}"
            );
            assert_eq!(
                live.pr_url.as_deref(),
                Some(format!("https://github.com/{REPO}/pull/12").as_str()),
                "the pull request it reported stays named"
            );
        }

        #[test]
        fn a_run_whose_pull_request_is_open_carries_its_issue_title_in_its_status() {
            let mut rig = Rig::new();
            rig.hub.issue(7, &["factory:pr-open"]);
            rig.hub
                .edit(7, |issue| issue.assignees = vec![LOGIN.into()]);
            let run = rig.run_in(7, 1, State::PrOpen);
            rig.pass();
            let status = rig.status();
            let live = status.runs.iter().find(|r| r.run == run);
            let live = live.unwrap_or_else(|| panic!("the run is live: {status:?}"));
            assert_eq!(live.step, "pr-open");
            assert_eq!(live.title, "Issue 7");
        }

        #[test]
        fn a_run_still_in_triage_is_not_gating_in_its_status() {
            let mut rig = Rig::new();
            rig.hub.issue(3, &["factory:triage"]);
            rig.hub
                .edit(3, |issue| issue.assignees = vec![LOGIN.into()]);
            let run = rig.run_in(3, 1, State::Triage);
            rig.pass();
            let status = rig.status();
            let live = status.runs.iter().find(|r| r.run == run);
            let live = live.unwrap_or_else(|| panic!("the run is live: {status:?}"));
            assert_eq!(live.step, "triage");
            assert!(!live.gating, "{live:?}");
        }
    }

    // #615: the status says which runs hold a slot, and counts the stretch of work under way.
    mod what_a_live_run_holds {
        use super::following_a_building_run::building_with_report;
        use super::*;
        use crate::factory::ledger::system_ms;
        use crate::factory::runs::progress::Seen;

        #[test]
        fn minutes_used_adds_the_stretch_under_way_to_the_worked_time() {
            const MINUTE: u64 = 60_000;
            let seen = Seen {
                worked_ms: 10 * MINUTE,
                working_since: Some(1_000),
                ..Seen::default()
            };
            let now = 1_000 + 120 * MINUTE;
            assert_eq!(minutes_used(&seen, now, &[]), 130);
            let idle = Seen {
                worked_ms: 10 * MINUTE,
                ..Seen::default()
            };
            assert_eq!(minutes_used(&idle, now, &[]), 10);
            let two_hours = Seen {
                working_since: Some(5_000),
                ..Seen::default()
            };
            assert_eq!(minutes_used(&two_hours, 5_000 + 120 * MINUTE, &[]), 120);
            assert_eq!(
                minutes_used(&two_hours, 1_000, &[]),
                0,
                "a clock behind counts 0"
            );
        }

        #[test]
        fn a_run_building_for_an_hour_with_no_event_since_shows_about_an_hour() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:building"]);
            rig.ledger = rig
                .ledger
                .at(1)
                .with_wall(Arc::new(|| system_ms() - 60 * 60 * 1000));
            building_with_report(&mut rig);
            rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
            // The session's turn ended with no result line: it is sent its one reminder.
            rig.worker.inner.on_turn(Ok(TurnText {
                message: "Still at it.".into(),
                question: None,
            }));
            rig.worker.inner.on_send(Ok(2));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let runs = rig.status().runs;
            assert_eq!(runs.len(), 1, "{runs:?} {report:?}");
            assert!(
                (59..=61).contains(&runs[0].minutes_used),
                "{}",
                runs[0].minutes_used
            );
        }

        #[test]
        fn the_runs_that_hold_a_slot_are_as_many_as_the_book_was_given() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 5);
            rig.hub.issue(3, &["factory:building"]);
            rig.run_in(3, 1, State::Building);
            building_with_report(&mut rig);
            rig.worker.inner.on_turn(Ok(TurnText {
                message: "Still at it.".into(),
                question: None,
            }));
            rig.worker.inner.on_send(Ok(2));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let runs = rig.status().runs;
            let slots = runs.iter().filter(|r| r.holds_slot).count();
            let gates = runs.iter().filter(|r| r.holds_gate).count();
            let held = rig
                .book
                .lock()
                .held
                .get(&project_id())
                .map(|h| (h.runs, h.gates))
                .expect("the book holds the project");
            assert_eq!(slots, 2, "{runs:?}");
            assert_eq!(slots as u32, held.0, "{runs:?}");
            assert_eq!(gates as u32, held.1, "{runs:?}");
        }

        #[test]
        fn a_run_whose_gate_is_running_holds_a_gate_and_no_run_slot() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 5);
            rig.hub.issue(3, &["factory:building"]);
            rig.run_in(3, 1, State::Building);
            let run = super::a_reported_pull_request_cut_off_at_work::gated(&mut rig);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let runs = rig.status().runs;
            let gated = runs.iter().find(|r| r.run == run).expect("the gated run");
            assert!(gated.holds_gate && !gated.holds_slot, "{gated:?}");
            let plain = runs.iter().find(|r| r.run != run).expect("the plain run");
            assert!(plain.holds_slot && !plain.holds_gate, "{plain:?}");
            let held = rig
                .book
                .lock()
                .held
                .get(&project_id())
                .map(|h| (h.runs, h.gates))
                .unwrap();
            assert_eq!(held, (1, 1));
        }

        #[test]
        fn a_live_run_in_pr_open_is_listed_and_holds_nothing() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 5);
            rig.hub.issue(3, &["factory:pr-open"]);
            let open = rig.run_in(3, 1, State::PrOpen);
            rig.hub.issue(5, &["factory:building"]);
            building_with_report(&mut rig);
            rig.worker.inner.on_turn(Ok(TurnText {
                message: "Still at it.".into(),
                question: None,
            }));
            rig.worker.inner.on_send(Ok(2));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let runs = rig.status().runs;
            let listed = runs
                .iter()
                .find(|r| r.run == open)
                .expect("the pr-open run");
            assert_eq!(listed.step, "pr-open", "{listed:?}");
            assert!(!listed.holds_slot && !listed.holds_gate, "{listed:?}");
            let building = runs
                .iter()
                .find(|r| r.run != open)
                .expect("the building run");
            assert!(building.holds_slot, "{building:?}");
            let held = rig.book.lock().held.get(&project_id()).map(|h| h.runs);
            assert_eq!(held, Some(1), "{runs:?}");
        }
    }

    // #615: a run the factory is about to launch a session for lists its old session, and is
    // not dead.
    mod a_run_relaunching {
        use super::*;

        fn write(rig: &Rig, run: &RunId, event: &Event) {
            rig.ledger
                .write(run, event, &Cause::new(CauseStep::Start, "test"))
                .unwrap();
        }

        fn launched(rig: &Rig, run: &RunId) {
            write(
                rig,
                run,
                &Event::SessionLaunched {
                    thread_id: SessionId(uuid::Uuid::from_u128(0x56)).to_string(),
                    worktree: None,
                    branch: Some("fac/5-1".into()),
                    model_instance: None,
                    model: None,
                    model_options: None,
                    resumed_from: None,
                    base: Some("main".into()),
                    title: None,
                },
            );
        }

        fn is_relaunching(rig: &Rig, run: &RunId) -> bool {
            let events = rig.ledger.read(run).unwrap();
            relaunching(&read_progress(&events), &events)
        }

        #[test]
        fn is_not_a_run_whose_session_was_lost_at_the_move_to_building() {
            let rig = Rig::new();
            let run = rig.run_in(5, 1, State::Triage);
            launched(&rig, &run);
            write(
                &rig,
                &run,
                &Event::StateChanged {
                    from: State::Triage,
                    to: State::Building,
                },
            );
            assert!(!is_relaunching(&rig, &run));
        }

        #[test]
        fn is_a_run_whose_session_was_interrupted() {
            let rig = Rig::new();
            let run = rig.run_in(5, 1, State::Building);
            launched(&rig, &run);
            write(
                &rig,
                &run,
                &Event::SessionInterrupted {
                    resumes: 1,
                    relaunch: false,
                    run_ordinal: Some(1),
                    branch: Some("fac/5-1".into()),
                    t3_error: None,
                    ended_in_pass: 1,
                },
            );
            assert!(is_relaunching(&rig, &run));
        }

        #[test]
        fn is_a_run_with_a_feedback_round_and_no_session_launched_for_it() {
            let rig = Rig::new();
            let run = rig.run_in(5, 1, State::Building);
            launched(&rig, &run);
            write(
                &rig,
                &run,
                &Event::FeedbackRelaunching {
                    n: 1,
                    branch: "fac/5-1".into(),
                    items: vec!["a".into()],
                    message: "fix it".into(),
                },
            );
            assert!(is_relaunching(&rig, &run));
            launched(&rig, &run);
            assert!(!is_relaunching(&rig, &run));
        }

        fn interrupted(rig: &Rig, run: &RunId, resumes: u32, relaunch: bool) {
            write(
                rig,
                run,
                &Event::SessionInterrupted {
                    resumes,
                    relaunch,
                    run_ordinal: Some(1),
                    branch: Some("fac/5-1".into()),
                    t3_error: None,
                    ended_in_pass: 1,
                },
            );
        }

        fn step(rig: &Rig, run: &RunId, text: &str) {
            write(rig, run, &Event::StepChanged { step: text.into() });
        }

        #[test]
        fn is_not_a_run_whose_interruption_was_resumed() {
            let rig = Rig::new();
            let run = rig.run_in(5, 1, State::Building);
            launched(&rig, &run);
            interrupted(&rig, &run, 1, false);
            assert!(is_relaunching(&rig, &run));
            step(&rig, &run, "interruption-sent 1");
            assert!(!is_relaunching(&rig, &run));
        }

        #[test]
        fn is_a_run_with_a_relaunch_decided_until_the_session_is_launched() {
            let rig = Rig::new();
            let run = rig.run_in(5, 1, State::Building);
            launched(&rig, &run);
            interrupted(&rig, &run, 1, true);
            assert!(is_relaunching(&rig, &run));
            launched(&rig, &run);
            assert!(!is_relaunching(&rig, &run));
            interrupted(&rig, &run, 2, false);
            assert!(is_relaunching(&rig, &run));
            launched(&rig, &run);
            assert!(!is_relaunching(&rig, &run));
        }

        #[test]
        fn is_a_run_rate_limited_until_its_resume_is_sent() {
            let rig = Rig::new();
            let run = rig.run_in(5, 1, State::Building);
            launched(&rig, &run);
            write(
                &rig,
                &run,
                &Event::SessionRateLimited {
                    run_ordinal: 1,
                    branch: Some("fac/5-1".into()),
                    resumes: 1,
                    model: None,
                },
            );
            assert!(is_relaunching(&rig, &run));
            step(&rig, &run, "rate-limited-sent 1");
            assert!(!is_relaunching(&rig, &run));
        }

        #[test]
        fn is_a_run_with_a_regate_relaunch_and_no_launch_after_it() {
            let rig = Rig::new();
            let run = rig.run_in(5, 1, State::Building);
            launched(&rig, &run);
            write(
                &rig,
                &run,
                &Event::RegateRelaunching {
                    attempt: 1,
                    branch: "fac/5-1".into(),
                    message: "fix it".into(),
                },
            );
            assert!(is_relaunching(&rig, &run));
            launched(&rig, &run);
            assert!(!is_relaunching(&rig, &run));
        }

        // #615: what the status says of a run, as the pass writes it.
        #[test]
        fn is_listed_so_by_a_pass_for_a_run_owed_a_session_only() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 5);
            rig.hub.issue(3, &["factory:building"]);
            let plain = rig.run_in(3, 1, State::Building);
            rig.hub.issue(5, &["factory:building"]);
            let owed = rig.run_in(5, 1, State::Building);
            launched(&rig, &owed);
            write(
                &rig,
                &owed,
                &Event::FeedbackRelaunching {
                    n: 1,
                    branch: "fac/5-1".into(),
                    items: vec!["a".into()],
                    message: "fix it".into(),
                },
            );
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let runs = rig.status().runs;
            let owed = runs.iter().find(|r| r.run == owed).expect("the owed run");
            assert!(owed.relaunching, "{runs:?}");
            let plain = runs.iter().find(|r| r.run == plain).expect("the plain run");
            assert!(!plain.relaunching, "{runs:?}");
        }
    }

    // #367: a session that may be at work on a machine cut off for 15 minutes is interrupted
    // with its pull request reported, as one with none reported is.
    mod a_reported_pull_request_cut_off_at_work {
        use std::time::Duration;

        use super::following_a_building_run::building_with_report;
        use super::*;
        use crate::factory::runs::progress::{Seen, UNREACHABLE_FOR};

        /// The gate's workspace, on the builder.
        fn gate_workspace() -> WorkspaceId {
            WorkspaceId(uuid::Uuid::from_u128(0x6a7))
        }

        /// A building run whose session reported its pull request on the builder, gated there
        /// in the same pass: the gate is in flight.
        pub(super) fn gated(rig: &mut Rig) -> RunId {
            let run = building_with_report(rig);
            rig.hub.lock().pulls.insert(12, "fac/5-1".into());
            rig.worker.inner.on_turn(Ok(TurnText {
                message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
                question: None,
            }));
            rig.worker.inner.on_create(Ok(gate_workspace()));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(seen(rig, &run).pr_reported, "{report:?}");
            assert!(
                gating::gate_running(&rig.ledger.read(&run).unwrap()),
                "{report:?}"
            );
            run
        }

        /// The builder unreachable for `span`, the build session shown unreachable with its
        /// newest turn 1 and `prompts` prompts: 2 is a prompt after that turn (it may be at
        /// work), 1 is at rest. The gate's workspace shows on the builder too.
        fn away(rig: &mut Rig, span: Duration, prompts: u64) {
            let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
            let session = SessionId(uuid::Uuid::from_u128(0x56));
            let record = |id, name: &str| Record {
                owner: builder_machine(),
                version: 1,
                deleted: false,
                body: Workspace {
                    id,
                    project: project_id(),
                    name: name.into(),
                    branch: name.into(),
                    base: "main".into(),
                    setup: None,
                },
            };
            rig.view = StoreView::builder()
                .online(me())
                .workspace(record(workspace, "fac/5-1"))
                .workspace(record(gate_workspace(), "fac/5-1-g1"))
                .session(Record {
                    owner: builder_machine(),
                    version: 3,
                    deleted: false,
                    body: Session {
                        id: session,
                        workspace,
                        terminal: TerminalId(uuid::Uuid::from_u128(0x57)),
                        model: "opus".into(),
                        state: SessionState::Unreachable,
                        name: None,
                    },
                })
                .turn(SessionTurn {
                    session,
                    workspace,
                    project: project_id(),
                    turn: 1,
                    prompts,
                    question: false,
                })
                .unreachable(builder_machine(), span)
                .build();
        }

        fn seen(rig: &Rig, run: &RunId) -> Seen {
            read_progress(&rig.ledger.read(run).unwrap())
        }

        fn interruptions(rig: &Rig, run: &RunId) -> usize {
            rig.ledger
                .read(run)
                .unwrap()
                .iter()
                .filter(|event| event.event == "session_interrupted")
                .count()
        }

        fn said_of(report: &PassReport, run: &RunId) -> Vec<String> {
            report
                .runs
                .iter()
                .filter(|(r, _)| r == run)
                .map(|(_, s)| s.clone())
                .collect()
        }

        /// The gate in flight is marked could not run, so it does not hide the interruption.
        #[test]
        fn is_interrupted_at_15_minutes_with_its_gate_in_flight_marked_could_not_run() {
            let mut rig = Rig::new();
            let run = gated(&mut rig);
            away(&mut rig, UNREACHABLE_FOR, 2);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let said = said_of(&report, &run);
            assert!(
                said.iter().any(|s| s.starts_with("resume: Archiving")),
                "{said:?}"
            );
            assert_eq!(interruptions(&rig, &run), 1);
            let events = rig.ledger.read(&run).unwrap();
            assert!(!gating::gate_running(&events));
            assert!(
                events.iter().any(|event| {
                    event.data["step"]
                        .as_str()
                        .is_some_and(|step| step.starts_with(gating::GATE_COULD_NOT_RUN))
                }),
                "the gate in flight could not run"
            );
            // The resume goes on in the next pass, as a run with no pull request reported: the
            // earlier workspace is archived, the session no longer shown, and the builder back,
            // so nothing is cut off now and the resume owed keeps the run from the gate.
            rig.view = fleet();
            rig.worker
                .inner
                .on_create(Ok(WorkspaceId(uuid::Uuid::from_u128(0x5e8))));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let said = said_of(&report, &run);
            assert!(
                said.iter()
                    .any(|s| s.starts_with("resume: ") && !s.contains("Archiving")),
                "{said:?}"
            );
            assert!(
                rig.creates().iter().any(|c| c.name == "fac/5-1-r1"),
                "the resume workspace is asked for: {:?}",
                rig.creates()
            );
        }

        /// The resume's machine is picked through the book: another project's pass counts it
        /// once the resume is placed.
        #[test]
        fn a_resume_placed_on_the_builder_holds_it_against_another_project_s_claims() {
            let mut rig = Rig::new();
            rig.shared.limits.insert(builder_machine(), limits(1));
            rig.shared.project_factory.insert(
                other_project(),
                ProjectFactory {
                    on: true,
                    logins: vec![LOGIN.into()],
                    ..Default::default()
                },
            );
            gated(&mut rig);
            away(&mut rig, UNREACHABLE_FOR, 2);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            rig.view = fleet();
            rig.worker
                .inner
                .on_create(Ok(WorkspaceId(uuid::Uuid::from_u128(0x5e8))));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(
                rig.creates().iter().any(|c| c.name == "fac/5-1-r1"),
                "the resume workspace is asked for: {:?}",
                rig.creates()
            );
            let mut other = Rig::new();
            other.project.id = other_project();
            other.shared = rig.shared.clone();
            other.book = rig.book.clone();
            other.hub.ready(7);
            let theirs = other.pass();
            assert!(other.claimed_issues().is_empty(), "{theirs:?}");
            let reason = waiting_reason(&theirs, 7).unwrap_or_default();
            assert!(
                reason.starts_with("no machine can take it now")
                    && reason.contains("builder: sessions 1 at limit 1"),
                "{reason}"
            );
        }

        #[test]
        fn records_nothing_and_stays_building_short_of_15_minutes() {
            let mut rig = Rig::new();
            let run = gated(&mut rig);
            away(&mut rig, UNREACHABLE_FOR - Duration::from_secs(1), 2);
            let before = rig.ledger.read(&run).unwrap().len();
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            // The gate in flight is polled, as the gate's: the resume step is not asked.
            let said = said_of(&report, &run);
            assert_eq!(said, vec!["gate: NotReady".to_string()], "{report:?}");
            assert_eq!(interruptions(&rig, &run), 0);
            assert_eq!(seen(&rig, &run).state, Some(State::Building));
            assert!(gating::gate_running(&rig.ledger.read(&run).unwrap()));
            assert_eq!(rig.ledger.read(&run).unwrap().len(), before, "{report:?}");
        }

        /// #294's rule: a session at rest when last seen keeps going to the gate, which reads
        /// the gate in flight and finds its machine gone.
        #[test]
        fn a_session_at_rest_when_last_seen_keeps_going_to_the_gate() {
            let mut rig = Rig::new();
            let run = gated(&mut rig);
            away(&mut rig, UNREACHABLE_FOR, 1);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(interruptions(&rig, &run), 0);
            let said = said_of(&report, &run);
            assert!(said.iter().any(|s| s.starts_with("gate: ")), "{said:?}");
            assert!(!said.iter().any(|s| s.starts_with("resume: ")), "{said:?}");
        }
    }

    mod the_fleets_gate_slots {
        use super::following_a_building_run::building_with_report;
        use super::*;

        /// What the pass said of `run`.
        fn said_of(report: &PassReport, run: &RunId) -> Vec<String> {
            report
                .runs
                .iter()
                .filter(|(r, _)| r == run)
                .map(|(_, s)| s.clone())
                .collect()
        }

        /// A run ready for its gate when another project's runs hold `others` of the fleet's
        /// one gate slot: what the pass said of it.
        fn ready_for_its_gate_while_another_project_holds(others: u32) -> Vec<String> {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_gates = 1);
            rig.book.seed(
                other_project(),
                Held {
                    runs: 0,
                    gates: others,
                    ..Held::default()
                },
            );
            let run = building_with_report(&mut rig);
            rig.hub.lock().pulls.insert(12, "fac/5-1".into());
            rig.worker.inner.on_turn(Ok(TurnText {
                message: format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12"),
                question: None,
            }));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            said_of(&report, &run)
        }

        #[test]
        fn a_run_ready_for_its_gate_waits_while_another_project_holds_every_gate_slot() {
            let held = ready_for_its_gate_while_another_project_holds(1);
            assert!(
                held.iter().any(|s| s.contains("gate: Queued")),
                "the fleet's one gate slot is another project's: {held:?}"
            );
            let free = ready_for_its_gate_while_another_project_holds(0);
            assert!(
                free.iter()
                    .any(|s| s.contains("gate: ") && !s.contains("gate: Queued")),
                "with the slot free the gate is placed: {free:?}"
            );
        }

        #[test]
        fn two_projects_never_both_take_the_last_gate_slot() {
            let book = Book::default();
            let a = book.ticket(project_id());
            let b = book.ticket(other_project());
            assert!(book.begin(
                a,
                Held {
                    runs: 0,
                    gates: 0,
                    ..Held::default()
                },
            ));
            assert!(book.begin(
                b,
                Held {
                    runs: 0,
                    gates: 1,
                    ..Held::default()
                },
            ));
            assert!(book.take_gate(a, 2));
            assert!(!book.take_gate(b, 2), "the fleet holds 2 of 2");
            assert!(!book.take_gate(a, 2), "nor the project that took the last");
            book.give_gate(a);
            assert!(book.take_gate(b, 2), "a gate given back is free again");
            book.forget(project_id());
            assert!(
                !book.take_gate(a, 5),
                "a pass of a forgotten project takes none"
            );
        }
    }

    mod orphans {
        use super::*;

        #[test]
        fn a_machine_heard_from_again_has_the_orphans_of_a_run_archived() {
            let mut rig = Rig::new();
            let run = rig.run_in(5, 1, State::Building);
            let cause = Cause::new(CauseStep::Start, "test");
            rig.ledger
                .write(
                    &run,
                    &Event::Finished {
                        outcome: crate::factory::ledger::events::Outcome::PrOpen,
                        total_ms: 0,
                        gate_attempts: 0,
                        review_cycles: None,
                        pr_url: None,
                        pr_end: None,
                    },
                    &cause,
                )
                .unwrap_or_else(|e| panic!("{e}"));
            let orphan = WorkspaceId(uuid::Uuid::from_u128(0x99));
            let with = |online: bool| {
                let mut view = StoreView::builder().online(me());
                if online {
                    view = view.online(builder_machine());
                }
                view.workspace(Record {
                    owner: builder_machine(),
                    version: 1,
                    deleted: false,
                    body: Workspace {
                        id: orphan,
                        project: project_id(),
                        name: "fac/5-1".into(),
                        branch: "fac/5-1".into(),
                        base: "main".into(),
                        setup: None,
                    },
                })
                .build()
            };
            rig.view = with(false);
            rig.pass();
            rig.view = with(true);
            let report = rig.pass();
            assert_eq!(report.archived, vec![orphan]);
            assert!(
                rig.worker
                    .inner
                    .calls()
                    .contains(&Call::Archive { workspace: orphan })
            );
        }
    }

    mod the_status {
        use super::*;

        #[test]
        fn a_holding_status_is_written_each_pass_with_a_pass_count_that_only_rises() {
            let mut rig = Rig::new();
            rig.pass();
            let first = rig.status();
            assert!(first.holds);
            assert_eq!(first.generation, 1);
            rig.pass();
            assert!(rig.status().pass > first.pass);
            // A restart starts from the count the store holds.
            rig.memo = Memo::default();
            rig.pass();
            assert!(rig.status().pass > first.pass + 1);
        }

        #[test]
        fn the_status_names_the_live_runs_and_the_ready_queue() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            rig.hub.ready(5);
            rig.hub.ready(6);
            rig.pass();
            let status = rig.status();
            assert_eq!(
                status
                    .runs
                    .iter()
                    .map(|r| r.run.clone())
                    .collect::<Vec<_>>(),
                vec![RunId::new(REPO, 5, 1).unwrap()]
            );
            assert_eq!(status.ready.len(), 1);
            assert_eq!(status.ready[0].issue, 6);
        }
    }
    // ----- runner cases ported in the second cycle -----

    mod claiming_new_issues_more {
        use super::*;

        #[test]
        fn a_building_run_whose_pull_request_waits_for_the_gate_uses_no_slot() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            rig.hub.issue(3, &["factory:building"]);
            let run = rig.run_in(3, 1, State::Building);
            rig.ledger
                .write(
                    &run,
                    &Event::PrOpened {
                        pr: 12,
                        url: format!("https://github.com/{REPO}/pull/12"),
                    },
                    &Cause::new(CauseStep::Advance, "test"),
                )
                .unwrap();
            rig.hub.ready(5);
            rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5]);
        }

        #[test]
        fn a_failed_start_is_an_error_line_and_the_next_issue_is_tried() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.hub.ready(6);
            rig.worker
                .inner
                .on_create(Err(WorkerError::Failed("disk full".into())));
            let report = rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5, 6]);
            let first = RunId::new(REPO, 5, 1).unwrap();
            assert!(
                report.runs.iter().any(|(r, said)| *r == first
                    && said.contains("claimed")
                    && said.contains("disk full")),
                "the worker's error is on the run's line: {report:?}"
            );
        }
    }

    mod claims_that_have_no_run_in_the_ledger_more {
        use super::*;

        fn claimed_on_github(rig: &Rig, issue: u64, attempt: u32) -> RunId {
            let run = RunId::new(REPO, issue, attempt).unwrap();
            rig.hub.issue(issue, &["factory:triage"]);
            rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                issue,
                LOGIN,
                &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
            );
            run
        }

        fn names(rig: &Rig) -> Vec<String> {
            rig.creates().iter().map(|c| c.name.clone()).collect()
        }

        #[test]
        fn a_triage_issue_that_has_an_unfinished_run_is_resumed_by_the_run_step_alone() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:triage"]);
            rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
            let run = rig.run_in(5, 1, State::Triage);
            let report = rig.pass();
            let said: Vec<&String> = report
                .runs
                .iter()
                .filter(|(r, _)| *r == run)
                .map(|(_, s)| s)
                .collect();
            assert_eq!(said.len(), 1, "{report:?}");
            assert!(said[0].starts_with("start:"), "{report:?}");
            assert_eq!(names(&rig), vec!["fac/5-1".to_string()]);
        }

        #[test]
        fn a_triage_issue_whose_only_run_is_not_confirmed_is_resumed_again() {
            let mut rig = Rig::new();
            let run = claimed_on_github(&rig, 5, 1);
            rig.ledger
                .write(
                    &run,
                    &Event::Claimed {
                        machine: builder_machine().to_string(),
                        github_user: LOGIN.into(),
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
            let report = rig.pass();
            assert!(
                report
                    .runs
                    .iter()
                    .any(|(r, said)| *r == run && said.starts_with("carried on")),
                "{report:?}"
            );
        }

        #[test]
        fn a_run_that_is_not_confirmed_takes_no_slot() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            let run = RunId::new(REPO, 3, 1).unwrap();
            rig.ledger
                .write(
                    &run,
                    &Event::Claimed {
                        machine: builder_machine().to_string(),
                        github_user: LOGIN.into(),
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
            rig.hub.ready(5);
            rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5]);
        }

        #[test]
        fn a_triage_issue_with_no_run_is_resumed_even_when_every_slot_is_taken() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 0);
            claimed_on_github(&rig, 5, 1);
            rig.pass();
            assert_eq!(names(&rig), vec!["fac/5-1".to_string()]);
        }

        #[test]
        fn a_triage_issue_is_resumed_before_new_issues_are_claimed() {
            let mut rig = Rig::new();
            claimed_on_github(&rig, 5, 1);
            rig.hub.ready(3);
            rig.pass();
            assert_eq!(
                names(&rig),
                vec!["fac/5-1".to_string(), "fac/3-1".to_string()]
            );
        }

        #[test]
        fn a_triage_issue_that_start_leaves_alone_or_fails_on_is_said_so() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:triage"]);
            let run = RunId::new(REPO, 5, 1).unwrap();
            // A workspace names the run and no claim comment does: start leaves it alone.
            rig.view = StoreView::builder()
                .online(me())
                .workspace(Record {
                    owner: builder_machine(),
                    version: 1,
                    deleted: false,
                    body: Workspace {
                        id: WorkspaceId(uuid::Uuid::from_u128(0x77)),
                        project: project_id(),
                        name: "fac/5-1".into(),
                        branch: "fac/5-1".into(),
                        base: "main".into(),
                        setup: None,
                    },
                })
                .build();
            let report = rig.pass();
            assert!(
                report
                    .runs
                    .iter()
                    .any(|(r, said)| *r == run && said.contains("Skipped")),
                "{report:?}"
            );
            assert!(report.foreign.is_empty());
        }

        #[test]
        fn triage_issues_that_cannot_be_listed_are_an_error_and_the_others_go_on() {
            // The plan's rule: the error ends the project's pass, and the next pass goes on.
            let mut rig = Rig::new();
            claimed_on_github(&rig, 5, 1);
            rig.hub.fail("factory:triage", 1);
            let report = rig.pass();
            assert!(report.failed.is_some());
            assert!(rig.creates().is_empty());
            rig.pass();
            assert_eq!(names(&rig), vec!["fac/5-1".to_string()]);
        }

        #[test]
        fn a_repo_whose_config_is_broken_has_its_triage_issues_left_alone() {
            let mut rig = Rig::new();
            rig.hub.lock().config = "factory: [not, a, map]\n".into();
            claimed_on_github(&rig, 5, 1);
            rig.pass();
            assert!(rig.creates().is_empty());
            assert!(
                !rig.hub
                    .calls()
                    .iter()
                    .any(|args| args.iter().any(|a| a.contains("/comments")))
            );
        }
    }

    mod issues_labelled_postponed_more {
        use super::*;

        #[test]
        fn the_same_issue_without_the_label_is_claimed() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5]);
        }

        #[test]
        fn a_building_run_on_an_issue_that_is_now_postponed_goes_on_as_before() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:building", "postponed"]);
            rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
            let run = rig.run_in(5, 1, State::Building);
            let report = rig.pass();
            // The run is worked as any building run: the label holds back claims only.
            let said: Vec<&String> = report
                .runs
                .iter()
                .filter(|(r, _)| *r == run)
                .map(|(_, s)| s)
                .collect();
            assert_eq!(said.len(), 1, "{report:?}");
            assert!(!said[0].contains("postponed"), "{report:?}");
        }

        #[test]
        fn while_claims_are_paused_a_postponed_issue_gets_no_line_and_no_event_of_its_own() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.paused = true);
            rig.hub.issue(5, &["factory:ready", "postponed"]);
            let report = rig.pass();
            assert_eq!(
                waiting_reason(&report, 5).as_deref(),
                Some("claims are paused for the fleet")
            );
        }
    }

    mod issues_blocked_by_an_open_issue_more {
        use super::*;

        fn dependency_reads(rig: &Rig, issue: u64) -> usize {
            rig.hub
                .calls()
                .iter()
                .filter(|args| {
                    args.iter()
                        .any(|a| a.contains(&format!("issues/{issue}/dependencies")))
                })
                .count()
        }

        #[test]
        fn several_blockers_are_joined_and_one_in_another_repo_names_its_repo() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.hub.issue(2, &[]);
            rig.hub.issue(3, &[]);
            rig.hub.edit(5, |i| {
                i.linked = vec![2, 3];
                i.linked_in = vec![("other/repo".into(), 9)];
            });
            let report = rig.pass();
            assert_eq!(
                waiting_reason(&report, 5).as_deref(),
                Some("blocked by #2, #3, other/repo#9")
            );
        }

        #[test]
        fn blockers_are_read_only_until_the_last_slot_is_taken() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            rig.hub.ready(5);
            rig.hub.ready(6);
            rig.pass();
            assert_eq!(dependency_reads(&rig, 5), 1);
            assert_eq!(dependency_reads(&rig, 6), 0);
        }

        #[test]
        fn blockers_are_read_only_when_an_issue_is_about_to_be_claimed() {
            let mut rig = Rig::new();
            rig.project_settings(|p| p.paused = true);
            rig.hub.ready(5);
            rig.pass();
            assert_eq!(dependency_reads(&rig, 5), 0);
        }
    }

    mod issues_whose_depends_on_text_names_an_open_issue_more {
        use super::*;

        #[test]
        fn each_blocker_from_the_text_carries_the_suffix_and_one_in_another_repo_names_its_repo() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.hub.issue(2, &[]);
            rig.hub.edit(5, |i| {
                i.body = "Do it.\n\n## Depends on\n\n- #2\n- other/repo#3\n".into()
            });
            let report = rig.pass();
            assert_eq!(
                waiting_reason(&report, 5).as_deref(),
                Some(
                    "blocked by #2 (from Depends on, add the GitHub link), other/repo#3 (from \
                     Depends on, add the GitHub link)"
                )
            );
        }

        #[test]
        fn an_issue_whose_depends_on_cannot_be_read_is_not_claimed_and_the_pass_goes_on() {
            // The plan's rule: a tracker error ends the project's pass, which goes on next pass.
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.hub.issue(2, &[]);
            rig.hub.edit(2, |i| i.closed = true);
            rig.hub
                .edit(5, |i| i.body = "Do it.\n\n## Depends on\n\n#2\n".into());
            rig.hub.fail(&format!("api repos/{REPO}/issues/2"), 1);
            let report = rig.pass();
            assert!(report.failed.is_some());
            assert!(rig.claimed_issues().is_empty());
            rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5]);
        }
    }

    mod the_hand_pause_more {
        use super::*;

        #[test]
        fn with_the_pause_an_untracked_claim_is_still_handled() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.paused = true);
            let run = RunId::new(REPO, 5, 1).unwrap();
            rig.hub.issue(5, &["factory:triage"]);
            rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                5,
                LOGIN,
                &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
            );
            rig.pass();
            assert_eq!(
                rig.creates()
                    .iter()
                    .map(|c| c.name.clone())
                    .collect::<Vec<_>>(),
                vec!["fac/5-1".to_string()]
            );
        }

        #[test]
        fn without_the_pause_the_same_ready_issue_is_claimed_and_nothing_is_said_of_a_pause() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            let report = rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5]);
            assert!(report.waiting.iter().all(|w| !w.reason.contains("paused")));
        }
    }

    mod a_run_whose_end_is_wound_up {
        use super::*;

        #[test]
        fn a_run_whose_reconcile_waits_on_a_machine_gets_no_other_step() {
            let mut rig = Rig::new();
            let run = super::following_a_building_run::building_with_report(&mut rig);
            // A person closed the issue; the archive of the run's workspace meets the link down.
            rig.hub.edit(5, |issue| issue.closed = true);
            for _ in 0..4 {
                rig.worker
                    .inner
                    .on_archive(Err(WorkerError::Unreachable("the link went down".into())));
            }
            let report = rig.pass();
            let said: Vec<&String> = report
                .runs
                .iter()
                .filter(|(r, _)| *r == run)
                .map(|(_, s)| s)
                .collect();
            assert!(said[0].starts_with("reconcile: Waiting"), "{report:?}");
            assert!(
                said.iter()
                    .all(|s| !s.contains("build:") && !s.contains("gate:")),
                "no other step of the run: {report:?}"
            );
        }
    }

    mod stuck_runs_failed_starts_review_rounds_and_the_fleets_slots {
        use super::*;

        /// A step line written to `run`'s ledger.
        fn step(rig: &Rig, run: &RunId, text: &str) {
            rig.ledger
                .write(
                    run,
                    &Event::StepChanged { step: text.into() },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
        }

        /// The line the pass reported for `run`.
        fn said(report: &PassReport, run: &RunId) -> Vec<String> {
            report
                .runs
                .iter()
                .filter(|(r, _)| r == run)
                .map(|(_, said)| said.clone())
                .collect()
        }

        #[test]
        fn an_unfinished_stuck_run_is_reconciled_on_every_pass_before_the_stuck_sweep_is_due() {
            let mut rig = Rig::new();
            // A person moved the issue out of `factory:stuck`, and the path that took the run
            // there was cut short: its decision is in the ledger and its own code finishes it.
            rig.hub.issue(5, &["factory:building"]);
            rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
            let run = rig.run_in(5, 1, State::Stuck);
            step(
                &rig,
                &run,
                "stuck-stop {\"code\":\"label-removed\",\"stop\":{\"reason\":\"a person moved it\"}}",
            );
            // The fake clock is at zero: STUCK_READ_EVERY has not passed since anything.
            let report = rig.pass();
            let lines = said(&report, &run);
            assert!(
                lines.iter().any(|l| l.starts_with("reconcile: Stopped")),
                "{report:?}"
            );
        }

        #[test]
        fn a_triage_issue_that_start_fails_on_is_noted_against_its_run_and_the_pass_goes_on() {
            let mut rig = Rig::new();
            let run = RunId::new(REPO, 5, 1).unwrap();
            rig.hub.issue(5, &["factory:triage"]);
            rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                5,
                LOGIN,
                &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
            );
            rig.hub.ready(6);
            rig.worker
                .inner
                .on_create(Err(WorkerError::Failed("the worker broke".into())));
            let report = rig.pass();
            assert!(
                report
                    .runs
                    .iter()
                    .any(|(r, said)| *r == run && said.contains("the worker broke")),
                "{report:?}"
            );
            // The error is the run's: the pass is not failed, goes on to the claims and holds.
            assert!(report.failed.is_none(), "{report:?}");
            assert!(rig.status().holds);
            assert_eq!(rig.claimed_issues(), vec![6]);
        }

        /// GitHub as a feedback round reads it: the hub, with one review on the pull request.
        struct Reviewed(Arc<Hub>);

        impl crate::factory::github::Tracker for Reviewed {
            fn gh(&self, args: &[String]) -> Result<String, crate::factory::github::TrackerError> {
                // The hub does not know a pull request's draft toggle: it is taken as made.
                if args.first().map(String::as_str) == Some("pr")
                    && args.get(1).map(String::as_str) == Some("ready")
                {
                    return Ok(String::new());
                }
                self.0.gh(args)
            }

            fn label_writes(&self, repo: &str) -> u64 {
                self.0.label_writes(repo)
            }

            fn pr_feedback(
                &self,
                _repo: &str,
                _pr: u64,
                _since: &str,
                _floor: &str,
                _instructors: &[String],
            ) -> Result<
                Vec<crate::factory::github::read::Feedback>,
                crate::factory::github::TrackerError,
            > {
                use crate::factory::github::read::{Feedback, FeedbackKind};
                Ok(vec![Feedback {
                    id: "review:11".into(),
                    author: "tom".into(),
                    kind: FeedbackKind::Review {
                        state: "CHANGES_REQUESTED".into(),
                    },
                    created_at: "2026-10-04T11:00:00Z".into(),
                    body: "Please rename it.".into(),
                    inline: vec![],
                    inline_unread: 0,
                }])
            }

            fn activity_since(
                &self,
                _repo: &str,
                _issue: u64,
                _since: &str,
                _instructors: &[String],
            ) -> Result<crate::factory::github::read::Activity, crate::factory::github::TrackerError>
            {
                Ok(crate::factory::github::read::Activity {
                    comments: vec![],
                    body_edit: None,
                    dropped: vec![],
                })
            }
        }

        /// Issue `issue` has its run in `pr-open` with pull request 12, as the gate leaves it.
        /// This module's [`Reviewed`] tracker puts an instructor's review on the pull request.
        pub(super) fn reviewed_pr_open(rig: &mut Rig, issue: u64) -> RunId {
            let run = RunId::new(REPO, issue, 1).unwrap();
            let write = |event: Event| {
                rig.ledger
                    .write(&run, &event, &Cause::new(CauseStep::Start, "test"))
                    .unwrap();
            };
            let note = |text: &str| write(Event::StepChanged { step: text.into() });
            let moved = |from, to| write(Event::StateChanged { from, to });
            note(&format!("approved {LABELED_AT}"));
            write(Event::Claimed {
                machine: builder_machine().to_string(),
                github_user: LOGIN.into(),
            });
            moved(State::Ready, State::Triage);
            note("launch-model opus");
            note(&format!("workspace-requested fac/{issue}-1"));
            let old = uuid::Uuid::from_u128(0xa0);
            note(&format!("workspace-created {old}"));
            note("approval-rechecked");
            write(Event::SessionLaunched {
                thread_id: uuid::Uuid::from_u128(0x5e5).to_string(),
                worktree: Some(old.to_string()),
                branch: Some(format!("fac/{issue}-1")),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: Some("Make it faster".into()),
            });
            moved(State::Triage, State::Building);
            write(Event::PrOpened {
                pr: 12,
                url: "https://github.com/rawphp/softfac/pull/12".into(),
            });
            write(Event::GateCommand {
                attempt: 1,
                command: "cargo test".into(),
                exit_code: 0,
                duration_ms: 1000,
            });
            note(&format!("gate-passed {SHA} 1"));
            for text in [
                "build-session-ended",
                "build-archiving",
                "build-archived",
                "gate-results-posted",
            ] {
                note(text);
            }
            moved(State::Building, State::PrOpen);
            rig.hub.issue(issue, &["factory:pr-open"]);
            rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
            rig.hub.lock().pulls.insert(12, format!("fac/{issue}-1"));
            run
        }

        impl crate::factory::github::Commenting for Reviewed {
            fn hide(&self, text: &str) -> String {
                text.to_owned()
            }
        }

        /// [`Rig::pass`] with the review of [`Reviewed`] on the pull request.
        fn pass_reviewed(rig: &mut Rig) -> PassReport {
            let tracker = Reviewed(rig.hub.clone());
            let world = World {
                credential: None,
                project: &rig.project,
                lease: &rig.lease,
                guard: rig.guard.as_ref(),
                tracker: &tracker,
                worker: &rig.worker,
                view: &rig.view,
                ledger: &rig.ledger,
                store: &rig.store,
                me: me(),
                shared: &rig.shared,
                book: &rig.book,
                clock: &*rig.clock,
            };
            run(&world, &mut rig.memo)
        }

        #[test]
        fn a_round_that_is_due_takes_the_last_slot_before_a_ready_issue_is_claimed() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            let run = reviewed_pr_open(&mut rig, 8);
            rig.hub.ready(5);
            let report = pass_reviewed(&mut rig);
            assert!(
                said(&report, &run)
                    .iter()
                    .any(|l| l.starts_with("feedback: Decided")),
                "the round starts: {report:?}"
            );
            assert!(rig.claimed_issues().is_empty(), "{report:?}");
            assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
        }

        #[test]
        fn a_round_under_way_takes_no_run_slot_while_it_is_carried_on() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 2);
            let run = reviewed_pr_open(&mut rig, 8);
            let first = pass_reviewed(&mut rig);
            assert!(
                said(&first, &run)
                    .iter()
                    .any(|l| l.starts_with("feedback: Decided")),
                "the round is decided: {first:?}"
            );
            // The round holds one of the two slots and is carried on; the other is free for
            // the claim, which a second slot taken for the round would have refused.
            rig.hub.ready(5);
            // A change made on GitHub is seen once the snapshot is read again.
            rig.clock.advance(SNAPSHOT_EVERY);
            let second = pass_reviewed(&mut rig);
            assert!(
                said(&second, &run)
                    .iter()
                    .any(|l| l.starts_with("feedback: Preparing")),
                "{second:?}"
            );
            assert_eq!(rig.claimed_issues(), vec![5], "{second:?}");
        }
    }

    mod the_book {
        use super::*;

        fn held(runs: u32) -> Held {
            Held {
                runs,
                gates: 0,
                ..Held::default()
            }
        }

        #[test]
        fn two_projects_never_both_take_the_last_run_slot() {
            let book = Book::default();
            let a = book.ticket(project_id());
            let b = book.ticket(other_project());
            assert!(book.begin(a, held(1)));
            assert!(book.begin(b, held(1)));
            assert!(book.take_run(a, 3));
            assert!(!book.take_run(b, 3), "the fleet holds 3 of 3");
            book.give_run(a);
            assert!(book.take_run(b, 3));
        }

        #[test]
        fn a_pass_of_a_project_forgotten_since_it_began_changes_nothing() {
            let book = Book::default();
            let ticket = book.ticket(project_id());
            assert!(book.begin(ticket, held(1)));
            book.forget(project_id());
            book.finish(ticket, held(3));
            assert!(!book.take_run(ticket, 3));
            let booking = Booking {
                book: &book,
                ticket,
                step: None,
            };
            let fleet = fleet();
            let shared = SharedSettings::default();
            let mut reserved = Reserved::sharing(&booking);
            assert!(placing::place_claim(&fleet, &shared, LOGIN, &mut reserved, &[]).is_ok());
            book.claimed(ticket, &RunId::new(REPO, 5, 1).unwrap());
            assert!(
                book.lock().counted(&fleet).is_empty(),
                "the stale pass held nothing"
            );
            assert_eq!(book.runs_free(3), 3);
        }

        /// A round of run 5, which has launched one session and recorded one placement,
        /// picks a machine of `fleet()` through the book, and the machine picked is answered.
        fn round_picked(book: &Book, ticket: Ticket) -> MachineId {
            let step = Booking {
                book,
                ticket,
                step: Some(Step {
                    run: RunId::new(REPO, 5, 1).unwrap(),
                    launches: 1,
                    placements: 1,
                    state: Some(State::PrOpen),
                }),
            };
            let picked = placing::place_run(
                &fleet(),
                &SharedSettings::default(),
                LOGIN,
                &mut Reserved::sharing(&step),
            );
            match picked {
                Ok(Target::Machine(machine)) => machine,
                other => panic!("{other:?}"),
            }
        }

        /// What the ledger of run 5 says after `round_picked`: the round recorded its machine
        /// as a second placement, and, with `given_up`, gave it up before its session started.
        fn round_recorded(machine: MachineId, given_up: bool) -> Held {
            Held {
                placing: vec![Placing {
                    run: RunId::new(REPO, 5, 1).unwrap(),
                    launches: 1,
                    session: None,
                    record: None,
                    state: Some(State::PrOpen),
                    placements: 2,
                    given_up,
                    placed: (!given_up).then_some(machine),
                }],
                ..Held::default()
            }
        }

        #[test]
        fn a_round_s_machine_given_up_before_its_session_started_is_held_no_more() {
            let book = Book::default();
            let ticket = book.ticket(project_id());
            assert!(book.begin(ticket, Held::default()));
            let machine = round_picked(&book, ticket);
            book.update(ticket, round_recorded(machine, false));
            assert_eq!(
                book.lock().counted(&fleet()).get(&machine),
                Some(&1),
                "the recorded pick is held"
            );
            book.update(ticket, round_recorded(machine, true));
            assert!(book.lock().counted(&fleet()).is_empty());
        }

        #[test]
        fn a_round_s_second_pick_replaces_its_first() {
            let book = Book::default();
            let ticket = book.ticket(project_id());
            assert!(book.begin(ticket, Held::default()));
            round_picked(&book, ticket);
            let machine = round_picked(&book, ticket);
            assert_eq!(book.lock().counted(&fleet()).get(&machine), Some(&1));
        }

        #[test]
        fn a_project_forgotten_between_its_pass_s_ticket_and_its_begin_is_not_written_back() {
            let book = Book::default();
            let ticket = book.ticket(project_id());
            book.forget(project_id());
            assert!(!book.begin(ticket, held(3)));
            assert_eq!(book.runs_free(3), 3);
        }

        #[test]
        fn only_the_passes_that_hold_the_lease_count_toward_idle() {
            let mut rig = Rig::new();
            rig.lease = LeaseState::HeldBy {
                machine: builder_machine(),
                generation: 4,
            };
            rig.guard = Box::new(Lost);
            rig.hub.fail("git/ref/heads/main", 4);
            for _ in 0..3 {
                rig.pass();
            }
            rig.lease = LeaseState::Held { generation: 5 };
            rig.guard = Box::new(AlwaysHeld(5));
            rig.pass();
            let status = rig.status();
            assert!(status.holds);
            assert_eq!(status.idle, None, "one failed pass that held the lease");
        }

        #[test]
        fn an_orphan_whose_archive_failed_is_tried_again_next_pass() {
            let mut rig = Rig::new();
            let run = rig.run_in(4, 1, State::Building);
            rig.ledger
                .write(
                    &run,
                    &Event::Finished {
                        outcome: crate::factory::ledger::events::Outcome::PrOpen,
                        total_ms: 0,
                        gate_attempts: 0,
                        review_cycles: None,
                        pr_url: None,
                        pr_end: None,
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
            let orphan = WorkspaceId(uuid::Uuid::from_u128(0x44));
            rig.view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .workspace(Record {
                    owner: builder_machine(),
                    version: 1,
                    deleted: false,
                    body: Workspace {
                        id: orphan,
                        project: project_id(),
                        name: "fac/4-1".into(),
                        branch: "fac/4-1".into(),
                        base: "main".into(),
                        setup: None,
                    },
                })
                .build();
            // The finished run's sweep and the orphan's archive both meet the link down.
            for _ in 0..2 {
                rig.worker
                    .inner
                    .on_archive(Err(WorkerError::Unreachable("the link went down".into())));
            }
            let first = rig.pass();
            assert!(first.archived.is_empty());
            let second = rig.pass();
            assert_eq!(second.archived, vec![orphan]);
        }

        #[test]
        fn a_config_that_does_not_load_has_the_known_secrets_hidden_in_its_idle_reason() {
            let mut rig = Rig::new();
            rig.tracker = Hiding::new(
                rig.hub.clone(),
                Arc::new(|text: &str| text.replace("s3cr3t", "***")),
            );
            rig.hub.lock().config = format!("{CONFIG}  autonomy: s3cr3t\n");
            rig.pass();
            let idle = rig.status().idle.unwrap_or_default();
            assert!(!idle.is_empty());
            assert!(!idle.contains("s3cr3t"), "{idle}");
        }

        // ----- the score -----

        /// A claim that is made: its slot taken and its grant stamped.
        fn claim_slot(book: &Book, ticket: Ticket, max: u32) -> bool {
            let taken = book.take_run(ticket, max);
            if taken {
                book.grant(ticket);
            }
            taken
        }

        fn pid(n: u128) -> ProjectId {
            ProjectId(uuid::Uuid::from_u128(n))
        }

        fn claimant(n: u128, priority: Priority, runs: u32, granted: Option<u64>) -> Claimant {
            Claimant {
                project: pid(n),
                priority,
                runs,
                granted,
            }
        }

        #[test]
        fn a_project_below_its_share_has_the_stronger_claim() {
            // (runs + 1) * the other's weight against the other's (runs + 1) * its own.
            let high = claimant(2, Priority::High, 1, Some(1));
            let normal = claimant(1, Priority::Normal, 1, Some(2));
            assert!(stronger(&high, &normal), "2/4 against 2/2");
            assert!(!stronger(&normal, &high));
            let low = claimant(3, Priority::Low, 0, None);
            assert!(
                stronger(&low, &normal),
                "1/1 against 2/2 ties, fewer runs wins"
            );
            assert!(!stronger(&normal, &low));
        }

        #[test]
        fn a_tie_goes_to_fewer_runs_then_the_least_recently_granted_then_the_lower_id() {
            // High with 1 run and Normal with none are level at 1/2.
            let high = claimant(1, Priority::High, 1, Some(5));
            let normal = claimant(2, Priority::Normal, 0, Some(9));
            assert!(stronger(&normal, &high));
            assert!(!stronger(&high, &normal));

            let never = claimant(2, Priority::Normal, 1, None);
            let early = claimant(1, Priority::Normal, 1, Some(3));
            let late = claimant(0, Priority::Normal, 1, Some(4));
            assert!(stronger(&never, &early), "never granted is the oldest");
            assert!(stronger(&never, &late));
            assert!(stronger(&early, &late), "the smaller grant is the older");
            assert!(!stronger(&late, &early));

            let low_id = claimant(1, Priority::Normal, 1, Some(3));
            let high_id = claimant(2, Priority::Normal, 1, Some(3));
            assert!(stronger(&low_id, &high_id));
            assert!(!stronger(&high_id, &low_id));
            assert!(!stronger(&low_id, &low_id), "never stronger than itself");
        }

        #[test]
        fn the_score_does_not_overflow_at_the_most_runs() {
            let most = claimant(1, Priority::Low, u32::MAX, None);
            let none = claimant(2, Priority::High, 0, None);
            assert!(stronger(&none, &most));
            assert!(!stronger(&most, &none));
        }

        fn shared_with(list: &[(u128, Priority)]) -> SharedSettings {
            let mut shared = SharedSettings::default();
            for (n, priority) in list {
                shared.project_factory.insert(
                    pid(*n),
                    ProjectFactory {
                        on: true,
                        logins: vec![format!("login-{n}")],
                        priority: *priority,
                        ..Default::default()
                    },
                );
            }
            shared
        }

        /// The runs each of `list` holds once `slots` slots were given out one at a time, each
        /// to the strongest of the projects, which always have work.
        fn shares(slots: u32, list: &[(u128, Priority)]) -> Vec<u32> {
            let shared = shared_with(list);
            let book = Book::default();
            let tickets: Vec<Ticket> = list.iter().map(|(n, _)| book.ticket(pid(*n))).collect();
            for ticket in &tickets {
                assert!(book.begin(*ticket, held(0)));
            }
            for _ in 0..slots {
                let at = strongest(&book, &shared, list);
                assert!(claim_slot(&book, tickets[at], slots));
            }
            let state = book.lock();
            list.iter()
                .map(|(n, _)| state.held.get(&pid(*n)).map_or(0, |h| h.runs))
                .collect()
        }

        /// The index in `list` of the project with the strongest claim now.
        fn strongest(book: &Book, shared: &SharedSettings, list: &[(u128, Priority)]) -> usize {
            let state = book.lock();
            let all: Vec<Claimant> = list
                .iter()
                .map(|(n, _)| state.claimant(pid(*n), shared))
                .collect();
            let mut best = 0;
            for at in 1..all.len() {
                if stronger(&all[at], &all[best]) {
                    best = at;
                }
            }
            best
        }

        #[test]
        fn high_normal_and_low_share_slots_four_to_two_to_one() {
            use Priority::{High, Low, Normal};
            let list = [(1, High), (2, Normal), (3, Low)];
            assert_eq!(shares(3, &list), vec![2, 1, 0]);
            assert_eq!(shares(5, &list), vec![3, 1, 1]);
            assert_eq!(shares(6, &list), vec![3, 2, 1]);
            assert_eq!(shares(10, &list), vec![6, 3, 1]);
        }

        #[test]
        fn a_low_project_with_the_lowest_id_does_not_take_the_first_slot_from_high() {
            use Priority::{High, Low, Normal};
            assert_eq!(
                shares(1, &[(1, Low), (2, High), (3, Normal)]),
                vec![0, 1, 0]
            );
        }

        #[test]
        fn high_two_normals_and_low_share_slots() {
            use Priority::{High, Low, Normal};
            let list = [(1, High), (2, Normal), (3, Normal), (4, Low)];
            assert_eq!(shares(6, &list), vec![3, 1, 1, 1]);
            assert_eq!(shares(10, &list), vec![5, 2, 2, 1]);
            let list = [(4, Low), (3, Normal), (2, Normal), (1, High)];
            assert_eq!(shares(6, &list), vec![1, 1, 1, 3]);
            assert_eq!(shares(10, &list), vec![1, 2, 2, 5]);
        }

        #[test]
        fn four_normals_on_six_slots_give_two_of_them_two_runs_and_two_of_them_one() {
            use Priority::Normal;
            let mut runs = shares(6, &[(1, Normal), (2, Normal), (3, Normal), (4, Normal)]);
            runs.sort_unstable();
            assert_eq!(runs, vec![1, 1, 2, 2]);
        }

        #[test]
        fn the_extra_slot_of_two_normals_alternates_between_them() {
            use Priority::Normal;
            let list = [(1, Normal), (2, Normal)];
            let shared = shared_with(&list);
            let book = Book::default();
            let tickets = [book.ticket(pid(1)), book.ticket(pid(2))];
            for ticket in tickets {
                assert!(book.begin(ticket, held(0)));
            }
            let runs = |n: u128| book.lock().held[&pid(n)].runs;
            for _ in 0..3 {
                let at = strongest(&book, &shared, &list);
                assert!(claim_slot(&book, tickets[at], 3));
            }
            assert_eq!((runs(1), runs(2)), (2, 1));
            let mut extra = vec![];
            for _ in 0..6 {
                // The project with two runs finishes one, and the slot is claimed again.
                let two = if runs(1) == 2 { 0 } else { 1 };
                book.give_run(tickets[two]);
                let at = strongest(&book, &shared, &list);
                assert!(claim_slot(&book, tickets[at], 3));
                extra.push(at);
                assert_eq!(runs(1) + runs(2), 3);
            }
            assert_eq!(extra, vec![1, 0, 1, 0, 1, 0], "{extra:?}");
        }

        #[test]
        fn a_grant_stamps_the_project_and_taking_a_slot_does_not() {
            let book = Book::default();
            let a = book.ticket(pid(1));
            assert!(book.begin(a, held(0)));
            assert!(book.take_run(a, 5));
            assert_eq!(book.lock().granted.get(&pid(1)), None);
            book.grant(a);
            assert_eq!(book.lock().granted.get(&pid(1)), Some(&1));
            book.grant(a);
            assert_eq!(book.lock().granted.get(&pid(1)), Some(&2));
            // A stale ticket stamps nothing.
            book.forget(pid(1));
            book.grant(a);
            assert_eq!(book.lock().granted.get(&pid(1)), None);
        }

        // ----- waiting -----

        /// X (id 1) with the runs it holds, Y (id 2) waiting from pass 7, both Normal.
        fn x_and_a_waiting_y(x_runs: u32) -> (Book, Ticket, Ticket, SharedSettings) {
            let book = Book::default();
            let x = book.ticket(pid(1));
            let y = book.ticket(pid(2));
            assert!(book.begin(x, held(x_runs)));
            assert!(book.begin(y, held(0)));
            book.wait(y, 7, "rawphp", "why");
            let shared = shared_with(&[(1, Priority::Normal), (2, Priority::Normal)]);
            (book, x, y, shared)
        }

        fn names(book: &Book, ticket: Ticket, shared: &SharedSettings) -> Vec<(String, String)> {
            book.stronger_waiting(ticket, shared)
        }

        #[test]
        fn a_waiting_project_is_named_to_a_rival_it_is_stronger_than() {
            let (book, x, y, shared) = x_and_a_waiting_y(2);
            assert_eq!(
                names(&book, x, &shared),
                vec![("rawphp".to_owned(), "why".to_owned())]
            );
            assert!(names(&book, y, &shared).is_empty(), "never itself");
            assert_eq!(book.waiting_pass(pid(2)), Some(7));
        }

        #[test]
        fn a_waiting_project_that_is_not_stronger_is_not_named() {
            // X holds nothing and Y nothing: a tie goes to the lower id, X.
            let (book, x, _, shared) = x_and_a_waiting_y(0);
            assert!(names(&book, x, &shared).is_empty());
        }

        #[test]
        fn a_priority_decides_who_is_named() {
            // Both hold nothing: a tie goes to X, the lower id, unless Y is High.
            let (book, x, _, mut shared) = x_and_a_waiting_y(0);
            shared.project_factory.get_mut(&pid(2)).unwrap().priority = Priority::Low;
            assert_eq!(names(&book, x, &shared).len(), 0);
            shared.project_factory.get_mut(&pid(2)).unwrap().priority = Priority::High;
            assert_eq!(names(&book, x, &shared).len(), 1);
        }

        #[test]
        fn a_project_stops_waiting_when_it_says_so_is_forgotten_or_has_a_stale_ticket() {
            let (book, x, y, shared) = x_and_a_waiting_y(2);
            book.stop_waiting(y);
            assert_eq!(book.waiting_pass(pid(2)), None);
            assert!(names(&book, x, &shared).is_empty());

            book.wait(y, 8, "rawphp", "why");
            assert_eq!(book.waiting_pass(pid(2)), Some(8));
            book.forget(pid(2));
            assert_eq!(book.waiting_pass(pid(2)), None);
            // The ticket is stale now: it neither sets nor clears a mark.
            book.wait(y, 9, "rawphp", "why");
            assert_eq!(book.waiting_pass(pid(2)), None);
            let fresh = book.ticket(pid(2));
            book.wait(fresh, 10, "rawphp", "why");
            book.stop_waiting(y);
            assert_eq!(
                book.waiting_pass(pid(2)),
                Some(10),
                "a stale stop does nothing"
            );
            // A stale ticket asks of nobody.
            assert!(names(&book, y, &shared).is_empty());
        }

        #[test]
        fn forgetting_a_project_drops_its_grant_and_what_others_saw_of_it() {
            let (book, x, y, _) = x_and_a_waiting_y(2);
            assert!(claim_slot(&book, y, 9));
            book.passed(x);
            assert!(book.lock().granted.contains_key(&pid(2)));
            book.forget(pid(2));
            let state = book.lock();
            assert!(!state.granted.contains_key(&pid(2)));
            assert!(state.seen.values().all(|seen| !seen.contains_key(&pid(2))));
            drop(state);
            book.forget(pid(1));
            assert!(book.lock().seen.is_empty());
        }

        #[test]
        fn a_mark_that_stays_the_same_across_two_passes_of_a_rival_stops_counting() {
            let (book, x, y, shared) = x_and_a_waiting_y(2);
            assert_eq!(names(&book, x, &shared).len(), 1);
            book.passed(x);
            assert_eq!(names(&book, x, &shared).len(), 1, "one pass is not enough");
            book.passed(x);
            assert!(
                names(&book, x, &shared).is_empty(),
                "two passes of one mark"
            );
            // Y's next pass sets a new mark, which counts again.
            book.wait(y, 8, "rawphp", "why");
            assert_eq!(names(&book, x, &shared).len(), 1);
            book.passed(x);
            assert_eq!(names(&book, x, &shared).len(), 1);
            book.passed(x);
            assert!(names(&book, x, &shared).is_empty());
        }

        #[test]
        fn an_expired_mark_is_ignored_by_the_rival_that_saw_it_and_not_by_another() {
            let (book, x, _, mut shared) = x_and_a_waiting_y(2);
            let z = book.ticket(pid(3));
            assert!(book.begin(z, held(2)));
            shared
                .project_factory
                .insert(pid(3), shared.project_factory[&pid(1)].clone());
            book.passed(x);
            book.passed(x);
            assert!(names(&book, x, &shared).is_empty());
            assert_eq!(names(&book, z, &shared).len(), 1);
        }
    }
    mod the_book_and_the_lease {
        use super::*;

        /// Holds the lease, and on its first check has the service stop the project: the
        /// project is forgotten in the book, as `serve` does after it releases the lease.
        struct ForgetsOnCheck {
            book: Arc<Book>,
            forgot: AtomicBool,
        }

        impl Guard for ForgetsOnCheck {
            fn check(&self) -> Result<u64, LeaseLost> {
                if !self.forgot.swap(true, Ordering::SeqCst) {
                    self.book.forget(project_id());
                }
                Ok(1)
            }
        }

        #[test]
        fn a_project_stopped_after_its_pass_checked_the_lease_is_not_written_back_to_the_book() {
            let mut rig = Rig::new();
            rig.run_in(3, 1, State::Building);
            rig.hub.issue(3, &["factory:building"]);
            let book = Arc::new(Book::default());
            let guard = ForgetsOnCheck {
                book: book.clone(),
                forgot: AtomicBool::new(false),
            };
            let world = World {
                credential: None,
                project: &rig.project,
                lease: &rig.lease,
                guard: &guard,
                tracker: &rig.tracker,
                worker: &rig.worker,
                view: &rig.view,
                ledger: &rig.ledger,
                store: &rig.store,
                me: me(),
                shared: &rig.shared,
                book: &book,
                clock: &*rig.clock,
            };
            let report = run(&world, &mut rig.memo);
            assert!(report.lease_lost, "{report:?}");
            assert_eq!(book.runs_free(3), 3, "the stopped project holds nothing");
        }

        #[test]
        fn a_pass_that_does_not_hold_the_lease_starts_the_count_of_failed_passes_again() {
            let mut rig = Rig::new();
            rig.hub.fail("git/ref/heads/main", 2);
            rig.pass();
            rig.pass();
            // A pass that reads GitHub well and does not hold the lease.
            rig.lease = LeaseState::HeldBy {
                machine: builder_machine(),
                generation: 4,
            };
            rig.guard = Box::new(Lost);
            rig.pass();
            rig.lease = LeaseState::Held { generation: 5 };
            rig.guard = Box::new(AlwaysHeld(5));
            rig.hub.fail("git/ref/heads/main", 1);
            rig.pass();
            assert_eq!(
                rig.status().idle,
                None,
                "one failed pass since the not-holding one"
            );
        }
    }

    mod sharing_the_fleet {
        use super::*;

        const RIVAL: &str = "rawphp";

        fn held(runs: u32) -> Held {
            Held {
                runs,
                gates: 0,
                ..Held::default()
            }
        }

        fn on(login: &str, priority: Priority) -> ProjectFactory {
            ProjectFactory {
                on: true,
                logins: vec![login.into()],
                priority,
                ..Default::default()
            }
        }

        /// The builder holds `logins`, and is the only machine.
        fn builder_holding(rig: &mut Rig, logins: &[&str]) {
            rig.view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), 0))
                .held(
                    builder_machine(),
                    MachineHeld {
                        logins: logins.iter().map(|l| (*l).to_owned()).collect(),
                        skill: true,
                        ..Default::default()
                    },
                )
                .build();
        }

        /// `project` holds `runs` in the book and waits since its pass `pass`, as `name`.
        fn waits(rig: &mut Rig, project: ProjectId, priority: Priority, runs: u32, name: &str) {
            rig.shared
                .project_factory
                .insert(project, on(RIVAL, priority));
            rig.book.seed(project, held(runs));
            let ticket = rig.book.ticket(project);
            rig.book.wait(ticket, 7, RIVAL, name);
        }

        /// A second project's rig on the same book, claiming as `LOGIN`.
        fn rival_rig(x: &Rig) -> Rig {
            let mut y = Rig::new();
            y.project.id = other_project();
            y.shared
                .project_factory
                .insert(other_project(), on(LOGIN, Priority::Normal));
            y.book = x.book.clone();
            y
        }

        /// `project`'s name in `rig`'s settings.
        fn named(rig: &mut Rig, project: ProjectId, name: &str) {
            rig.shared.projects.push(foundry_proto::settings::Project {
                id: project,
                name: name.into(),
                repo: REPO.into(),
            });
        }

        /// The pass number of the status `rig`'s pass of `project` wrote last.
        fn status_pass(rig: &Rig, project: ProjectId) -> u64 {
            rig.store
                .lock()
                .unwrap()
                .statuses(project)
                .unwrap()
                .into_iter()
                .find(|(writer, _)| *writer == me())
                .map(|(_, status)| status.pass)
                .expect("a status")
        }

        fn granted(rig: &Rig, project: ProjectId) -> Option<u64> {
            rig.book.lock().granted.get(&project).copied()
        }

        #[test]
        fn a_run_that_finishes_frees_a_slot_the_waiting_project_claims_and_the_finisher_does_not() {
            let mut x = Rig::new();
            let mut runs = Vec::new();
            for n in [3, 4, 5] {
                runs.push(x.run_in(n, 1, State::Building));
                x.hub.issue(n, &["factory:building"]);
            }
            x.hub.ready(9);
            x.shared
                .project_factory
                .insert(other_project(), on(LOGIN, Priority::Normal));
            let mut y = rival_rig(&x);
            named(&mut y, other_project(), "Y");
            y.hub.ready(5);
            // The fleet is full: X waits for a slot, and so does Y.
            x.pass();
            let report = y.pass();
            assert!(y.claimed_issues().is_empty(), "{report:?}");
            assert!(y.book.waiting_pass(other_project()).is_some());

            // A run of X finishes, which frees a slot.
            x.ledger
                .write(
                    &runs[2],
                    &Event::Finished {
                        outcome: crate::factory::ledger::events::Outcome::PrOpen,
                        total_ms: 0,
                        gate_attempts: 0,
                        review_cycles: None,
                        pr_url: None,
                        pr_end: None,
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
            let report = x.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(x.claimed_issues().is_empty(), "{:?}", x.claimed_issues());
            assert_eq!(
                waiting_reason(&report, 9).as_deref(),
                Some("waiting behind Y")
            );
            assert_eq!(x.book.runs_free(3), 1, "the slot is still free for Y");

            let report = y.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(y.claimed_issues(), vec![5]);
            assert_eq!(x.book.runs_free(3), 0);
        }

        #[test]
        fn a_claim_that_placement_refuses_stamps_no_grant_and_one_that_is_made_does() {
            let mut x = Rig::new();
            x.hub.ready(5);
            x.view = StoreView::builder().online(me()).build();
            x.pass();
            assert!(x.claimed_issues().is_empty());
            assert_eq!(
                granted(&x, project_id()),
                None,
                "a refused claim is no grant"
            );
            builder_holding(&mut x, &[LOGIN]);
            x.pass();
            assert_eq!(x.claimed_issues(), vec![5]);
            assert_eq!(granted(&x, project_id()), Some(1));
        }

        #[test]
        fn a_claim_that_reuses_its_own_triage_slot_is_not_held_back_for_a_waiting_project() {
            let mut x = Rig::new();
            x.fleet_settings(|f| f.max_runs = 1);
            x.hub.ready(5);
            x.run_in(5, 1, State::Triage);
            waits(&mut x, other_project(), Priority::High, 0, "Y");
            builder_holding(&mut x, &[LOGIN, RIVAL]);
            let report = x.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let reason = waiting_reason(&report, 5).unwrap_or_default();
            assert!(
                !reason.contains("waiting behind") && !reason.contains("kept for"),
                "{report:?}"
            );
        }

        #[test]
        fn a_machine_kept_for_an_earlier_issue_does_not_hold_back_a_claim_that_reuses_its_own_slot()
        {
            // Issue 4 takes a new slot and finds the one machine kept for Y. Issue 5 reuses the
            // slot of its own cut-short triage run, so nothing is kept from it.
            let mut x = Rig::new();
            x.hub.ready(4);
            x.hub.ready(5);
            x.run_in(5, 1, State::Triage);
            waits(&mut x, other_project(), Priority::High, 0, "Y");
            builder_holding(&mut x, &[LOGIN, RIVAL]);
            let report = x.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(
                waiting_reason(&report, 4).as_deref(),
                Some("waiting behind Y")
            );
            assert_eq!(x.claimed_issues(), vec![5], "{report:?}");
        }

        #[test]
        fn a_refusal_of_a_claim_that_reuses_its_own_slot_does_not_replace_the_reason_kept_for_later_issues()
         {
            // The one machine is kept for Y and full. Issue 4 waits behind Y; issue 5, which
            // nothing is kept from, is refused for the limit; issue 6 still waits behind Y.
            let mut x = Rig::new();
            for n in [4, 5, 6] {
                x.hub.ready(n);
            }
            x.run_in(5, 1, State::Triage);
            waits(&mut x, other_project(), Priority::High, 0, "Y");
            x.view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), 8))
                .held(
                    builder_machine(),
                    MachineHeld {
                        logins: vec![LOGIN.into(), RIVAL.into()],
                        skill: true,
                        ..Default::default()
                    },
                )
                .build();
            let report = x.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(x.claimed_issues().is_empty(), "{report:?}");
            assert!(
                waiting_reason(&report, 5).is_some_and(|r| r.contains("no machine")),
                "{report:?}"
            );
            for n in [4, 6] {
                assert_eq!(
                    waiting_reason(&report, n).as_deref(),
                    Some("waiting behind Y"),
                    "{report:?}"
                );
            }
        }

        #[test]
        fn a_refusal_of_a_claim_that_reuses_its_own_slot_that_comes_first_is_not_kept_for_later_issues()
         {
            // Issue 4 reuses its own slot and is refused for the limit; issue 5 takes a new
            // slot and finds the machine kept for Y.
            let mut x = Rig::new();
            for n in [4, 5] {
                x.hub.ready(n);
            }
            x.run_in(4, 1, State::Triage);
            waits(&mut x, other_project(), Priority::High, 0, "Y");
            x.view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), 8))
                .held(
                    builder_machine(),
                    MachineHeld {
                        logins: vec![LOGIN.into(), RIVAL.into()],
                        skill: true,
                        ..Default::default()
                    },
                )
                .build();
            let report = x.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(
                waiting_reason(&report, 4).is_some_and(|r| r.contains("no machine")),
                "{report:?}"
            );
            assert_eq!(
                waiting_reason(&report, 5).as_deref(),
                Some("waiting behind Y"),
                "{report:?}"
            );
        }

        #[test]
        fn an_issue_kept_as_blocked_from_an_earlier_read_does_not_make_the_project_wait_for_a_slot()
        {
            let mut x = Rig::new();
            x.fleet_settings(|f| f.max_runs = 1);
            x.hub.ready(5);
            x.hub.issue(2, &[]);
            x.hub.edit(5, |issue| issue.linked = vec![2]);
            x.pass();
            assert!(x.claimed_issues().is_empty());
            assert_eq!(x.book.waiting_pass(project_id()), None);

            // Another project takes the one slot; issue 5 is unchanged and was read just now.
            x.book.seed(other_project(), held(1));
            x.clock.advance(Duration::from_secs(30));
            let report = x.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
            assert_eq!(x.book.waiting_pass(project_id()), None, "{report:?}");
        }

        #[test]
        fn an_issue_edited_since_its_blocked_read_counts_as_unblocked_when_no_slot_is_free() {
            let mut x = Rig::new();
            x.fleet_settings(|f| f.max_runs = 1);
            x.hub.ready(5);
            x.hub.issue(2, &[]);
            x.hub.edit(5, |issue| issue.linked = vec![2]);
            x.pass();
            x.hub
                .edit(5, |issue| issue.updated_at = "2026-10-04T10:30:00Z".into());
            x.book.seed(other_project(), held(1));
            x.clock.advance(SNAPSHOT_EVERY);
            let report = x.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
            assert!(x.book.waiting_pass(project_id()).is_some(), "{report:?}");
        }

        #[test]
        fn an_issue_whose_kept_verdict_has_lapsed_counts_as_unblocked_when_no_slot_is_free() {
            let mut x = Rig::new();
            x.fleet_settings(|f| f.max_runs = 1);
            x.hub.ready(5);
            x.hub.issue(2, &[]);
            x.hub.edit(5, |issue| issue.linked = vec![2]);
            x.pass();
            x.book.seed(other_project(), held(1));
            x.clock.advance(BLOCKERS_EVERY);
            let report = x.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
            assert!(x.book.waiting_pass(project_id()).is_some(), "{report:?}");
        }

        #[test]
        fn a_claim_that_reuses_its_own_slot_waits_behind_a_refusal_that_kept_no_machine() {
            // Issue 4 is refused for the limits, with no machine kept. Issue 5 reuses its own
            // slot and waits with that reason, its blockers left unread: it is blocked by #2,
            // which it would say had it been read and placed again.
            let mut x = Rig::new();
            x.hub.ready(4);
            x.hub.ready(5);
            x.hub.issue(2, &[]);
            x.hub.edit(5, |issue| issue.linked = vec![2]);
            x.run_in(5, 1, State::Triage);
            x.view = StoreView::builder().online(me()).build();
            let report = x.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(x.claimed_issues().is_empty(), "{report:?}");
            let refused = waiting_reason(&report, 4).unwrap_or_default();
            assert!(refused.contains("no machine"), "{report:?}");
            assert_eq!(waiting_reason(&report, 5), Some(refused), "{report:?}");
        }

        /// A claim that placement gave a machine and that still did not claim leaves no mark:
        /// keeping machines back for its project would not help it. Each case starts marked,
        /// so the pass must clear the mark, not only leave it unset.
        #[test]
        fn a_ready_issue_whose_claim_is_refused_or_fails_does_not_make_the_project_wait() {
            // Refused: the label was set by someone who is not an instructor. Abandoned shares
            // this arm of the claim.
            let mut refused = Rig::new();
            refused.hub.ready(5);
            refused.hub.lock().config = CONFIG.replace("[tom]", "[ann]");
            let ticket = refused.book.ticket(project_id());
            refused.book.wait(ticket, 1, LOGIN, "X");
            let report = refused.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(refused.claimed_issues().is_empty(), "{report:?}");
            assert_eq!(refused.book.waiting_pass(project_id()), None, "{report:?}");

            // Fails: an older run's gate checkout has no gate request the pass sees, and the
            // claim, which reads the checkout, refuses to touch it. The pass goes on.
            let mut fails = Rig::new();
            let older = fails.run_in(5, 1, State::Building);
            fails
                .ledger
                .write(
                    &older,
                    &Event::GateCheckout {
                        attempt: 1,
                        dir: "/gate".into(),
                        sha: SHA.into(),
                        base_sha: SHA.into(),
                    },
                    &Cause::new(CauseStep::Gate, "test"),
                )
                .unwrap();
            fails.hub.ready(5);
            let ticket = fails.book.ticket(project_id());
            fails.book.wait(ticket, 1, LOGIN, "X");
            let report = fails.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(fails.claimed_issues().is_empty(), "{report:?}");
            assert!(
                waiting_reason(&report, 5).is_some_and(|r| r.contains("is running")),
                "{report:?}"
            );
            assert_eq!(fails.book.waiting_pass(project_id()), None, "{report:?}");
        }

        /// An issue assigned to a person is skipped on every pass. Were that a waiting mark, it
        /// would be set again each pass, never expire, and keep every rival off the machines
        /// that list the project's login while the project never used one.
        #[test]
        fn a_ready_issue_whose_claim_is_skipped_does_not_make_the_project_wait() {
            let mut x = Rig::new();
            x.hub.ready(5);
            x.hub
                .edit(5, |issue| issue.assignees = vec!["someone".into()]);
            let ticket = x.book.ticket(project_id());
            x.book.wait(ticket, 1, LOGIN, "X");
            let report = x.pass();
            assert!(x.claimed_issues().is_empty());
            assert!(
                waiting_reason(&report, 5).is_some_and(|r| r.contains("already assigned")),
                "{report:?}"
            );
            assert_eq!(x.book.waiting_pass(project_id()), None, "{report:?}");
        }

        #[test]
        fn the_pass_asks_again_before_each_claim_since_its_own_runs_grow() {
            // X, the lower id, ties Y at nothing held and may claim; with one held it may not.
            let mut x = Rig::new();
            x.hub.ready(9);
            x.hub.ready(10);
            waits(&mut x, other_project(), Priority::Normal, 0, "Y");
            builder_holding(&mut x, &[LOGIN, RIVAL]);
            let report = x.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(x.claimed_issues(), vec![9]);
            assert_eq!(
                waiting_reason(&report, 10).as_deref(),
                Some("waiting behind Y")
            );
        }

        #[test]
        fn a_waiting_project_is_named_by_its_name_and_its_mark_is_its_passs_number() {
            let mut x = Rig::new();
            for n in [3, 4] {
                x.run_in(n, 1, State::Building);
                x.hub.issue(n, &["factory:building"]);
            }
            x.hub.ready(9);
            named(&mut x, project_id(), "Xname");
            x.shared
                .project_factory
                .insert(other_project(), on(LOGIN, Priority::Normal));
            let mut y = rival_rig(&x);
            named(&mut y, other_project(), "Yname");
            y.fleet_settings(|f| f.max_runs = 0);
            y.hub.ready(5);

            y.pass();
            let first = y.book.waiting_pass(other_project());
            assert_eq!(first, Some(status_pass(&y, other_project())));
            y.pass();
            let second = y.book.waiting_pass(other_project());
            assert_eq!(second, Some(status_pass(&y, other_project())));
            assert!(second > first, "{first:?} {second:?}");

            let report = x.pass();
            assert_eq!(
                waiting_reason(&report, 9).as_deref(),
                Some("waiting behind Yname")
            );
            assert_eq!(
                x.book.waiting_pass(project_id()),
                Some(status_pass(&x, project_id()))
            );
            assert_eq!(x.book.lock().waiting[&project_id()].name, "Xname");
            // A project the settings do not name is waiting as its repo.
            let mut z = Rig::new();
            z.hub.ready(5);
            z.fleet_settings(|f| f.max_runs = 0);
            z.pass();
            assert_eq!(z.book.lock().waiting[&project_id()].name, REPO);
        }

        #[test]
        fn a_machine_that_holds_only_the_claimers_login_is_free_to_it_whoever_waits() {
            let mut x = Rig::new();
            x.hub.ready(9);
            waits(&mut x, other_project(), Priority::High, 0, "Y");
            builder_holding(&mut x, &[LOGIN]);
            let report = x.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(x.claimed_issues(), vec![9]);
        }

        #[test]
        fn a_mark_that_stops_changing_holds_a_project_back_for_two_of_its_passes() {
            let mut x = Rig::new();
            x.hub.ready(9);
            waits(&mut x, other_project(), Priority::High, 0, "Y");
            builder_holding(&mut x, &[LOGIN, RIVAL]);
            for _ in 0..2 {
                let report = x.pass();
                assert_eq!(
                    waiting_reason(&report, 9).as_deref(),
                    Some("waiting behind Y")
                );
                assert!(x.claimed_issues().is_empty());
            }
            let report = x.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(x.claimed_issues(), vec![9], "the mark no longer holds it");
        }

        #[test]
        fn a_mark_that_is_set_again_holds_a_project_back_again() {
            let mut x = Rig::new();
            x.hub.ready(9);
            waits(&mut x, other_project(), Priority::High, 0, "Y");
            builder_holding(&mut x, &[LOGIN, RIVAL]);
            x.pass();
            x.pass();
            let ticket = x.book.ticket(other_project());
            x.book.wait(ticket, 8, RIVAL, "Y");
            let report = x.pass();
            assert_eq!(
                waiting_reason(&report, 9).as_deref(),
                Some("waiting behind Y")
            );
            assert!(x.claimed_issues().is_empty());
        }

        #[test]
        fn every_project_that_is_waited_behind_is_named() {
            let mut x = Rig::new();
            x.hub.ready(9);
            waits(&mut x, other_project(), Priority::High, 0, "Y");
            waits(
                &mut x,
                ProjectId(uuid::Uuid::from_u128(0x7003)),
                Priority::High,
                0,
                "Z",
            );
            builder_holding(&mut x, &[LOGIN, RIVAL]);
            let report = x.pass();
            assert_eq!(
                waiting_reason(&report, 9).as_deref(),
                Some("waiting behind Y, Z")
            );
        }

        #[test]
        fn a_machine_refused_for_another_reason_puts_the_kept_for_in_the_list() {
            let mut x = Rig::new();
            x.hub.ready(9);
            x.hub.ready(10);
            waits(&mut x, other_project(), Priority::High, 0, "Y");
            let second = MachineId(uuid::Uuid::from_u128(0x3));
            x.shared.machines.push(Machine {
                id: second,
                name: "second".into(),
                address: String::new(),
                key: String::new(),
            });
            x.shared.limits.insert(second, limits(1));
            let held_by = |logins: &[&str]| MachineHeld {
                logins: logins.iter().map(|l| (*l).to_owned()).collect(),
                skill: true,
                ..Default::default()
            };
            x.view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .online(second)
                .sample(sample(builder_machine(), 0))
                .sample(sample(second, 1))
                .held(builder_machine(), held_by(&[LOGIN, RIVAL]))
                .held(second, held_by(&[LOGIN]))
                .build();
            let report = x.pass();
            let reason =
                "no machine can take it now: builder: kept for Y; second: sessions 1 at limit 1";
            assert_eq!(waiting_reason(&report, 9).as_deref(), Some(reason));
            assert_eq!(waiting_reason(&report, 10).as_deref(), Some(reason));
            assert!(x.claimed_issues().is_empty());
        }

        #[test]
        fn a_project_with_a_ready_issue_left_for_a_slot_or_a_machine_is_waiting() {
            let mut slot = Rig::new();
            slot.fleet_settings(|f| f.max_runs = 1);
            slot.book.seed(other_project(), held(1));
            slot.hub.ready(5);
            slot.pass();
            assert!(slot.book.waiting_pass(project_id()).is_some());

            let mut machine = Rig::new();
            machine.view = StoreView::builder().online(me()).build();
            machine.hub.ready(5);
            machine.pass();
            assert!(machine.book.waiting_pass(project_id()).is_some());
        }

        #[test]
        fn a_project_that_claims_all_it_has_is_not_waiting() {
            let mut x = Rig::new();
            x.hub.ready(5);
            let ticket = x.book.ticket(project_id());
            x.book.wait(ticket, 1, LOGIN, "X");
            x.pass();
            assert_eq!(x.claimed_issues(), vec![5]);
            assert_eq!(x.book.waiting_pass(project_id()), None);
        }

        #[test]
        fn a_paused_project_and_a_paused_fleet_are_never_waiting() {
            for fleet in [false, true] {
                let mut x = Rig::new();
                x.hub.ready(5);
                if fleet {
                    x.fleet_settings(|f| f.paused = true);
                } else {
                    x.project_settings(|p| p.paused = true);
                }
                let ticket = x.book.ticket(project_id());
                x.book.wait(ticket, 1, LOGIN, "X");
                let report = x.pass();
                assert!(x.claimed_issues().is_empty());
                assert!(waiting_reason(&report, 5).is_some(), "{report:?}");
                assert_eq!(x.book.waiting_pass(project_id()), None, "fleet {fleet}");
            }
        }

        #[test]
        fn a_project_whose_ready_issues_are_all_blocked_is_never_waiting() {
            let mut x = Rig::new();
            x.hub.issue(4, &[]);
            x.hub.ready(5);
            x.hub.edit(5, |issue| issue.linked = vec![4]);
            let ticket = x.book.ticket(project_id());
            x.book.wait(ticket, 1, LOGIN, "X");
            x.pass();
            assert!(x.claimed_issues().is_empty());
            assert_eq!(x.book.waiting_pass(project_id()), None);
        }

        #[test]
        fn a_postponed_issue_does_not_make_a_project_wait() {
            let mut x = Rig::new();
            x.hub.issue(5, &["factory:ready", "postponed"]);
            x.pass();
            assert_eq!(x.book.waiting_pass(project_id()), None);
        }

        #[test]
        fn a_pass_that_does_not_hold_the_lease_stops_waiting() {
            for lease in [
                LeaseState::NoToken,
                LeaseState::HeldBy {
                    machine: builder_machine(),
                    generation: 4,
                },
            ] {
                let mut x = Rig::new();
                x.hub.ready(5);
                let ticket = x.book.ticket(project_id());
                x.book.wait(ticket, 1, LOGIN, "X");
                x.lease = lease;
                x.guard = Box::new(Lost);
                x.pass();
                assert_eq!(x.book.waiting_pass(project_id()), None);
            }
        }

        /// Holds the lease until the project's waiting mark is set, then loses it.
        struct LostOnceWaiting {
            book: Arc<Book>,
        }

        impl Guard for LostOnceWaiting {
            fn check(&self) -> Result<u64, LeaseLost> {
                if self.book.waiting_pass(project_id()).is_some() {
                    Err(LeaseLost {
                        reason: "the test's guard lost the lease once the project waited".into(),
                    })
                } else {
                    Ok(1)
                }
            }
        }

        #[test]
        fn a_pass_that_loses_the_lease_after_its_claims_left_an_issue_stops_waiting() {
            // Issue 5 is left for want of a slot. The sweep after the claims checks the lease
            // before it archives the orphan of a finished run on a machine heard from again,
            // and finds it lost.
            let mut x = Rig::new();
            x.fleet_settings(|f| f.max_runs = 0);
            x.hub.ready(5);
            let run = x.run_in(4, 1, State::Building);
            x.ledger
                .write(
                    &run,
                    &Event::Finished {
                        outcome: crate::factory::ledger::events::Outcome::PrOpen,
                        total_ms: 0,
                        gate_attempts: 0,
                        review_cycles: None,
                        pr_url: None,
                        pr_end: None,
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
            x.view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), 0))
                .workspace(Record {
                    owner: builder_machine(),
                    version: 1,
                    deleted: false,
                    body: Workspace {
                        id: WorkspaceId(uuid::Uuid::from_u128(0x44)),
                        project: project_id(),
                        name: "fac/4-1".into(),
                        branch: "fac/4-1".into(),
                        base: "main".into(),
                        setup: None,
                    },
                })
                .build();
            x.guard = Box::new(LostOnceWaiting {
                book: x.book.clone(),
            });
            let report = x.pass();
            assert!(report.lease_lost, "{report:?}");
            assert!(report.archived.is_empty(), "{report:?}");
            assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
            assert_eq!(x.book.waiting_pass(project_id()), None, "{report:?}");
        }

        #[test]
        fn a_rival_pass_that_fails_does_not_age_a_waiting_mark() {
            let mut x = Rig::new();
            x.hub.ready(9);
            waits(&mut x, other_project(), Priority::High, 0, "Y");
            builder_holding(&mut x, &[LOGIN, RIVAL]);
            // Each of X's next two passes ends at its search for issues, inside the pass.
            x.hub.fail("search(type: ISSUE", 2);
            for _ in 0..2 {
                let report = x.pass();
                assert!(report.failed.is_some(), "{report:?}");
            }
            let report = x.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(
                waiting_reason(&report, 9).as_deref(),
                Some("waiting behind Y"),
                "two failed passes are not two passes that saw the mark"
            );
        }

        #[test]
        fn with_every_project_normal_and_nobody_waiting_a_claim_is_as_it_was() {
            let mut x = Rig::new();
            x.hub.ready(5);
            x.hub.ready(6);
            x.shared
                .project_factory
                .insert(other_project(), on(LOGIN, Priority::Normal));
            x.book.seed(other_project(), held(1));
            x.pass();
            assert_eq!(x.claimed_issues(), vec![5, 6]);
        }
    }

    mod a_run_this_build_cannot_read {
        use super::*;

        /// A run event row of `run` that this build cannot read, as a newer build leaves one.
        pub(super) fn unreadable_row(rig: &Rig, run: &RunId) {
            let owner = MachineId::random();
            let conn = rusqlite::Connection::open(rig._dir.path().join("foundry.db")).unwrap();
            conn.execute(
                "INSERT INTO factory_records (kind, id, owner, version, record)
                 VALUES ('run_event', ?1, ?2, 1, ?3)",
                rusqlite::params![
                    format!("{run}/{owner}/1"),
                    owner.to_string(),
                    r#"{"kind":"run_event","later":true}"#
                ],
            )
            .unwrap();
        }

        #[test]
        fn the_sweep_notes_it_and_the_pass_goes_on() {
            let mut rig = Rig::new();
            unreadable_row(&rig, &RunId::new(REPO, 5, 1).unwrap());
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(
                report
                    .runs
                    .contains(&(RunId::new(REPO, 5, 1).unwrap(), UNREADABLE_SWEPT.into())),
                "the run is noted: {report:?}"
            );
            assert_eq!(rig.status().idle, None);
            let again = rig.pass();
            assert_eq!(again.failed, None, "{again:?}");
            assert_eq!(rig.status().pass, 2);
        }

        #[test]
        fn its_issue_is_not_claimed_and_does_not_end_the_pass() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 2);
            unreadable_row(&rig, &RunId::new(REPO, 5, 1).unwrap());
            rig.hub.ready(5);
            rig.hub.ready(6);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(rig.claimed_issues(), vec![6], "{report:?}");
            let reason = waiting_reason(&report, 5).unwrap_or_default();
            assert!(reason.contains("cannot be read"), "{reason}");
            assert!(
                rig.status().ready.iter().any(|w| w.issue == 5),
                "the ready queue lists it with the reason"
            );
        }

        #[test]
        fn it_holds_its_slot_and_is_not_counted_as_freed() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            unreadable_row(&rig, &RunId::new(REPO, 5, 1).unwrap());
            rig.hub.ready(5);
            rig.hub.ready(6);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(rig.claimed_issues().is_empty(), "{report:?}");
            assert_eq!(waiting_reason(&report, 6).as_deref(), Some(NO_SLOT));
        }
    }

    mod a_ready_issue_whose_own_run_holds_the_last_slot {
        use super::*;

        /// The fleet's one run slot is held by run 5/1 of issue 5, which is ready again.
        fn rig_with(state: State, session: bool) -> (Rig, RunId) {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            let run = rig.run_in(5, 1, state);
            if session {
                rig.ledger
                    .write(
                        &run,
                        &Event::SessionLaunched {
                            thread_id: SessionId(uuid::Uuid::from_u128(0x56)).to_string(),
                            worktree: None,
                            branch: Some("fac/5-1".into()),
                            model_instance: None,
                            model: None,
                            model_options: None,
                            resumed_from: None,
                            base: Some("main".into()),
                            title: Some("Issue 5".into()),
                        },
                        &Cause::new(CauseStep::Start, "test"),
                    )
                    .unwrap();
            }
            rig.hub.ready(5);
            (rig, run)
        }

        /// A run in triage with no session ends with the claim, which takes its slot.
        #[test]
        fn is_claimed_in_the_slot_of_its_triage_run_that_has_no_session() {
            let (mut rig, _) = rig_with(State::Triage, false);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
            assert_eq!(rig.book.runs_free(1), 0, "the claim holds the one slot");
        }

        /// A run with a session, or one past triage (here a building run with no session
        /// recorded, which the pass notes and leaves), keeps its slot: the issue waits.
        #[test]
        fn waits_while_its_run_has_a_session_or_is_building() {
            for (state, session) in [(State::Triage, true), (State::Building, false)] {
                let (mut rig, _) = rig_with(state, session);
                let report = rig.pass();
                assert!(
                    rig.claimed_issues().is_empty(),
                    "{state:?} {session}: {report:?}"
                );
                assert_eq!(
                    waiting_reason(&report, 5).as_deref(),
                    Some(NO_SLOT),
                    "{state:?} {session}: {report:?}"
                );
            }
        }
    }

    mod a_pass_that_panics {
        use super::*;

        /// A tracker that panics on every call, as a bad record or an answer of an unexpected
        /// shape does somewhere in a pass.
        struct Panics;

        impl crate::factory::github::Tracker for Panics {
            fn gh(&self, _: &[String]) -> Result<String, TrackerError> {
                panic!("an answer of a shape nobody expected");
            }
        }

        fn panicking(rig: &mut Rig) {
            rig.tracker = Hiding::new(Arc::new(Panics), Arc::new(|text: &str| text.to_string()));
        }

        #[test]
        fn is_counted_as_a_failed_pass_and_says_so() {
            let mut rig = Rig::new();
            panicking(&mut rig);
            let report = rig.pass();
            assert!(report.failed.is_some(), "{report:?}");
            assert_eq!(rig.memo.failures, 1);
            assert_eq!(rig.status().pass, 1, "a status is written");
        }

        #[test]
        fn three_in_a_row_make_the_status_idle() {
            let mut rig = Rig::new();
            panicking(&mut rig);
            for _ in 0..IDLE_AFTER_FAILURES {
                rig.pass();
            }
            let idle = rig.status().idle.unwrap_or_default();
            assert!(idle.contains("3 passes in a row failed"), "{idle}");
        }

        #[test]
        fn keeps_what_the_last_good_pass_found() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.fleet_settings(|f| f.max_runs = 0);
            rig.pass();
            assert!(rig.memo.last.is_some());
            panicking(&mut rig);
            rig.pass();
            assert!(rig.memo.last.is_some(), "the memo is not reset");
            assert_eq!(rig.memo.failures, 1);
            assert_eq!(
                rig.status().ready.len(),
                1,
                "the last good results are written again"
            );
        }
    }

    /// A project on Vims claims, resumes and gates only while its host has room and its
    /// conditions hold, and says why it does not (P2c, "Claiming"; #364).
    mod a_project_on_a_host_that_waits {
        use super::*;
        use crate::factory::worker::{HostPlace, HostState};
        use foundry_proto::factory::RunOnHost;

        const REFUSED: &str = "the Vims profile does not hold the factory-build skill";
        const QUOTA: &str = "QUOTA_EXCEEDED: the quota is spent";

        fn on_vims() -> Rig {
            let mut rig = Rig::new();
            rig.project.host = Some(HostKind::Vims);
            rig.host_online = Some(true);
            rig
        }

        fn waits(why: &str) -> Option<HostState> {
            Some(HostState {
                waits: Some(why.into()),
                ..HostState::default()
            })
        }

        fn place(waits_on: Option<&str>) -> HostPlace {
            HostPlace {
                workspace: "fac/5-1".into(),
                waits_on: waits_on.map(str::to_owned),
                rested: false,
                slotless: false,
                excused: Vec::new(),
            }
        }

        /// A run of `issue` in `state`, with its issue on the hub as the label says.
        fn live(rig: &Rig, issue: u64, state: State) -> RunId {
            let run = rig.run_in(issue, 1, state);
            rig.hub.issue(issue, &[state.label()]);
            rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
            run
        }

        fn claim_writes(rig: &Rig) -> usize {
            rig.hub
                .writes()
                .iter()
                .filter(|w| w.contains("foundry:claim"))
                .count()
        }

        #[test]
        fn a_condition_that_fails_leaves_the_issue_in_ready_and_the_project_idle_at_once() {
            let mut rig = on_vims();
            rig.hub.ready(5);
            rig.worker.inner.on_host_state(Some(HostState {
                refused: Some(REFUSED.into()),
                ..HostState::default()
            }));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(claim_writes(&rig), 0);
            assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
            assert_eq!(waiting_reason(&report, 5).as_deref(), Some(REFUSED));
            assert_eq!(rig.status().idle.as_deref(), Some(REFUSED));
            assert_eq!(rig.book.waiting_pass(project_id()), None);
        }

        #[test]
        fn a_step_that_waits_on_a_refusal_keeps_a_ready_issue_in_ready_with_no_comment() {
            let mut rig = on_vims();
            rig.hub.ready(5);
            rig.worker.inner.on_host_state(waits(QUOTA));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
            let reason = waiting_reason(&report, 5).expect("a reason");
            assert!(
                reason.contains("a step waits on Vims, so nothing new is claimed"),
                "{reason}"
            );
            assert!(reason.contains(QUOTA), "{reason}");
            assert_eq!(rig.book.waiting_pass(project_id()), None);
        }

        #[test]
        fn a_claim_waits_when_the_host_has_no_room_for_its_machine() {
            let mut rig = on_vims();
            rig.hub.ready(5);
            let no_room = "host:vims.vcpu_limit: 8 of 8 vCPU in use by running workspaces, and the template takes 4";
            rig.worker.inner.on_room(Err(no_room.into()));
            let report = rig.pass();
            assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
            assert_eq!(waiting_reason(&report, 5).as_deref(), Some(no_room));
            assert_eq!(rig.worker.inner.rooms(), [false]);
            assert_eq!(rig.book.waiting_pass(project_id()), None);
            // The next pass has room and claims.
            let report = rig.pass();
            assert_eq!(report.claimed.len(), 1, "{report:?}");
        }

        #[test]
        fn a_fleet_project_asks_its_worker_for_no_room() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.worker.inner.on_room(Err("no".into()));
            let report = rig.pass();
            assert_eq!(report.claimed.len(), 1, "{report:?}");
            assert!(rig.worker.inner.rooms().is_empty());
        }

        #[test]
        fn factory_idle_is_raised_with_vims_s_reason_on_the_third_pass_of_a_wait_and_not_the_second()
         {
            let mut rig = on_vims();
            rig.worker.inner.on_host_state(waits(QUOTA));
            rig.pass();
            assert_eq!(rig.status().idle, None);
            rig.pass();
            assert_eq!(rig.status().idle, None);
            rig.pass();
            let idle = rig.status().idle.expect("idle on the third pass");
            assert!(idle.contains(QUOTA) && idle.contains("3 passes"), "{idle}");
            // The wait ends: the count starts again.
            rig.worker.inner.on_host_state(None);
            rig.pass();
            assert_eq!(rig.status().idle, None);
            rig.worker.inner.on_host_state(waits(QUOTA));
            rig.pass();
            rig.pass();
            assert_eq!(rig.status().idle, None);
        }

        #[test]
        fn three_passes_that_could_not_ask_vims_raise_idle_though_its_sign_in_answered() {
            let mut rig = on_vims();
            rig.worker.inner.on_host_state(Some(HostState {
                unasked: Some("Vims did not answer `templates show`".into()),
                ..HostState::default()
            }));
            rig.pass();
            rig.pass();
            assert_eq!(rig.status().idle, None);
            rig.pass();
            let idle = rig.status().idle.expect("idle on the third pass");
            assert!(
                idle.contains("Vims has not answered for 3 passes"),
                "{idle}"
            );
            rig.worker.inner.on_host_state(None);
            rig.pass();
            assert_eq!(rig.status().idle, None);
        }

        #[test]
        fn a_run_seen_finished_is_told_to_the_worker_once() {
            let mut rig = on_vims();
            let run = rig.run_in(4, 1, State::Building);
            rig.ledger
                .write(
                    &run,
                    &Event::Finished {
                        outcome: crate::factory::ledger::events::Outcome::PrOpen,
                        total_ms: 0,
                        gate_attempts: 0,
                        review_cycles: None,
                        pr_url: None,
                        pr_end: None,
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
            rig.pass();
            rig.pass();
            assert_eq!(rig.worker.inner.ended_runs(), [run]);
        }

        #[test]
        fn three_passes_on_which_vims_could_not_be_reached_raise_idle_and_two_do_not() {
            let mut rig = on_vims();
            rig.host_online = Some(false);
            rig.pass();
            rig.pass();
            assert_eq!(rig.status().idle, None);
            rig.pass();
            let idle = rig.status().idle.expect("idle on the third pass");
            assert!(
                idle.contains("Vims has not answered for 3 passes"),
                "{idle}"
            );
            rig.host_online = Some(true);
            rig.pass();
            assert_eq!(rig.status().idle, None);
        }

        #[test]
        fn a_run_whose_create_was_refused_holds_no_slot_and_takes_one_to_send_it_again() {
            let mut rig = on_vims();
            rig.fleet_settings(|f| f.max_runs = 1);
            let run = live(&rig, 5, State::Triage);
            let mut slotless = place(Some(QUOTA));
            slotless.slotless = true;
            rig.worker.inner.on_host_place(&run, slotless);
            rig.pass();
            assert_eq!(rig.worker.inner.grants(), std::slice::from_ref(&run));
            // The retry was not sent, so the slot taken for it is given back.
            assert_eq!(rig.book.runs_free(1), 1);
            // The Factory view says the same as the book: it holds no slot.
            let status = rig.status();
            let live = status
                .runs
                .iter()
                .find(|r| r.run == run)
                .expect("a live run");
            assert!(!live.holds_slot, "{live:?}");
        }

        #[test]
        fn a_slotless_run_is_not_granted_a_slot_when_none_is_free() {
            let mut rig = on_vims();
            rig.fleet_settings(|f| f.max_runs = 0);
            let run = live(&rig, 5, State::Triage);
            let mut slotless = place(Some(QUOTA));
            slotless.slotless = true;
            rig.worker.inner.on_host_place(&run, slotless);
            rig.pass();
            assert!(rig.worker.inner.grants().is_empty());
        }

        #[test]
        fn a_run_with_a_workspace_holds_its_slot_and_is_granted_nothing() {
            let mut rig = on_vims();
            rig.fleet_settings(|f| f.max_runs = 1);
            let run = live(&rig, 5, State::Building);
            rig.worker.inner.on_host_place(&run, place(None));
            rig.pass();
            assert!(rig.worker.inner.grants().is_empty());
            assert_eq!(rig.book.runs_free(1), 0);
            let status = rig.status();
            let live = status
                .runs
                .iter()
                .find(|r| r.run == run)
                .expect("a live run");
            assert!(live.holds_slot, "{live:?}");
        }

        /// A Vims gate that waits for room holds no gate slot (P2c, V9), so with `max_gates`
        /// at 1 a fleet project's gate can take the slot meanwhile.
        #[test]
        fn a_vims_gate_that_waits_for_room_leaves_the_gate_slot_to_a_fleet_project() {
            use crate::factory::runs::progress::GATE_REQUESTED;
            let mut rig = on_vims();
            rig.fleet_settings(|f| f.max_gates = 1);
            let run = live(&rig, 5, State::Building);
            let sha = "1111111111111111111111111111111111111111";
            rig.ledger
                .write(
                    &run,
                    &Event::StepChanged {
                        step: format!("{GATE_REQUESTED}1 1 {sha} {sha} vims"),
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
            rig.worker.inner.on_host_place(&run, place(None));
            rig.worker.inner.on_room(Err("no room".into()));
            rig.pass();
            let status = rig.status();
            let live = status
                .runs
                .iter()
                .find(|r| r.run == run)
                .expect("a live run");
            assert!(!live.holds_gate, "{live:?}");
            let fleet = rig.book.ticket(other_project());
            assert!(rig.book.begin(fleet, Held::default()));
            assert!(
                rig.book.take_gate(fleet, 1),
                "the fleet project's gate takes the one slot"
            );
        }

        /// A run that reported its pull request, with a gate requested at Vims and not made.
        fn a_vims_gate_requested(rig: &mut Rig) -> RunId {
            use crate::factory::runs::progress::GATE_REQUESTED;
            let run = super::following_a_building_run::building_with_report(rig);
            let sha = "1111111111111111111111111111111111111111";
            let cause = Cause::new(CauseStep::Start, "test");
            rig.ledger
                .write(
                    &run,
                    &Event::PrOpened {
                        pr: 12,
                        url: format!("https://github.com/{REPO}/pull/12"),
                    },
                    &cause,
                )
                .unwrap();
            rig.ledger
                .write(
                    &run,
                    &Event::StepChanged {
                        step: format!("{GATE_REQUESTED}1 1 {sha} {sha} vims"),
                    },
                    &cause,
                )
                .unwrap();
            run
        }

        /// A Vims gate that waits on its build workspace's pause, which never finishes, is ended by
        /// `limits.minutes`: the run's clock runs until a gate is made, and the gate step that
        /// only waits does not skip the check.
        #[test]
        fn a_vims_gate_that_waits_on_its_pause_past_the_time_limit_makes_the_run_stuck() {
            use crate::factory::ledger::system_ms;
            use crate::factory::messages::TIME_LIMIT;
            const TWO_HOURS_MS: u64 = 2 * 60 * 60 * 1000;
            let mut rig = on_vims();
            rig.ledger = rig
                .ledger
                .at(1)
                .with_wall(Arc::new(|| system_ms() - TWO_HOURS_MS));
            let run = a_vims_gate_requested(&mut rig);
            rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
            rig.worker.inner.on_rest(Err(WorkerError::Unreachable(
                "the build workspace's pause is under way".into(),
            )));
            let report = rig.pass();
            let said: Vec<&String> = report
                .runs
                .iter()
                .filter(|(r, _)| *r == run)
                .map(|(_, said)| said)
                .collect();
            assert_eq!(said, [&format!("stuck: {TIME_LIMIT}")], "{:?}", report.runs);
        }

        /// A Vims gate that waited is made with the gate slot the pass takes for it; with the one
        /// slot another project's, it waits for one and nothing is made (P2c, V9). A made gate
        /// holds its slot by `gating::gate_holds_slot`.
        #[test]
        fn a_vims_gate_with_room_takes_the_gate_slot_when_it_is_made_or_waits_for_one() {
            use crate::factory::runs::gating::NO_GATE_SLOT;
            let mut rig = on_vims();
            rig.fleet_settings(|f| f.max_gates = 1);
            a_vims_gate_requested(&mut rig);
            let report = rig.pass();
            assert_eq!(
                rig.creates().len(),
                1,
                "the gate is made: {:?}",
                report.runs
            );
            // The one slot is another project's: the gate waits for it, and nothing is made.
            let mut rig = on_vims();
            rig.fleet_settings(|f| f.max_gates = 1);
            let run_b = a_vims_gate_requested(&mut rig);
            let fleet = rig.book.ticket(other_project());
            assert!(rig.book.begin(
                fleet,
                Held {
                    gates: 1,
                    ..Held::default()
                }
            ));
            let report = rig.pass();
            assert!(rig.creates().is_empty(), "{:?}", report.runs);
            let said: Vec<&String> = report
                .runs
                .iter()
                .filter(|(r, _)| *r == run_b)
                .map(|(_, said)| said)
                .collect();
            assert!(said.iter().any(|s| s.contains(NO_GATE_SLOT)), "{said:?}");
        }

        #[test]
        fn room_goes_to_a_wake_then_a_gate_then_the_rest_in_the_order_of_a_pass() {
            let mut rig = on_vims();
            // Issue order is the reverse of the class order. Run 1 is building (the rest), run 2
            // reported its pull request (a gate), run 3 is at rest with no gate in flight (a
            // wake), and run 4 is at rest too but has a gate in flight, so it is a gate's.
            let building = live(&rig, 1, State::Building);
            let gating = live(&rig, 2, State::Building);
            rig.ledger
                .write(
                    &gating,
                    &Event::PrOpened {
                        pr: 12,
                        url: "https://github.com/rawphp/softfac/pull/12".into(),
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
            let rested = live(&rig, 3, State::Building);
            let both = live(&rig, 4, State::Building);
            rig.ledger
                .write(
                    &both,
                    &Event::StepChanged {
                        step: format!("gate-requested 1 1 {SHA} {SHA2} vims"),
                    },
                    &Cause::new(CauseStep::Gate, "test"),
                )
                .unwrap();
            for run in [&rested, &both] {
                let mut at_rest = place(None);
                at_rest.rested = true;
                rig.worker.inner.on_host_place(run, at_rest);
            }
            let report = rig.pass();
            let order: Vec<RunId> = report.runs.iter().map(|(run, _)| run.clone()).collect();
            assert_eq!(order, [rested, gating, both, building], "{:?}", report.runs);
        }

        /// The slot taken for a run whose retry stays held is given back, so a later step of
        /// the pass has it.
        #[test]
        fn the_slot_taken_for_a_retry_that_stays_held_is_given_back_in_the_same_pass() {
            let mut rig = on_vims();
            rig.fleet_settings(|f| f.max_runs = 1);
            let first = live(&rig, 5, State::Triage);
            let second = live(&rig, 6, State::Triage);
            for run in [&first, &second] {
                let mut slotless = place(Some(QUOTA));
                slotless.slotless = true;
                rig.worker.inner.on_host_place(run, slotless);
            }
            rig.pass();
            assert_eq!(rig.worker.inner.grants(), [first.clone(), second.clone()]);
            // Each grant whose slot went back is taken back too, so no later step sends on it.
            assert_eq!(rig.worker.inner.revokes(), [first, second]);
        }

        /// A retry that was sent holds the slot it took: no later step of the pass has it.
        #[test]
        fn the_slot_of_a_retry_that_was_sent_stays_taken() {
            let mut rig = on_vims();
            rig.fleet_settings(|f| f.max_runs = 1);
            let first = live(&rig, 5, State::Triage);
            let second = live(&rig, 6, State::Triage);
            let mut slotless = place(Some(QUOTA));
            slotless.slotless = true;
            rig.worker.inner.on_host_place(&first, slotless.clone());
            rig.worker.inner.on_host_place(&second, slotless);
            // Granting the first sends its retry: it has a workspace and holds its slot.
            rig.worker.inner.on_place_after_grant(&first, place(None));
            rig.pass();
            assert_eq!(rig.worker.inner.grants(), [first]);
        }

        /// The host state is read again after a claim: its create refused for quota, the next
        /// ready issue waits with that reason and gets no claim.
        #[test]
        fn a_claim_whose_create_is_refused_stops_the_next_claim_of_the_pass() {
            let mut rig = on_vims();
            rig.hub.ready(5);
            rig.hub.ready(6);
            rig.worker.inner.on_host_state_after_create(HostState {
                waits: Some(QUOTA.into()),
                ..HostState::default()
            });
            let report = rig.pass();
            assert_eq!(report.claimed.len(), 1, "{report:?}");
            let reason = waiting_reason(&report, 6).expect("the second waits");
            assert!(reason.contains(QUOTA), "{reason}");
            assert_eq!(rig.claimed_issues(), vec![5]);
        }

        /// A feedback round's retry that stays held gives its slot back for a claim of the same
        /// pass; one that was sent keeps it.
        #[test]
        fn a_feedback_retry_gives_its_slot_to_a_claim_unless_it_was_sent() {
            let mut rig = on_vims();
            rig.fleet_settings(|f| f.max_runs = 1);
            let run = live(&rig, 5, State::PrOpen);
            let mut slotless = place(Some(QUOTA));
            slotless.slotless = true;
            rig.worker.inner.on_host_place(&run, slotless.clone());
            rig.hub.ready(6);
            let report = rig.pass();
            assert_eq!(rig.claimed_issues(), vec![6], "{report:?}");
            let mut rig = on_vims();
            rig.fleet_settings(|f| f.max_runs = 1);
            let run = live(&rig, 5, State::PrOpen);
            rig.worker.inner.on_host_place(&run, slotless);
            rig.worker.inner.on_place_after_grant(&run, place(None));
            rig.hub.ready(6);
            rig.pass();
            assert!(rig.claimed_issues().is_empty());
        }

        /// A feedback round's create the host refused is sent again once the pass gives it a
        /// slot, as a run's is.
        #[test]
        fn a_feedback_round_whose_create_was_refused_is_granted_a_slot_to_send_it_again() {
            let mut rig = on_vims();
            rig.fleet_settings(|f| f.max_runs = 1);
            let run = live(&rig, 5, State::PrOpen);
            let mut slotless = place(Some(QUOTA));
            slotless.slotless = true;
            rig.worker.inner.on_host_place(&run, slotless);
            rig.pass();
            assert_eq!(rig.worker.inner.grants(), std::slice::from_ref(&run));
            assert_eq!(
                rig.book.runs_free(1),
                1,
                "the unsent retry gave its slot back"
            );
            // With no slot free it is not granted.
            let mut rig = on_vims();
            rig.fleet_settings(|f| f.max_runs = 0);
            let run = live(&rig, 5, State::PrOpen);
            let mut slotless = place(Some(QUOTA));
            slotless.slotless = true;
            rig.worker.inner.on_host_place(&run, slotless);
            rig.pass();
            assert!(rig.worker.inner.grants().is_empty());
        }

        #[test]
        fn a_vims_run_shows_where_it_is_and_what_it_waits_on() {
            let mut rig = on_vims();
            let run = live(&rig, 5, State::Building);
            rig.worker.inner.on_host_place(&run, place(Some(QUOTA)));
            rig.pass();
            let status = rig.status();
            let live = status
                .runs
                .iter()
                .find(|r| r.run == run)
                .expect("a live run");
            assert_eq!(
                live.host,
                Some(RunOnHost {
                    kind: HostKind::Vims,
                    workspace: "fac/5-1".into(),
                    unreachable: false,
                    waits_on: Some(QUOTA.into()),
                })
            );
            rig.host_online = Some(false);
            rig.pass();
            let status = rig.status();
            let live = status
                .runs
                .iter()
                .find(|r| r.run == run)
                .expect("a live run");
            assert!(live.host.as_ref().is_some_and(|host| host.unreachable));
        }

        /// A building run whose session launched two hours ago, past `limits.minutes` of 90.
        fn two_hours_in(rig: &mut Rig) -> RunId {
            use crate::factory::ledger::system_ms;
            const TWO_HOURS_MS: u64 = 2 * 60 * 60 * 1000;
            rig.ledger = rig
                .ledger
                .at(1)
                .with_wall(Arc::new(|| system_ms() - TWO_HOURS_MS));
            let run = super::following_a_building_run::building_with_report(rig);
            rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
            run
        }

        /// The pass hands the host's excused spans to the `limits.minutes` check and to the
        /// Factory view's `minutes_used`: an hour the run waited on Vims's refusal brings two
        /// hours worked back under the 90-minute limit and shows as about an hour used, and the
        /// same run with no such wait is stopped by the limit.
        #[test]
        fn a_wait_the_host_excuses_is_left_out_of_the_time_limit() {
            use crate::factory::ledger::system_ms;
            use crate::factory::messages::TIME_LIMIT;
            const HOUR_MS: u64 = 60 * 60 * 1000;
            let said = |report: &PassReport, run: &RunId| -> Vec<String> {
                report
                    .runs
                    .iter()
                    .filter(|(r, _)| r == run)
                    .map(|(_, said)| said.clone())
                    .collect()
            };
            let mut rig = on_vims();
            let run = two_hours_in(&mut rig);
            let mut waited = place(Some(QUOTA));
            let now = system_ms();
            waited.excused = vec![(now - HOUR_MS, now)];
            rig.worker.inner.on_host_place(&run, waited);
            // The session's turn ended with no result line: it is sent its one reminder.
            rig.worker.inner.on_turn(Ok(TurnText {
                message: "Still at it.".into(),
                question: None,
            }));
            rig.worker.inner.on_send(Ok(2));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let within = said(&report, &run);
            assert!(
                !within.is_empty() && within.iter().all(|s| !s.contains(TIME_LIMIT)),
                "{report:?}"
            );
            let runs = rig.status().runs;
            assert_eq!(runs.len(), 1, "{runs:?} {report:?}");
            assert!(
                (59..=61).contains(&runs[0].minutes_used),
                "{}",
                runs[0].minutes_used
            );
            let mut rig = on_vims();
            let run = two_hours_in(&mut rig);
            rig.worker.inner.on_host_place(&run, place(Some(QUOTA)));
            let report = rig.pass();
            assert_eq!(
                said(&report, &run),
                [format!("stuck: {TIME_LIMIT}")],
                "{report:?}"
            );
        }

        /// After a restart the pass reads a run's excused time from its `host_run` record: a
        /// Vims worker with nothing in memory places the hour the record holds, and the
        /// `limits.minutes` check leaves it out, so two hours worked stay under the 90-minute
        /// limit. The same run with no such record is stopped by the limit (#628).
        #[test]
        fn an_hour_excused_in_the_host_run_record_keeps_a_restarted_holder_s_run_under_the_time_limit()
         {
            use crate::factory::ledger::system_ms;
            use crate::factory::messages::TIME_LIMIT;
            use crate::factory::vims::worker::{Scope, VimsState, VimsWorker};
            use foundry_proto::factory::{
                FactoryBody, FactoryRecord, HostRun, HostRunBody, VimsOptions, VimsRun,
            };
            const HOUR_MS: u64 = 60 * 60 * 1000;
            // Each pass asks a Vims worker made then, from the store, with a fresh state: a
            // holder that restarted and knows of no wait of its own.
            let restarted = |rig: &Rig| {
                let store = rig.store.clone();
                *rig.worker.place_from.lock().unwrap() = Some(Box::new(move |run: &RunId| {
                    let tracker = Hiding::new(Hub::new(), Arc::new(|text: &str| text.to_string()));
                    let guard = AlwaysHeld(1);
                    let scope = Scope {
                        me: me(),
                        repo: REPO.into(),
                        project: project_id(),
                        options: VimsOptions {
                            template: "widgets".into(),
                            gate_template: String::new(),
                        },
                        hide: Arc::new(|text: &str| text.to_string()),
                    };
                    let state: Arc<VimsState> = Arc::default();
                    let worker =
                        VimsWorker::read(None, state, &store, &guard, &tracker, scope).unwrap();
                    Worker::host_place(&worker, run)
                }));
            };
            let said = |report: &PassReport, run: &RunId| -> Vec<String> {
                report
                    .runs
                    .iter()
                    .filter(|(r, _)| r == run)
                    .map(|(_, said)| said.clone())
                    .collect()
            };
            let mut rig = on_vims();
            let run = two_hours_in(&mut rig);
            let now = system_ms();
            {
                let mut store = rig.store.lock().unwrap();
                let version = store.own_next_factory_version().unwrap();
                let record = FactoryRecord {
                    owner: me(),
                    version,
                    body: FactoryBody::HostRun(HostRun {
                        run: run.clone(),
                        generation: 1,
                        body: HostRunBody::Vims(VimsRun {
                            workspaces: Vec::new(),
                            excused: vec![(now - HOUR_MS, now)],
                        }),
                    }),
                };
                store.apply_factory(&record, me()).unwrap();
            }
            restarted(&rig);
            // The session's turn ended with no result line: it is sent its one reminder.
            rig.worker.inner.on_turn(Ok(TurnText {
                message: "Still at it.".into(),
                question: None,
            }));
            rig.worker.inner.on_send(Ok(2));
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let within = said(&report, &run);
            assert!(
                !within.is_empty() && within.iter().all(|s| !s.contains(TIME_LIMIT)),
                "{report:?}"
            );
            let runs = rig.status().runs;
            assert_eq!(runs.len(), 1, "{runs:?} {report:?}");
            assert!(
                (59..=61).contains(&runs[0].minutes_used),
                "{}",
                runs[0].minutes_used
            );
            let mut rig = on_vims();
            let run = two_hours_in(&mut rig);
            restarted(&rig);
            let report = rig.pass();
            assert_eq!(
                said(&report, &run),
                [format!("stuck: {TIME_LIMIT}")],
                "{report:?}"
            );
        }

        #[test]
        fn a_fleet_run_has_no_place_on_a_host() {
            let mut rig = Rig::new();
            let run = live(&rig, 5, State::Building);
            rig.pass();
            let status = rig.status();
            let live = status
                .runs
                .iter()
                .find(|r| r.run == run)
                .expect("a live run");
            assert_eq!(live.host, None);
        }
    }

    mod a_spent_github_limit {
        use super::*;
        use crate::factory::github::gh::testing::{WALL0, calls_in, limit, limiting_gh};
        use crate::factory::github::{Budget, Budgets, Gh, Tracker, budget_of};
        use crate::factory::runs::testing::whole_issue_read;

        const TOKEN: &str = "ghp_madeUpToken1234567890abcdefABCDEF";

        /// The hub, but every call `to_gh` picks goes to a real `Gh` on a fake program instead.
        struct Routed {
            hub: Arc<Hub>,
            gh: Arc<Gh>,
            to_gh: fn(&[String]) -> bool,
        }

        impl Tracker for Routed {
            fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
                if (self.to_gh)(args) {
                    self.gh.gh(args)
                } else {
                    self.hub.gh(args)
                }
            }

            fn label_writes(&self, repo: &str) -> u64 {
                self.gh.label_writes(repo) + self.hub.label_writes(repo)
            }
        }

        /// A rig whose calls `to_gh` picks run on a real `Gh` with a [`limiting_gh`] in `dir`.
        fn rig_on_gh(dir: &std::path::Path, to_gh: fn(&[String]) -> bool) -> (Rig, Arc<Gh>) {
            let mut rig = Rig::new();
            let gh = Arc::new(
                Gh::new(
                    LOGIN,
                    TOKEN,
                    Arc::new(FakeClock::new()),
                    Budgets::default().of(LOGIN),
                )
                .with_program(limiting_gh(dir))
                .with_wall(Arc::new(|| WALL0)),
            );
            let routed = Routed {
                hub: rig.hub.clone(),
                gh: gh.clone(),
                to_gh,
            };
            rig.tracker = Hiding::new(Arc::new(routed), Arc::new(|text: &str| text.to_string()));
            (rig, gh)
        }

        fn every_call(_: &[String]) -> bool {
            true
        }

        fn graphql_calls(args: &[String]) -> bool {
            budget_of(args) == Budget::Graphql
        }

        /// Ten passes inside a pause that `start` began: one warning between them, no `the pass
        /// ended` line, `gh` run only by `start`, and the reason in the report and the status.
        fn ten_passes_inside_the_pause(
            mut rig: Rig,
            dir: &std::path::Path,
            budget: &str,
            start: impl FnOnce(),
        ) {
            let logged = crate::test_log::Logged::default();
            let _capture = logged.capture();
            start();
            assert_eq!(calls_in(dir), 1);
            let reason = format!("GitHub's {budget} limit for {LOGIN} is spent until ");
            for _ in 0..10 {
                let report = rig.pass();
                let failed = report.failed.unwrap_or_default();
                assert!(failed.contains(&reason), "{failed}");
            }
            let text = logged.text();
            assert_eq!(logged.warnings().len(), 1, "{text}");
            assert!(!text.contains("the pass ended"), "{text}");
            assert!(!text.contains(TOKEN), "{text}");
            assert_eq!(calls_in(dir), 1, "a refused call starts no gh");
            let status = rig.status();
            let idle = status.idle.unwrap_or_default();
            assert!(idle.contains(&reason), "{idle}");
            assert!(idle.contains("is spent until"), "{idle}");
            assert!(!idle.contains(TOKEN), "{idle}");
            assert_eq!(rig.memo.failures, 10);
        }

        #[test]
        fn ten_passes_inside_one_pause_write_one_warning_and_call_gh_once() {
            let dir = tempfile::tempdir().unwrap();
            let (rig, gh) = rig_on_gh(dir.path(), every_call);
            limit(dir.path(), "rest", true);
            // A REST call starts the pause; each pass is then refused reading its config.
            ten_passes_inside_the_pause(rig, dir.path(), "REST", || {
                assert!(gh.gh(&["api".to_string(), "user".to_string()]).is_err());
            });
        }

        #[test]
        fn a_graphql_pause_ends_each_pass_at_its_first_graphql_call_with_one_warning() {
            let dir = tempfile::tempdir().unwrap();
            let (rig, gh) = rig_on_gh(dir.path(), graphql_calls);
            limit(dir.path(), "graphql", true);
            // The config is read over REST, which goes on; the snapshot's search is refused.
            ten_passes_inside_the_pause(rig, dir.path(), "GraphQL", || {
                assert!(gh.gh(&["issue".to_string(), "list".to_string()]).is_err());
            });
        }

        #[test]
        fn a_refusal_inside_a_claim_ends_the_pass_with_one_warning() {
            let dir = tempfile::tempdir().unwrap();
            let (rig, gh) = rig_on_gh(dir.path(), whole_issue_read);
            rig.hub.ready(5);
            limit(dir.path(), "graphql", true);
            // The snapshot's search goes through; the claim's read of the issue is refused in
            // its step.
            ten_passes_inside_the_pause(rig, dir.path(), "GraphQL", || {
                assert!(
                    gh.gh(&["issue".to_string(), "view".to_string(), "1".to_string()])
                        .is_err()
                );
            });
        }

        #[test]
        fn a_rate_limit_answer_from_github_still_ends_the_pass_with_its_warning() {
            let dir = tempfile::tempdir().unwrap();
            let (mut rig, _gh) = rig_on_gh(dir.path(), every_call);
            limit(dir.path(), "rest", true);
            let logged = crate::test_log::Logged::default();
            let _capture = logged.capture();
            let report = rig.pass();
            assert!(report.failed.is_some());
            let ended: Vec<String> = logged
                .warnings()
                .into_iter()
                .filter(|line| line.contains("the pass ended"))
                .collect();
            assert_eq!(ended.len(), 1, "{}", logged.text());
            assert!(ended[0].contains("hit GitHub's rate limit"), "{}", ended[0]);
        }
    }

    mod the_finished_runs_of_the_status {
        use super::*;
        use crate::factory::ledger::events::Outcome;

        fn finish(rig: &Rig, run: &RunId) {
            rig.ledger
                .write(
                    run,
                    &Event::Finished {
                        outcome: Outcome::PrOpen,
                        total_ms: 0,
                        gate_attempts: 0,
                        review_cycles: None,
                        pr_url: None,
                        pr_end: None,
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
        }

        /// A run of `issue` that took `padding` more events and then finished.
        fn finished_run(rig: &Rig, issue: u64, padding: u32) -> RunId {
            let run = rig.run_in(issue, 1, State::Building);
            for n in 0..padding {
                rig.ledger
                    .write(
                        &run,
                        &Event::StepChanged {
                            step: format!("padding {n}"),
                        },
                        &Cause::new(CauseStep::Start, "test"),
                    )
                    .unwrap();
            }
            finish(rig, &run);
            run
        }

        #[test]
        fn are_newest_first_by_when_each_finished_and_not_by_issue_number() {
            let mut rig = Rig::new();
            for issue in 2..=21 {
                finished_run(&rig, issue, 0);
            }
            // Issue 1 is the lowest number and finishes last.
            finished_run(&rig, 1, 0);
            rig.pass();
            let issues: Vec<u64> = rig
                .status()
                .finished
                .iter()
                .map(|finished| finished.run.issue())
                .collect();
            let mut expected = vec![1];
            expected.extend((3..=21).rev());
            assert_eq!(issues, expected, "twenty kept, the oldest cut");
        }

        #[test]
        fn a_second_attempt_that_finishes_last_comes_first() {
            let mut rig = Rig::new();
            for issue in [3, 4] {
                finished_run(&rig, issue, 0);
            }
            let again = rig.run_in(3, 2, State::Building);
            finish(&rig, &again);
            rig.pass();
            let runs: Vec<RunId> = rig
                .status()
                .finished
                .iter()
                .map(|finished| finished.run.clone())
                .collect();
            assert_eq!(
                runs,
                vec![
                    again,
                    RunId::new(REPO, 4, 1).unwrap(),
                    RunId::new(REPO, 3, 1).unwrap()
                ]
            );
        }

        #[test]
        fn a_pass_over_an_unchanged_history_reads_no_finished_runs_events() {
            let mut rig = Rig::new();
            // Four runs of fifteen events each.
            for issue in 1..=4 {
                finished_run(&rig, issue, 10);
            }
            rig.pass();
            let read = Store::run_rows_read;
            let before = read();
            rig.pass();
            // Only the runs' ids are listed, a handful of times; no event of a finished run.
            assert!(read() - before <= 4 * 4, "{} rows", read() - before);
            assert_eq!(rig.status().finished.len(), 4);
        }

        #[test]
        fn a_pass_after_a_run_finishes_reads_the_events_of_that_run_and_not_the_seen_ones() {
            let mut rig = Rig::new();
            // Four runs of fifteen events each, seen by the first pass.
            for issue in 1..=4 {
                finished_run(&rig, issue, 10);
            }
            rig.pass();
            let new = finished_run(&rig, 5, 0);
            let its_events = rig.store.lock().unwrap().run_events(&new).unwrap().len();
            let read = Store::run_rows_read;
            let before = read();
            rig.pass();
            // The runs' ids, a handful of times, and the new run's events, a few times. Reading
            // even one seen run's fifteen events again goes over.
            let most = 5 * 4 + 3 * its_events;
            assert!(read() - before <= most, "{} rows", read() - before);
            assert_eq!(rig.status().finished.len(), 5);
        }

        #[test]
        fn a_run_that_finishes_later_joins_the_kept_ones_at_the_front() {
            let mut rig = Rig::new();
            finished_run(&rig, 1, 0);
            rig.pass();
            let live = rig.run_in(2, 1, State::Building);
            rig.hub.issue(2, &["factory:building"]);
            rig.pass();
            finish(&rig, &live);
            rig.pass();
            let issues: Vec<u64> = rig
                .status()
                .finished
                .iter()
                .map(|finished| finished.run.issue())
                .collect();
            assert_eq!(issues, vec![2, 1]);
        }

        #[test]
        fn the_sweep_reads_a_finished_run_once_not_twice() {
            let mut rig = Rig::new();
            for issue in 1..=3 {
                finished_run(&rig, issue, 10);
            }
            rig.pass();
            let read = Store::run_rows_read;
            let before = read();
            rig.pass();
            let plain = read() - before;
            rig.clock.advance(STUCK_READ_EVERY);
            let before = read();
            rig.pass();
            let swept = read() - before;
            // Three runs of fifteen events: the reconcile reads each once, and the sweep lists
            // the three ids; the pass does not read the events again for itself.
            let reconcile = 3 * 15;
            assert!(swept >= plain + reconcile, "{plain} {swept}");
            assert!(swept <= plain + reconcile + 3, "{plain} {swept}");
        }
    }

    mod the_held_up_runs_of_the_status {
        use super::*;
        use crate::factory::ledger::events::Outcome;

        /// The workspace attempt `attempt` of `issue` builds in.
        fn workspace_of(issue: u64, attempt: u32) -> WorkspaceId {
            WorkspaceId(uuid::Uuid::from_u128(
                0xb000 + u128::from(issue) * 0x10 + u128::from(attempt),
            ))
        }

        /// Attempt `attempt` of `issue`, which built in [`workspace_of`], went `to` (`stuck` or
        /// `needs-info`) saying `reason` and finished.
        pub(super) fn held_up_run(
            rig: &Rig,
            issue: u64,
            attempt: u32,
            to: State,
            reason: &str,
        ) -> RunId {
            let run = rig.run_in(issue, attempt, State::Building);
            let cause = Cause::new(CauseStep::Start, "test");
            rig.ledger
                .write(
                    &run,
                    &Event::StepChanged {
                        step: format!("workspace-created {}", workspace_of(issue, attempt)),
                    },
                    &cause,
                )
                .unwrap();
            let (said, outcome) = if to == State::Stuck {
                let said = Event::Stuck {
                    reason: reason.into(),
                    branch: None,
                    commits_ahead: None,
                };
                (said, Outcome::Stuck)
            } else {
                let said = Event::QuestionsPosted {
                    questions: reason.into(),
                };
                (said, Outcome::NeedsInfo)
            };
            for event in [
                said,
                Event::StateChanged {
                    from: State::Building,
                    to,
                },
                Event::Finished {
                    outcome,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
            ] {
                rig.ledger.write(&run, &event, &cause).unwrap();
            }
            run
        }

        #[test]
        fn a_run_finished_stuck_is_held_up_while_its_issue_is_stuck() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:stuck"]);
            let run = held_up_run(&rig, 5, 1, State::Stuck, "the gate failed 3 times");
            rig.pass();
            assert_eq!(
                rig.status().held_up,
                vec![HeldUp {
                    run,
                    kind: HeldUpKind::Stuck,
                    reason: "the gate failed 3 times".into(),
                    workspaces: vec![workspace_of(5, 1)],
                    pr_url: None,
                    sessions: vec![],
                    retryable: false,
                    approved_at: Some(LABELED_AT.into()),
                    machine: None,
                }]
            );
        }

        #[test]
        fn a_run_finished_needs_info_is_held_up_while_its_issue_needs_info() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:needs-info"]);
            let run = held_up_run(&rig, 5, 1, State::NeedsInfo, "Which login?");
            rig.pass();
            assert_eq!(
                rig.status().held_up,
                vec![HeldUp {
                    run,
                    kind: HeldUpKind::NeedsInfo,
                    reason: "Which login?".into(),
                    workspaces: vec![workspace_of(5, 1)],
                    pr_url: None,
                    sessions: vec![],
                    retryable: false,
                    approved_at: Some(LABELED_AT.into()),
                    machine: None,
                }]
            );
        }

        /// A held-up finished run whose events can no longer be read stays held up, naming no
        /// workspace, and the pass goes on.
        #[test]
        fn a_held_up_run_whose_events_cannot_be_read_names_no_workspace() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:stuck"]);
            let run = held_up_run(&rig, 5, 1, State::Stuck, "the gate failed 3 times");
            rig.pass();
            super::a_run_this_build_cannot_read::unreadable_row(&rig, &run);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(
                rig.status().held_up,
                vec![HeldUp {
                    run,
                    kind: HeldUpKind::Stuck,
                    reason: "the gate failed 3 times".into(),
                    workspaces: vec![],
                    pr_url: None,
                    sessions: vec![],
                    retryable: false,
                    approved_at: None,
                    machine: None,
                }]
            );
        }

        /// A run the ledger shows stuck that has not finished yet names its workspace too.
        #[test]
        fn a_stuck_run_not_finished_yet_names_its_workspace() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:stuck"]);
            let run = rig.run_in(5, 1, State::Building);
            let cause = Cause::new(CauseStep::Start, "test");
            for event in [
                Event::StepChanged {
                    step: format!("workspace-created {}", workspace_of(5, 1)),
                },
                Event::StateChanged {
                    from: State::Building,
                    to: State::Stuck,
                },
            ] {
                rig.ledger.write(&run, &event, &cause).unwrap();
            }
            rig.pass();
            let held = rig.status().held_up;
            assert_eq!(held.len(), 1, "{held:?}");
            assert_eq!(held[0].run, run);
            assert_eq!(held[0].workspaces, vec![workspace_of(5, 1)]);
        }

        const PR: &str = "https://github.com/o/foundry/pull/40";
        const FINISHED_PR: &str = "https://github.com/o/foundry/pull/41";

        fn thread_of(issue: u64) -> SessionId {
            SessionId(uuid::Uuid::from_u128(0xd000 + u128::from(issue)))
        }

        /// A stuck run of `issue` that launched [`thread_of`] and, when `opened`, reported
        /// [`PR`]; when `finished` it ended with `finished_pr` on its `finished` event.
        fn stuck_run_reporting(
            rig: &Rig,
            issue: u64,
            opened: bool,
            finished: Option<Option<&str>>,
        ) -> RunId {
            let run = rig.run_in(issue, 1, State::Building);
            let cause = Cause::new(CauseStep::Start, "test");
            let mut events = vec![
                Event::StepChanged {
                    step: format!("workspace-created {}", workspace_of(issue, 1)),
                },
                Event::SessionLaunched {
                    thread_id: thread_of(issue).to_string(),
                    worktree: None,
                    branch: Some(format!("fac/{issue}-1")),
                    model_instance: None,
                    model: None,
                    model_options: None,
                    resumed_from: None,
                    base: Some("main".into()),
                    title: None,
                },
            ];
            if opened {
                events.push(Event::PrOpened {
                    pr: 40,
                    url: PR.into(),
                });
            }
            events.push(Event::StateChanged {
                from: State::Building,
                to: State::Stuck,
            });
            if let Some(pr_url) = finished {
                events.push(Event::Stuck {
                    reason: "no".into(),
                    branch: None,
                    commits_ahead: None,
                });
                events.push(Event::Finished {
                    outcome: Outcome::Stuck,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: pr_url.map(str::to_owned),
                    pr_end: None,
                });
            }
            for event in events {
                rig.ledger.write(&run, &event, &cause).unwrap();
            }
            run
        }

        fn held_of(rig: &mut Rig, issue: u64) -> HeldUp {
            rig.hub.issue(issue, &["factory:stuck"]);
            rig.pass();
            let held = rig.status().held_up;
            assert_eq!(held.len(), 1, "{held:?}");
            held.into_iter().next().unwrap()
        }

        /// Records `run`'s stuck-stop decision with `code`, as the stuck path writes it.
        fn decided(rig: &Rig, run: &RunId, code: &str) {
            let decision = crate::factory::runs::StuckStop {
                code: code.into(),
                stop: crate::factory::runs::Stop::new("why"),
            };
            let step = format!(
                "{}{}",
                crate::factory::runs::progress::STUCK_STOP,
                serde_json::to_string(&decision).unwrap()
            );
            let cause = Cause::new(CauseStep::Start, "test");
            rig.ledger
                .write(run, &Event::StepChanged { step }, &cause)
                .unwrap();
        }

        /// The codes of the stops on the issue text or its approval, as the ledger spells them.
        const TEXT_STOPS: [&str; 5] = [
            "text-changed-during-build",
            "text-changed-before-start",
            "edits-unverifiable",
            "approval-unconfirmed",
            "resume-approval-unconfirmed",
        ];

        #[test]
        fn a_stuck_run_is_retryable_only_when_its_recorded_stop_is_not_on_its_issue_text() {
            for (code, retryable) in TEXT_STOPS
                .iter()
                .map(|code| (*code, false))
                .chain([("gate-failed", true), ("time-limit", true)])
            {
                let mut rig = Rig::new();
                let run = stuck_run_reporting(&rig, 5, false, None);
                decided(&rig, &run, code);
                let held = held_of(&mut rig, 5);
                assert_eq!(held.retryable, retryable, "{code}");
                // The approval a retry checks the issue text against.
                assert_eq!(held.approved_at.as_deref(), Some(LABELED_AT), "{code}");
            }
        }

        #[test]
        fn a_stuck_run_with_no_recorded_stop_or_one_that_does_not_read_is_not_retryable() {
            let mut rig = Rig::new();
            stuck_run_reporting(&rig, 5, false, None);
            assert!(!held_of(&mut rig, 5).retryable);
            let mut rig = Rig::new();
            let run = stuck_run_reporting(&rig, 5, false, None);
            let cause = Cause::new(CauseStep::Start, "test");
            let step = format!("{}not json", crate::factory::runs::progress::STUCK_STOP);
            rig.ledger
                .write(&run, &Event::StepChanged { step }, &cause)
                .unwrap();
            assert!(!held_of(&mut rig, 5).retryable);
        }

        #[test]
        fn a_finished_stuck_run_is_retryable_by_the_same_rule() {
            for (code, retryable) in [(TEXT_STOPS[0], false), ("gate-failed", true)] {
                let mut rig = Rig::new();
                let run = rig.run_in(5, 1, State::Building);
                decided(&rig, &run, code);
                let cause = Cause::new(CauseStep::Start, "test");
                for event in [
                    Event::StateChanged {
                        from: State::Building,
                        to: State::Stuck,
                    },
                    Event::Stuck {
                        reason: "no".into(),
                        branch: None,
                        commits_ahead: None,
                    },
                    Event::Finished {
                        outcome: Outcome::Stuck,
                        total_ms: 0,
                        gate_attempts: 0,
                        review_cycles: None,
                        pr_url: None,
                        pr_end: None,
                    },
                ] {
                    rig.ledger.write(&run, &event, &cause).unwrap();
                }
                assert_eq!(held_of(&mut rig, 5).retryable, retryable, "{code}");
            }
        }

        #[test]
        fn a_live_stuck_run_names_its_pull_request_and_session() {
            let mut rig = Rig::new();
            stuck_run_reporting(&rig, 5, true, None);
            let held = held_of(&mut rig, 5);
            assert_eq!(held.pr_url.as_deref(), Some(PR));
            assert_eq!(held.sessions, vec![thread_of(5)]);
        }

        #[test]
        fn a_live_stuck_run_that_reported_no_pull_request_names_none() {
            let mut rig = Rig::new();
            stuck_run_reporting(&rig, 5, false, None);
            let held = held_of(&mut rig, 5);
            assert_eq!(held.pr_url, None);
            assert_eq!(held.sessions, vec![thread_of(5)]);
        }

        #[test]
        fn a_stuck_run_names_the_machine_its_session_ran_on() {
            let mut rig = Rig::new();
            stuck_run_reporting(&rig, 5, false, None);
            assert_eq!(
                held_of(&mut rig, 5).machine,
                Some(builder_machine().to_string())
            );
            // A finished one reads it from its events.
            let mut rig = Rig::new();
            stuck_run_reporting(&rig, 5, false, Some(None));
            assert_eq!(
                held_of(&mut rig, 5).machine,
                Some(builder_machine().to_string())
            );
        }

        #[test]
        fn a_stuck_run_resumed_on_another_machine_names_the_new_one() {
            let mut rig = Rig::new();
            let run = stuck_run_reporting(&rig, 5, false, None);
            steps(&rig, &run, &resumed(5));
            assert_eq!(held_of(&mut rig, 5).machine, Some(mover().to_string()));
        }

        #[test]
        fn a_stuck_run_whose_last_round_was_feedback_on_another_machine_names_that_machine() {
            let mut rig = Rig::new();
            let run = stuck_run_reporting(&rig, 5, false, None);
            steps(
                &rig,
                &run,
                &[
                    format!("feedback-machine 1 {}", mover()),
                    format!("feedback-workspace 1 {}", round_workspace(5, 2)),
                ],
            );
            assert_eq!(held_of(&mut rig, 5).machine, Some(mover().to_string()));
        }

        #[test]
        fn a_stuck_run_whose_claim_moved_to_another_machine_names_the_machine_it_moved_to() {
            let mut rig = Rig::new();
            let run = stuck_run_reporting(&rig, 5, false, None);
            steps(&rig, &run, &[format!("claim-moved {}", mover())]);
            assert_eq!(held_of(&mut rig, 5).machine, Some(mover().to_string()));
            // A move given up again leaves the claim's own machine.
            let mut rig = Rig::new();
            let run = stuck_run_reporting(&rig, 5, false, None);
            steps(
                &rig,
                &run,
                &[
                    format!("claim-moved {}", mover()),
                    format!("claim-moved-given-up {}", mover()),
                ],
            );
            assert_eq!(
                held_of(&mut rig, 5).machine,
                Some(builder_machine().to_string())
            );
        }

        #[test]
        fn a_stuck_run_that_placed_no_session_names_no_machine() {
            let mut rig = Rig::new();
            let run = rig.run_in(5, 1, State::Building);
            let cause = Cause::new(CauseStep::Start, "test");
            let event = Event::StateChanged {
                from: State::Building,
                to: State::Stuck,
            };
            rig.ledger.write(&run, &event, &cause).unwrap();
            assert_eq!(held_of(&mut rig, 5).machine, None);
        }

        #[test]
        fn a_finished_stuck_run_names_its_pull_request_and_session() {
            let mut rig = Rig::new();
            stuck_run_reporting(&rig, 5, true, Some(Some(FINISHED_PR)));
            let held = held_of(&mut rig, 5);
            assert_eq!(held.pr_url.as_deref(), Some(PR), "the events win");
            assert_eq!(held.sessions, vec![thread_of(5)]);
        }

        #[test]
        fn a_finished_stuck_run_with_no_reported_pull_request_falls_back_to_its_finished_one() {
            let mut rig = Rig::new();
            stuck_run_reporting(&rig, 5, false, Some(Some(FINISHED_PR)));
            let held = held_of(&mut rig, 5);
            assert_eq!(held.pr_url.as_deref(), Some(FINISHED_PR));
            assert_eq!(held.sessions, vec![thread_of(5)]);
        }

        /// A finished run whose events cannot be read keeps the pull request it finished with.
        #[test]
        fn a_held_up_run_whose_events_cannot_be_read_keeps_its_finished_pull_request() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:stuck"]);
            let run = stuck_run_reporting(&rig, 5, false, Some(Some(FINISHED_PR)));
            rig.pass();
            super::a_run_this_build_cannot_read::unreadable_row(&rig, &run);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let held = rig.status().held_up;
            assert_eq!(held.len(), 1, "{held:?}");
            assert_eq!(held[0].pr_url.as_deref(), Some(FINISHED_PR));
            assert!(held[0].workspaces.is_empty() && held[0].sessions.is_empty());
        }

        #[test]
        fn a_finished_stuck_run_with_no_pull_request_at_all_names_none() {
            let mut rig = Rig::new();
            stuck_run_reporting(&rig, 5, false, Some(None));
            let held = held_of(&mut rig, 5);
            assert_eq!(held.pr_url, None);
            assert_eq!(held.sessions, vec![thread_of(5)]);
        }

        /// A machine the builder's runs move to in a round.
        fn mover() -> MachineId {
            MachineId(uuid::Uuid::from_u128(0x3))
        }

        /// A second machine a run's rounds move to: after giving up `mover`, or in a later round.
        fn other_mover() -> MachineId {
            MachineId(uuid::Uuid::from_u128(0x4))
        }

        /// The workspace round `name` (`r1`, `f1`) of `issue` is made in.
        fn round_workspace(issue: u64, name: u128) -> WorkspaceId {
            WorkspaceId(uuid::Uuid::from_u128(
                0xc000 + u128::from(issue) * 0x10 + name,
            ))
        }

        fn steps(rig: &Rig, run: &RunId, steps: &[String]) {
            let cause = Cause::new(CauseStep::Start, "test");
            for step in steps {
                let event = Event::StepChanged { step: step.clone() };
                rig.ledger.write(run, &event, &cause).unwrap();
            }
        }

        fn resumed(issue: u64) -> Vec<String> {
            vec![
                format!("resume-machine 1 {}", mover()),
                format!("resume-workspace 1 {}", round_workspace(issue, 1)),
            ]
        }

        #[test]
        fn a_live_run_resumed_on_another_machine_names_both_workspaces_and_the_new_machine() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &[]);
            let run = rig.run_in(5, 1, State::Building);
            steps(
                &rig,
                &run,
                &[
                    vec![format!("workspace-created {}", workspace_of(5, 1))],
                    resumed(5),
                ]
                .concat(),
            );
            rig.pass();
            let live = rig.status().runs;
            assert_eq!(live.len(), 1, "{live:?}");
            assert_eq!(
                live[0].workspaces,
                vec![workspace_of(5, 1), round_workspace(5, 1)]
            );
            assert_eq!(live[0].machine, mover());
        }

        #[test]
        fn a_live_run_with_a_feedback_round_names_the_feedback_workspace() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &[]);
            let run = rig.run_in(5, 1, State::Building);
            steps(
                &rig,
                &run,
                &[
                    format!("workspace-created {}", workspace_of(5, 1)),
                    format!("feedback-machine 1 {}", mover()),
                    format!("feedback-workspace 1 {}", round_workspace(5, 2)),
                ],
            );
            rig.pass();
            let live = rig.status().runs;
            assert_eq!(live.len(), 1, "{live:?}");
            assert_eq!(
                live[0].workspaces,
                vec![workspace_of(5, 1), round_workspace(5, 2)]
            );
            assert_eq!(live[0].machine, mover());
        }

        #[test]
        fn a_run_names_a_round_workspace_once_and_keeps_the_claims_machine_without_a_round_machine()
        {
            let mut rig = Rig::new();
            rig.hub.issue(5, &[]);
            let run = rig.run_in(5, 1, State::Building);
            steps(
                &rig,
                &run,
                &[
                    format!("workspace-created {}", workspace_of(5, 1)),
                    format!("resume-workspace 1 {}", workspace_of(5, 1)),
                    format!("feedback-workspace 1 {}", round_workspace(5, 2)),
                    format!("feedback-workspace 1 {}", round_workspace(5, 2)),
                ],
            );
            rig.pass();
            let live = rig.status().runs;
            assert_eq!(live.len(), 1, "{live:?}");
            assert_eq!(
                live[0].workspaces,
                vec![workspace_of(5, 1), round_workspace(5, 2)]
            );
            assert_eq!(live[0].machine, builder_machine());
        }

        #[test]
        fn a_run_whose_round_gave_up_its_machine_forgets_the_workspace_made_there() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &[]);
            let run = rig.run_in(5, 1, State::Building);
            steps(
                &rig,
                &run,
                &[
                    format!("workspace-created {}", workspace_of(5, 1)),
                    format!("resume-machine 1 {}", mover()),
                    format!("resume-workspace 1 {}", round_workspace(5, 1)),
                    format!("resume-machine-given-up 1 {}", mover()),
                    format!("resume-machine 1 {}", other_mover()),
                    format!("resume-workspace 1 {}", round_workspace(5, 2)),
                ],
            );
            rig.pass();
            let live = rig.status().runs;
            assert_eq!(live.len(), 1, "{live:?}");
            assert_eq!(
                live[0].workspaces,
                vec![workspace_of(5, 1), round_workspace(5, 2)]
            );
            assert_eq!(live[0].machine, other_mover());
        }

        #[test]
        fn a_run_whose_round_gave_up_its_machine_after_the_workspace_names_only_the_build_workspace()
         {
            let mut rig = Rig::new();
            rig.hub.issue(5, &[]);
            let run = rig.run_in(5, 1, State::Building);
            let mut given_up = resumed(5);
            given_up.push(format!("resume-machine-given-up 1 {}", mover()));
            steps(
                &rig,
                &run,
                &[
                    vec![format!("workspace-created {}", workspace_of(5, 1))],
                    given_up,
                ]
                .concat(),
            );
            rig.pass();
            let live = rig.status().runs;
            assert_eq!(live.len(), 1, "{live:?}");
            assert_eq!(live[0].workspaces, vec![workspace_of(5, 1)]);
            assert_eq!(live[0].machine, builder_machine());
        }

        #[test]
        fn a_round_workspace_that_is_the_build_workspace_keeps_the_claims_machine() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &[]);
            let run = rig.run_in(5, 1, State::Building);
            steps(
                &rig,
                &run,
                &[
                    format!("workspace-created {}", workspace_of(5, 1)),
                    format!("resume-machine 1 {}", mover()),
                    format!("resume-workspace 1 {}", workspace_of(5, 1)),
                ],
            );
            rig.pass();
            let live = rig.status().runs;
            assert_eq!(live.len(), 1, "{live:?}");
            assert_eq!(live[0].workspaces, vec![workspace_of(5, 1)]);
            assert_eq!(live[0].machine, builder_machine());
        }

        #[test]
        fn a_live_run_resumed_then_given_feedback_names_every_workspace_oldest_first_and_the_newest_machine()
         {
            let mut rig = Rig::new();
            rig.hub.issue(5, &[]);
            let run = rig.run_in(5, 1, State::Building);
            steps(
                &rig,
                &run,
                &[
                    vec![format!("workspace-created {}", workspace_of(5, 1))],
                    resumed(5),
                    vec![
                        format!("feedback-machine 1 {}", other_mover()),
                        format!("feedback-workspace 1 {}", round_workspace(5, 2)),
                    ],
                ]
                .concat(),
            );
            rig.pass();
            let live = rig.status().runs;
            assert_eq!(live.len(), 1, "{live:?}");
            assert_eq!(
                live[0].workspaces,
                vec![
                    workspace_of(5, 1),
                    round_workspace(5, 1),
                    round_workspace(5, 2)
                ]
            );
            assert_eq!(live[0].machine, other_mover());
        }

        #[test]
        fn a_held_up_run_that_was_resumed_names_its_resume_workspace() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:stuck"]);
            let run = rig.run_in(5, 1, State::Building);
            steps(
                &rig,
                &run,
                &[
                    vec![format!("workspace-created {}", workspace_of(5, 1))],
                    resumed(5),
                ]
                .concat(),
            );
            let cause = Cause::new(CauseStep::Start, "test");
            rig.ledger
                .write(
                    &run,
                    &Event::StateChanged {
                        from: State::Building,
                        to: State::Stuck,
                    },
                    &cause,
                )
                .unwrap();
            rig.pass();
            let held = rig.status().held_up;
            assert_eq!(held.len(), 1, "{held:?}");
            assert_eq!(
                held[0].workspaces,
                vec![workspace_of(5, 1), round_workspace(5, 1)]
            );
        }

        #[test]
        fn a_finished_held_up_run_that_was_resumed_names_its_resume_workspace() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:stuck"]);
            let run = rig.run_in(5, 1, State::Building);
            steps(
                &rig,
                &run,
                &[
                    vec![format!("workspace-created {}", workspace_of(5, 1))],
                    resumed(5),
                ]
                .concat(),
            );
            let cause = Cause::new(CauseStep::Start, "test");
            for event in [
                Event::Stuck {
                    reason: "no".into(),
                    branch: None,
                    commits_ahead: None,
                },
                Event::StateChanged {
                    from: State::Building,
                    to: State::Stuck,
                },
                Event::Finished {
                    outcome: Outcome::Stuck,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
            ] {
                rig.ledger.write(&run, &event, &cause).unwrap();
            }
            rig.pass();
            let held = rig.status().held_up;
            assert_eq!(held.len(), 1, "{held:?}");
            assert_eq!(
                held[0].workspaces,
                vec![workspace_of(5, 1), round_workspace(5, 1)]
            );
        }

        #[test]
        fn a_held_up_run_is_let_go_once_its_issue_leaves_the_label() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:stuck"]);
            held_up_run(&rig, 5, 1, State::Stuck, "no");
            rig.pass();
            assert_eq!(rig.status().held_up.len(), 1);
            rig.hub.edit(5, |issue| issue.labels.clear());
            // A change made on GitHub is seen once the snapshot is read again.
            rig.clock.advance(SNAPSHOT_EVERY);
            rig.pass();
            assert!(rig.status().held_up.is_empty());
        }

        /// The label is the newest run's: an earlier attempt that went stuck is not held up
        /// again, nor a run whose outcome is not the label the issue carries.
        #[test]
        fn only_the_newest_run_of_the_issue_is_held_up_and_only_for_its_own_label() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:stuck"]);
            held_up_run(&rig, 5, 1, State::Stuck, "the first time");
            let newest = held_up_run(&rig, 5, 2, State::Stuck, "the second time");
            rig.hub.issue(6, &["factory:stuck"]);
            held_up_run(&rig, 6, 1, State::NeedsInfo, "Which login?");
            rig.pass();
            let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
            assert_eq!(held, vec![newest]);
        }

        /// A newer attempt that has not finished is the issue's newest run: an older one that
        /// finished stuck is not held up beside it.
        #[test]
        fn a_newer_unfinished_run_of_the_issue_is_held_up_alone() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:stuck"]);
            held_up_run(&rig, 5, 1, State::Stuck, "the first time");
            let newer = rig.run_in(5, 2, State::Stuck);
            rig.pass();
            let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
            assert_eq!(held, vec![newer]);
        }

        /// With no run finished stuck or needs-info, nothing past the snapshot is read for
        /// either label, and no issue is listed by its label.
        #[test]
        fn with_no_held_up_run_nothing_past_the_snapshot_is_read() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:stuck"]);
            rig.hub.issue(6, &["factory:needs-info"]);
            let report = rig.pass();
            assert!(report.failed.is_none(), "{report:?}");
            assert!(rig.status().held_up.is_empty());
            let read: Vec<Vec<String>> = rig
                .hub
                .calls()
                .into_iter()
                .filter(|args| {
                    args.iter().any(|a| a == "list") || args.join(" ").contains("resource(url:")
                })
                .collect();
            assert!(read.is_empty(), "{read:?}");
        }

        /// The label is read from the snapshot as the claims are: a refresh that fails ends the
        /// pass as failed, and the status keeps what the last good pass held up.
        #[test]
        fn a_failed_read_of_the_label_fails_the_pass_and_keeps_the_last_held_up_runs() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:stuck"]);
            let run = held_up_run(&rig, 5, 1, State::Stuck, "no");
            rig.pass();
            rig.clock.advance(SNAPSHOT_EVERY);
            rig.hub.fail("factory:stuck", 1);
            let report = rig.pass();
            assert!(report.failed.is_some(), "{report:?}");
            let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
            assert_eq!(held, vec![run]);
        }

        /// 200 open issues with `label`, numbered below every issue a test runs on, so the
        /// label's listing is cut and each issue a test runs on is past the cut.
        fn fill_the_listing(rig: &Rig, label: &str) {
            for n in 1..=200 {
                rig.hub.issue(n, &[label]);
            }
        }

        /// How many batched reads of issues' labels the passes so far made.
        fn batched_reads(rig: &Rig) -> usize {
            rig.hub
                .calls()
                .iter()
                .filter(|args| args.join(" ").contains("resource(url:"))
                .count()
        }

        #[test]
        fn a_run_on_an_issue_past_the_cut_is_held_up_while_its_issue_keeps_the_label() {
            let mut rig = Rig::new();
            fill_the_listing(&rig, "factory:stuck");
            rig.hub.issue(300, &["factory:stuck"]);
            let run = held_up_run(&rig, 300, 1, State::Stuck, "the gate failed 3 times");
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(
                rig.status().held_up,
                vec![HeldUp {
                    run,
                    kind: HeldUpKind::Stuck,
                    reason: "the gate failed 3 times".into(),
                    workspaces: vec![workspace_of(300, 1)],
                    pr_url: None,
                    sessions: vec![],
                    retryable: false,
                    approved_at: Some(LABELED_AT.into()),
                    machine: None,
                }]
            );
        }

        #[test]
        fn a_run_on_an_issue_past_the_cut_is_held_up_while_its_issue_needs_info() {
            let mut rig = Rig::new();
            fill_the_listing(&rig, "factory:needs-info");
            rig.hub.issue(300, &["factory:needs-info"]);
            let run = held_up_run(&rig, 300, 1, State::NeedsInfo, "Which login?");
            rig.pass();
            let held: Vec<(RunId, HeldUpKind)> = rig
                .status()
                .held_up
                .into_iter()
                .map(|h| (h.run, h.kind))
                .collect();
            assert_eq!(held, vec![(run, HeldUpKind::NeedsInfo)]);
        }

        #[test]
        fn past_the_cut_a_run_whose_issue_left_the_label_or_was_closed_is_not_held_up() {
            let mut rig = Rig::new();
            fill_the_listing(&rig, "factory:stuck");
            // A 201st, so the listing is cut without the issues the runs are on.
            rig.hub.issue(201, &["factory:stuck"]);
            rig.hub.issue(300, &[]);
            rig.hub.issue(301, &["factory:stuck"]);
            rig.hub.edit(301, |issue| issue.closed = true);
            // Moved on to another factory label: not the one its run is held up for.
            rig.hub.issue(302, &["factory:needs-info"]);
            held_up_run(&rig, 300, 1, State::Stuck, "left the label");
            held_up_run(&rig, 301, 1, State::Stuck, "closed");
            held_up_run(&rig, 302, 1, State::Stuck, "asked a question since");
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(
                rig.status().held_up.is_empty(),
                "{:?}",
                rig.status().held_up
            );
            assert_eq!(batched_reads(&rig), 1);
        }

        /// Judged as `gh issue list --label` judges it: the label alone, whatever other
        /// `factory:*` label the issue carries beside it.
        #[test]
        fn past_the_cut_an_issue_with_the_label_and_another_factory_label_is_held_up() {
            let mut rig = Rig::new();
            fill_the_listing(&rig, "factory:stuck");
            rig.hub.issue(300, &["factory:stuck", "factory:ready"]);
            let run = held_up_run(&rig, 300, 1, State::Stuck, "no");
            rig.pass();
            let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
            assert_eq!(held, vec![run]);
        }

        #[test]
        fn the_issues_a_cut_listing_left_out_are_read_in_one_call_per_pass() {
            let mut rig = Rig::new();
            fill_the_listing(&rig, "factory:stuck");
            let runs: Vec<RunId> = (300..303)
                .map(|n| {
                    rig.hub.issue(n, &["factory:stuck"]);
                    held_up_run(&rig, n, 1, State::Stuck, "no")
                })
                .collect();
            rig.pass();
            let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
            assert_eq!(held, runs);
            assert_eq!(batched_reads(&rig), 1);
            rig.pass();
            assert_eq!(batched_reads(&rig), 2, "each pass reads them again, once");
        }

        /// A cut listing still holds up the runs on the issues it returned, and the batched read
        /// asks only for the issues it left out.
        #[test]
        fn a_cut_listing_holds_up_its_own_issues_runs_and_reads_only_the_rest() {
            let mut rig = Rig::new();
            fill_the_listing(&rig, "factory:stuck");
            let listed = held_up_run(&rig, 5, 1, State::Stuck, "listed");
            rig.hub.issue(300, &["factory:stuck"]);
            let past = held_up_run(&rig, 300, 1, State::Stuck, "past the cut");
            rig.pass();
            let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
            assert_eq!(held, vec![listed, past]);
            let reads: Vec<Vec<String>> = rig
                .hub
                .calls()
                .into_iter()
                .filter(|args| args.join(" ").contains("resource(url:"))
                .collect();
            assert_eq!(reads.len(), 1, "{reads:?}");
            let asks = |n: u64| {
                let url = format!("/issues/{n}");
                reads[0].iter().any(|arg| arg.ends_with(&url))
            };
            assert!(asks(300), "{:?}", reads[0]);
            assert!(!asks(5), "{:?}", reads[0]);
        }

        /// Past 100 missing issues the read takes a call per hundred, and a failed one fails the
        /// pass as a failed listing does, keeping what the last good pass held up.
        #[test]
        fn more_than_100_issues_past_the_cut_are_read_100_to_a_call_and_any_failed_call_fails_the_pass()
         {
            let mut rig = Rig::new();
            fill_the_listing(&rig, "factory:stuck");
            let runs: Vec<RunId> = (300..=400)
                .map(|n| {
                    rig.hub.issue(n, &["factory:stuck"]);
                    held_up_run(&rig, n, 1, State::Stuck, "no")
                })
                .collect();
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
            assert_eq!(held, runs);
            assert_eq!(batched_reads(&rig), 2);
            // Issue 400 is the 101st asked for, so only the second call reads it.
            rig.hub.fail("/issues/400", 1);
            let report = rig.pass();
            assert!(report.failed.is_some(), "{report:?}");
            assert_eq!(batched_reads(&rig), 4);
            let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
            assert_eq!(held, runs);
        }

        #[test]
        fn an_uncut_listing_makes_no_batched_read() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:stuck"]);
            rig.hub.issue(6, &[]);
            let run = held_up_run(&rig, 5, 1, State::Stuck, "no");
            held_up_run(&rig, 6, 1, State::Stuck, "left the label");
            rig.pass();
            let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
            assert_eq!(held, vec![run]);
            assert_eq!(batched_reads(&rig), 0);
        }

        /// The batched read fails the pass as a failed listing does, and the status keeps what
        /// the last good pass held up.
        #[test]
        fn a_failed_batched_read_fails_the_pass_and_keeps_the_last_held_up_runs() {
            let mut rig = Rig::new();
            fill_the_listing(&rig, "factory:stuck");
            rig.hub.issue(300, &["factory:stuck"]);
            let run = held_up_run(&rig, 300, 1, State::Stuck, "no");
            rig.pass();
            rig.hub.fail("resource(url:", 1);
            let report = rig.pass();
            assert!(report.failed.is_some(), "{report:?}");
            let held: Vec<RunId> = rig.status().held_up.into_iter().map(|h| h.run).collect();
            assert_eq!(held, vec![run]);
        }
    }

    mod feedback_and_the_fleets_slots {
        use super::*;

        /// A tracker that says how many run slots the fleet has free while the feedback of a
        /// pull request is read, and finds none.
        struct Watching {
            inner: Arc<crate::factory::pass::testing::Hub>,
            book: Arc<Book>,
            free_during_reads: Mutex<Vec<u32>>,
            /// What the read finds.
            found: Vec<crate::factory::github::Feedback>,
        }

        impl crate::factory::github::Tracker for Watching {
            fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
                // The hub does not know a pull request's draft state.
                if args.first().map(String::as_str) == Some("pr")
                    && args.get(1).map(String::as_str) == Some("ready")
                {
                    return Ok(String::new());
                }
                self.inner.gh(args)
            }

            fn label_writes(&self, repo: &str) -> u64 {
                self.inner.label_writes(repo)
            }

            fn pull_request(
                &self,
                _: &str,
                number: u64,
            ) -> Result<Option<crate::factory::github::PullRequest>, TrackerError> {
                Ok(Some(crate::factory::github::PullRequest {
                    number,
                    is_draft: false,
                    open: true,
                    merged: false,
                    head_ref: "fac/3-1".into(),
                    cross_repository: false,
                    base_ref: "main".into(),
                    head_sha: SHA.into(),
                    mergeable: crate::factory::github::Mergeable::Mergeable,
                    created_at: "2026-10-29T05:50:00Z".into(),
                }))
            }

            fn pr_feedback(
                &self,
                _: &str,
                _: u64,
                _: &str,
                _: &str,
                _: &[String],
            ) -> Result<Vec<crate::factory::github::Feedback>, TrackerError> {
                let free = self.book.runs_free(1);
                self.free_during_reads.lock().unwrap().push(free);
                Ok(self.found.clone())
            }

            fn activity_since(
                &self,
                _: &str,
                _: u64,
                _: &str,
                _: &[String],
            ) -> Result<crate::factory::github::Activity, TrackerError> {
                Ok(crate::factory::github::Activity {
                    comments: Vec::new(),
                    body_edit: None,
                    dropped: Vec::new(),
                })
            }
        }

        impl Commenting for Watching {
            fn hide(&self, text: &str) -> String {
                text.to_owned()
            }
        }

        /// A run of issue 3 whose pull request is open and whose session ran.
        fn in_pr_open(rig: &Rig) -> RunId {
            let run = rig.run_in(3, 1, State::Building);
            let cause = Cause::new(CauseStep::Start, "test");
            let write = |event: Event| rig.ledger.write(&run, &event, &cause).unwrap();
            write(Event::SessionLaunched {
                thread_id: "t-1".into(),
                worktree: Some(WorkspaceId(uuid::Uuid::from_u128(0x44)).to_string()),
                branch: Some("fac/3-1".into()),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: Some("Issue 3".into()),
            });
            write(Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
            });
            write(Event::StateChanged {
                from: State::Building,
                to: State::PrOpen,
            });
            rig.hub.issue(3, &["factory:pr-open"]);
            run
        }

        #[test]
        fn a_read_that_finds_nothing_holds_no_slot_while_it_waits_on_github() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            in_pr_open(&rig);
            let book = Arc::new(Book::default());
            let watching = Arc::new(Watching {
                inner: rig.hub.clone(),
                book: book.clone(),
                free_during_reads: Mutex::new(Vec::new()),
                found: Vec::new(),
            });
            let world = World {
                credential: None,
                project: &rig.project,
                lease: &rig.lease,
                guard: rig.guard.as_ref(),
                tracker: &*watching,
                worker: &rig.worker,
                view: &rig.view,
                ledger: &rig.ledger,
                store: &rig.store,
                me: me(),
                shared: &rig.shared,
                book: &book,
                clock: &*rig.clock,
            };
            let report = run(&world, &mut rig.memo);
            assert_eq!(report.failed, None, "{report:?}");
            let free = watching.free_during_reads.lock().unwrap().clone();
            assert!(!free.is_empty(), "the feedback was read: {report:?}");
            assert!(
                free.iter().all(|free| *free == 1),
                "the one slot was taken during a read that started no round: {free:?}"
            );
            assert_eq!(book.runs_free(1), 1);
        }

        fn review() -> crate::factory::github::Feedback {
            crate::factory::github::Feedback {
                id: "pr-comment:9".into(),
                author: "tom".into(),
                kind: crate::factory::github::FeedbackKind::PrComment,
                created_at: "2099-01-01T00:00:00Z".into(),
                body: "please rename it".into(),
                inline: Vec::new(),
                inline_unread: 0,
            }
        }

        /// One pass of `rig` over a tracker that finds `found`, with `book` as the fleet's.
        fn pass_finding(
            rig: &mut Rig,
            book: &Arc<Book>,
            found: Vec<crate::factory::github::Feedback>,
        ) -> PassReport {
            let watching = Arc::new(Watching {
                inner: rig.hub.clone(),
                book: book.clone(),
                free_during_reads: Mutex::new(Vec::new()),
                found,
            });
            let world = World {
                credential: None,
                project: &rig.project,
                lease: &rig.lease,
                guard: rig.guard.as_ref(),
                tracker: &*watching,
                worker: &rig.worker,
                view: &rig.view,
                ledger: &rig.ledger,
                store: &rig.store,
                me: me(),
                shared: &rig.shared,
                book,
                clock: &*rig.clock,
            };
            run(&world, &mut rig.memo)
        }

        /// The builder, which takes two sessions and runs one of another run, at `version`, with
        /// the record of `session` when one is given.
        fn builder_running_one(version: u64, session: Option<Record<Session>>) -> StoreView {
            let mut view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(Record {
                    version,
                    ..sample(builder_machine(), 1)
                })
                .held(
                    builder_machine(),
                    MachineHeld {
                        logins: vec![LOGIN.into()],
                        skill: true,
                        ..Default::default()
                    },
                );
            if let Some(session) = session {
                view = view.session(session);
            }
            view.build()
        }

        /// A feedback round placed on the builder holds it against another project's claims
        /// once its pass has ended, until the builder's samples are newer than the round's
        /// session: then the round's session, if it still runs, is in the samples alone.
        #[test]
        fn a_feedback_round_holds_its_machine_until_a_sample_shows_its_session() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 3);
            rig.shared.limits.insert(builder_machine(), limits(2));
            rig.shared.project_factory.insert(
                other_project(),
                ProjectFactory {
                    on: true,
                    logins: vec![LOGIN.into()],
                    ..Default::default()
                },
            );
            rig.view = builder_running_one(3, None);
            let run = in_pr_open(&rig);
            let book = Arc::new(Book::default());
            let report = pass_finding(&mut rig, &book, vec![review()]);
            assert_eq!(report.failed, None, "{report:?}");
            assert!(
                report
                    .runs
                    .iter()
                    .any(|(r, said)| *r == run && said.contains("Decided")),
                "{report:?}"
            );
            let mut other = Rig::new();
            other.project.id = other_project();
            other.shared = rig.shared.clone();
            other.book = book.clone();
            other.view = builder_running_one(3, None);
            other.hub.ready(7);
            let theirs = other.pass();
            assert!(other.claimed_issues().is_empty(), "{theirs:?}");
            let reason = waiting_reason(&theirs, 7).unwrap_or_default();
            assert!(
                reason.starts_with("no machine can take it now")
                    && reason.contains("builder: sessions 2 at limit 2"),
                "{reason}"
            );

            // The round's session starts on the builder, and the run's pass reads its ledger.
            let workspace = WorkspaceId(uuid::Uuid::from_u128(0x3f1));
            let session = SessionId(uuid::Uuid::from_u128(0x3f2));
            rig.ledger
                .write(
                    &run,
                    &Event::SessionLaunched {
                        thread_id: session.to_string(),
                        worktree: Some(workspace.to_string()),
                        branch: Some("fac/3-1".into()),
                        model_instance: None,
                        model: None,
                        model_options: None,
                        resumed_from: None,
                        base: Some("main".into()),
                        title: Some("Issue 3".into()),
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
            pass_finding(&mut rig, &book, Vec::new());
            // The round's session has run and ended, and the builder's sample after its record
            // shows the one session of the other run: the round holds the builder no more.
            other.view = builder_running_one(
                6,
                Some(Record {
                    owner: builder_machine(),
                    version: 4,
                    deleted: false,
                    body: Session {
                        id: session,
                        workspace,
                        terminal: TerminalId(uuid::Uuid::from_u128(0x3f3)),
                        model: "opus".into(),
                        state: SessionState::Finished,
                        name: None,
                    },
                }),
            );
            let theirs = other.pass();
            assert_eq!(other.claimed_issues(), vec![7], "{theirs:?}");
        }

        /// As `a_feedback_round_holds_its_machine_until_a_sample_shows_its_session`: the run of
        /// `in_pr_open` on a builder that takes two sessions and runs one, beside another
        /// project of the same login on `book`.
        fn round_beside_another(book: &Arc<Book>) -> (Rig, Rig, RunId) {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 3);
            rig.shared.limits.insert(builder_machine(), limits(2));
            rig.shared.project_factory.insert(
                other_project(),
                ProjectFactory {
                    on: true,
                    logins: vec![LOGIN.into()],
                    ..Default::default()
                },
            );
            rig.view = builder_running_one(3, None);
            let run = in_pr_open(&rig);
            let mut other = Rig::new();
            other.project.id = other_project();
            other.shared = rig.shared.clone();
            other.book = book.clone();
            other.view = builder_running_one(3, None);
            other.hub.ready(7);
            (rig, other, run)
        }

        /// Every write of a run event of issue 3 whose record holds `text` fails from now on.
        fn fail_writes_of_3_holding(rig: &Rig, text: &str) {
            let conn = rusqlite::Connection::open(rig._dir.path().join("foundry.db")).unwrap();
            conn.execute_batch(&format!(
                "CREATE TRIGGER fail_3 BEFORE INSERT ON factory_records \
                 WHEN NEW.kind = 'run_event' AND NEW.id LIKE 'rawphp__softfac__3__%' \
                 AND NEW.record LIKE '%{text}%' \
                 BEGIN SELECT RAISE(ABORT, 'the write failed'); END;"
            ))
            .unwrap();
        }

        /// Holds the lease until the book holds a machine for this project, then loses it.
        struct LostOncePicked {
            book: Arc<Book>,
        }

        impl Guard for LostOncePicked {
            fn check(&self) -> Result<u64, LeaseLost> {
                if self
                    .book
                    .lock()
                    .holds
                    .get(&project_id())
                    .is_some_and(|holds| !holds.is_empty())
                {
                    Err(LeaseLost {
                        reason: "the test's guard lost the lease once a machine was picked".into(),
                    })
                } else {
                    Ok(1)
                }
            }
        }

        /// The round picks the builder, and its step fails before the round records the
        /// machine: nothing will make that session, so the builder is not held for it.
        #[test]
        fn a_round_whose_step_fails_before_it_records_its_machine_holds_nothing() {
            let book = Arc::new(Book::default());
            let (mut rig, mut other, run) = round_beside_another(&book);
            fail_writes_of_3_holding(&rig, feedback::MACHINE);
            let report = pass_finding(&mut rig, &book, vec![review()]);
            assert!(
                report
                    .runs
                    .iter()
                    .any(|(r, said)| *r == run && said.starts_with("error: ")),
                "{report:?}"
            );
            assert!(
                !rig.ledger.read(&run).unwrap().iter().any(|event| {
                    event.data["step"]
                        .as_str()
                        .is_some_and(|step| step.starts_with(feedback::MACHINE))
                }),
                "the round recorded no machine"
            );
            let theirs = other.pass();
            assert_eq!(other.claimed_issues(), vec![7], "{theirs:?}");
        }

        /// The round picks the builder, and its pass loses the lease before the round records
        /// the machine: the builder is not held for it.
        #[test]
        fn a_round_whose_pass_loses_the_lease_before_it_records_its_machine_holds_nothing() {
            let book = Arc::new(Book::default());
            let (mut rig, mut other, _) = round_beside_another(&book);
            rig.guard = Box::new(LostOncePicked { book: book.clone() });
            let report = pass_finding(&mut rig, &book, vec![review()]);
            assert!(report.lease_lost, "{report:?}");
            let theirs = other.pass();
            assert_eq!(other.claimed_issues(), vec![7], "{theirs:?}");
        }

        /// The daemon restarts after a round was placed on the builder and before its session
        /// started: the book seeded from the ledger holds the builder for the round.
        #[test]
        fn a_round_placed_before_a_restart_holds_its_machine_once_the_book_is_seeded() {
            let book = Arc::new(Book::default());
            let (mut rig, _, _) = round_beside_another(&book);
            let report = pass_finding(&mut rig, &book, vec![review()]);
            assert_eq!(report.failed, None, "{report:?}");
            let restarted = Arc::new(Book::default());
            seed(&restarted, &rig.ledger, project_id(), REPO).unwrap();
            let (_, mut other, _) = round_beside_another(&restarted);
            let theirs = other.pass();
            assert!(other.claimed_issues().is_empty(), "{theirs:?}");
            let reason = waiting_reason(&theirs, 7).unwrap_or_default();
            assert!(
                reason.starts_with("no machine can take it now")
                    && reason.contains("builder: sessions 2 at limit 2"),
                "{reason}"
            );
        }

        /// The round records its machine, and the run then stops stuck before the round's
        /// session started: nothing will make that session, so the builder is not held for it,
        /// in this book or in one seeded after a restart.
        #[test]
        fn a_round_whose_run_stops_stuck_after_it_recorded_its_machine_holds_it_no_more() {
            let book = Arc::new(Book::default());
            let (mut rig, mut other, run) = round_beside_another(&book);
            let report = pass_finding(&mut rig, &book, vec![review()]);
            assert!(
                report
                    .runs
                    .iter()
                    .any(|(r, said)| *r == run && said.contains("Decided")),
                "{report:?}"
            );
            rig.ledger
                .write(
                    &run,
                    &Event::StateChanged {
                        from: State::PrOpen,
                        to: State::Stuck,
                    },
                    &Cause::new(CauseStep::Forward, "test"),
                )
                .unwrap();
            pass_finding(&mut rig, &book, Vec::new());
            let theirs = other.pass();
            assert_eq!(other.claimed_issues(), vec![7], "{theirs:?}");
            let restarted = Arc::new(Book::default());
            seed(&restarted, &rig.ledger, project_id(), REPO).unwrap();
            let (_, mut after, _) = round_beside_another(&restarted);
            let theirs = after.pass();
            assert_eq!(after.claimed_issues(), vec![7], "{theirs:?}");
        }

        /// A read found feedback that waited for a slot. On the next pass, before the read is
        /// due again, the step checks a round could start with a pick that holds nothing, then
        /// reads no new feedback and starts none: the builder's one free session is still free
        /// for this pass's claim.
        #[test]
        fn a_check_that_a_round_could_start_holds_no_machine() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 2);
            rig.shared.limits.insert(builder_machine(), limits(2));
            rig.view = builder_running_one(3, None);
            let run = in_pr_open(&rig);
            let book = Arc::new(Book::default());
            let other = book.ticket(other_project());
            assert!(book.begin(
                other,
                Held {
                    runs: 2,
                    gates: 0,
                    ..Held::default()
                },
            ));
            rig.hub.ready(7);
            pass_finding(&mut rig, &book, vec![review()]);
            assert_eq!(rig.status().feedback_waiting.len(), 1);
            assert!(rig.claimed_issues().is_empty());
            book.finish(other, Held::default());
            let report = pass_finding(&mut rig, &book, Vec::new());
            assert!(
                !report
                    .runs
                    .iter()
                    .any(|(r, said)| *r == run && said.contains("Decided")),
                "{report:?}"
            );
            assert_eq!(rig.claimed_issues(), vec![7], "{report:?}");
        }

        #[test]
        fn feedback_that_is_found_with_a_slot_free_starts_its_round_and_the_run_holds_the_slot() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            let run = in_pr_open(&rig);
            let book = Arc::new(Book::default());
            let report = pass_finding(&mut rig, &book, vec![review()]);
            assert_eq!(report.failed, None, "{report:?}");
            let said = report
                .runs
                .iter()
                .filter(|(r, _)| *r == run)
                .map(|(_, said)| said.clone())
                .collect::<Vec<_>>()
                .join(" | ");
            assert!(said.contains("Decided"), "{said}");
            assert_eq!(book.runs_free(1), 0, "the round holds the one slot");
        }

        #[test]
        fn feedback_that_is_found_with_no_slot_free_waits_and_takes_nothing() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            in_pr_open(&rig);
            let book = Arc::new(Book::default());
            let other = book.ticket(other_project());
            assert!(book.begin(
                other,
                Held {
                    runs: 1,
                    gates: 0,
                    ..Held::default()
                },
            ));
            let report = pass_finding(&mut rig, &book, vec![review()]);
            assert_eq!(report.failed, None, "{report:?}");
            let waiting = &rig.status().feedback_waiting;
            assert_eq!(waiting.len(), 1, "{report:?}");
            assert_eq!(waiting[0].reason, NO_SLOT);
            assert_eq!(
                book.runs_free(1),
                0,
                "only the other project's slot is held"
            );
        }
    }

    mod the_book_follows_the_ledger {
        use super::*;
        use crate::factory::github::{Commenting, Tracker};

        /// The hub as a tracker whose status comment cannot be written, as a `gh` that fails
        /// after the claim has landed does.
        struct StatusFails(Arc<crate::factory::pass::testing::Hub>);

        impl Tracker for StatusFails {
            fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
                self.0.gh(args)
            }

            fn label_writes(&self, repo: &str) -> u64 {
                self.0.label_writes(repo)
            }
        }

        impl Commenting for StatusFails {
            fn hide(&self, text: &str) -> String {
                text.to_owned()
            }

            fn upsert_status_comment(
                &self,
                _: &str,
                _: u64,
                _: &str,
                _: Option<&str>,
                _: &str,
            ) -> Result<(), TrackerError> {
                Err(TrackerError::Other {
                    kind: crate::factory::github::OtherKind::Failed,
                    message: "the status comment could not be written".into(),
                })
            }
        }

        fn pass_over(rig: &mut Rig, tracker: &dyn Commenting, book: &Book) -> PassReport {
            let world = World {
                credential: None,
                project: &rig.project,
                lease: &rig.lease,
                guard: rig.guard.as_ref(),
                tracker,
                worker: &rig.worker,
                view: &rig.view,
                ledger: &rig.ledger,
                store: &rig.store,
                me: me(),
                shared: &rig.shared,
                book,
                clock: &*rig.clock,
            };
            run(&world, &mut rig.memo)
        }

        #[test]
        fn a_run_carried_on_from_its_claim_holds_a_slot_before_the_claims_read_them() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            let run = RunId::new(REPO, 5, 1).unwrap();
            rig.hub.issue(5, &["factory:triage"]);
            rig.hub
                .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                5,
                LOGIN,
                &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
            );
            rig.hub.ready(6);
            let report = rig.pass();
            assert!(rig.claimed_issues().is_empty(), "{report:?}");
            assert_eq!(waiting_reason(&report, 6).as_deref(), Some(NO_SLOT));
            assert_eq!(rig.book.runs_free(1), 0, "the carried run holds the slot");
        }

        #[test]
        fn a_run_carried_on_and_a_claim_both_fit_when_two_slots_are_free() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 2);
            let run = RunId::new(REPO, 5, 1).unwrap();
            rig.hub.issue(5, &["factory:triage"]);
            rig.hub
                .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                5,
                LOGIN,
                &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
            );
            rig.hub.ready(6);
            let report = rig.pass();
            assert_eq!(rig.claimed_issues(), vec![6], "{report:?}");
            assert_eq!(rig.book.runs_free(2), 0, "both runs hold a slot");
        }

        #[test]
        fn a_claim_that_errors_after_it_recorded_keeps_its_slot() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            rig.hub.ready(5);
            let book = Book::default();
            let tracker = StatusFails(rig.hub.clone());
            let report = pass_over(&mut rig, &tracker, &book);
            assert!(report.failed.is_some(), "{report:?}");
            assert!(
                !rig.ledger
                    .read(&RunId::new(REPO, 5, 1).unwrap())
                    .unwrap()
                    .is_empty(),
                "the claim was recorded"
            );
            assert_eq!(
                book.runs_free(1),
                0,
                "another project's pass must not take the slot of a run that is going"
            );
        }
    }

    mod seeding_the_book {
        use super::*;

        #[test]
        fn a_project_whose_pass_has_not_begun_counts_what_its_ledger_holds_once_seeded() {
            let rig = Rig::new();
            rig.run_in(3, 1, State::Building);
            let book = Book::default();
            seed(&book, &rig.ledger, project_id(), REPO).unwrap();
            assert_eq!(book.runs_free(3), 2);
        }

        #[test]
        fn seeding_again_counts_the_runs_once() {
            let rig = Rig::new();
            rig.run_in(3, 1, State::Building);
            let book = Book::default();
            seed(&book, &rig.ledger, project_id(), REPO).unwrap();
            seed(&book, &rig.ledger, project_id(), REPO).unwrap();
            assert_eq!(book.runs_free(3), 2);
        }

        #[test]
        fn a_pass_begun_before_the_seed_changes_nothing_after_it() {
            let rig = Rig::new();
            rig.run_in(3, 1, State::Building);
            let book = Book::default();
            let stale = book.ticket(project_id());
            seed(&book, &rig.ledger, project_id(), REPO).unwrap();
            book.finish(stale, Held::default());
            assert!(!book.take_run(stale, 9));
            assert_eq!(book.runs_free(3), 2, "the seed stands");
        }

        #[test]
        fn a_project_forgotten_holds_nothing_even_when_it_was_seeded() {
            let rig = Rig::new();
            rig.run_in(3, 1, State::Building);
            let book = Book::default();
            seed(&book, &rig.ledger, project_id(), REPO).unwrap();
            book.forget(project_id());
            assert_eq!(book.runs_free(3), 3);
        }
    }

    mod a_failed_claim_keeps_what_the_pass_reserved {
        use super::*;

        /// Every write of a run event of `issue` that names a state change fails from now on, as
        /// a store that fails after the claim recorded its run does.
        fn fail_state_change_of(rig: &Rig, issue: u64) {
            let conn = rusqlite::Connection::open(rig._dir.path().join("foundry.db")).unwrap();
            conn.execute_batch(&format!(
                "CREATE TRIGGER fail_issue_{issue} BEFORE INSERT ON factory_records \
                 WHEN NEW.kind = 'run_event' AND NEW.id LIKE 'rawphp__softfac__{issue}__%' \
                 AND NEW.record LIKE '%state_changed%' \
                 BEGIN SELECT RAISE(ABORT, 'the write failed'); END;"
            ))
            .unwrap();
        }

        #[test]
        fn a_claim_placed_and_started_earlier_still_holds_its_machine_after_a_later_claim_fails() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 5);
            // Only the builder takes a session, and it takes two.
            rig.shared.limits.insert(builder_machine(), limits(2));
            for issue in [5, 6, 7] {
                rig.hub.ready(issue);
            }
            // The fleet shows the workspace of 5 ready, so its session starts in the claim's own
            // advance: the run holds no machine reservation in the ledger from then on.
            let terminal = TerminalId(uuid::Uuid::from_u128(0x78));
            rig.view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), 0))
                .held(
                    builder_machine(),
                    MachineHeld {
                        logins: vec![LOGIN.into()],
                        skill: true,
                        ..Default::default()
                    },
                )
                .workspace(Record {
                    owner: builder_machine(),
                    version: 1,
                    deleted: false,
                    body: Workspace {
                        id: WorkspaceId(uuid::Uuid::from_u128(0x77)),
                        project: project_id(),
                        name: "fac/5-1".into(),
                        branch: "fac/5-1".into(),
                        base: "main".into(),
                        setup: Some(terminal),
                    },
                })
                .terminal(Record {
                    owner: builder_machine(),
                    version: 1,
                    deleted: false,
                    body: foundry_proto::record::Terminal {
                        id: terminal,
                        workspace: WorkspaceId(uuid::Uuid::from_u128(0x77)),
                        state: foundry_proto::state::TerminalState::Exited,
                        exit_code: Some(0),
                    },
                })
                .build();
            fail_state_change_of(&rig, 6);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(
                rig.ledger
                    .read(&RunId::new(REPO, 6, 1).unwrap())
                    .is_ok_and(|events| !events.is_empty()),
                "the claim of 6 recorded its run before it failed: {report:?}"
            );
            assert!(
                report
                    .runs
                    .iter()
                    .any(|(run, said)| run.issue() == 5 && said.contains("session started")),
                "the session of 5 started: {report:?}"
            );
            assert!(
                !rig.claimed_issues().contains(&7),
                "5 and 6 hold the builder's two sessions: {report:?}"
            );
            let reason = waiting_reason(&report, 7).unwrap_or_default();
            assert!(reason.contains("no machine"), "{reason}");
        }

        #[test]
        fn a_claim_that_fails_after_it_recorded_keeps_its_slot_against_the_next_ready_issue() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            rig.hub.ready(5);
            rig.hub.ready(6);
            fail_state_change_of(&rig, 5);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(rig.claimed_issues(), vec![5], "{report:?}");
            assert_eq!(waiting_reason(&report, 6).as_deref(), Some(NO_SLOT));
        }
    }

    mod a_pass_that_panics_after_a_carried_run_recorded {
        use super::*;
        use crate::factory::github::Tracker;

        /// The hub, but every call made once `run` has its `claimed` event panics, as an answer
        /// of a shape nobody expected does in the middle of a step.
        struct PanicsOnceClaimed {
            hub: Arc<Hub>,
            store: Arc<Mutex<Store>>,
            run: RunId,
        }

        impl Tracker for PanicsOnceClaimed {
            fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
                let claimed = self
                    .store
                    .lock()
                    .unwrap()
                    .run_has_event(&self.run, "claimed")
                    .unwrap();
                if claimed {
                    panic!("an answer of a shape nobody expected");
                }
                self.hub.gh(args)
            }

            fn label_writes(&self, repo: &str) -> u64 {
                self.hub.label_writes(repo)
            }
        }

        #[test]
        fn leaves_the_slot_of_the_run_it_recorded_held_in_the_book() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            let run = RunId::new(REPO, 5, 1).unwrap();
            rig.hub.issue(5, &["factory:triage"]);
            rig.hub
                .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                5,
                LOGIN,
                &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
            );
            rig.tracker = Hiding::new(
                Arc::new(PanicsOnceClaimed {
                    hub: rig.hub.clone(),
                    store: rig.store.clone(),
                    run: run.clone(),
                }),
                Arc::new(|text: &str| text.to_string()),
            );
            let report = rig.pass();
            assert_eq!(
                report.failed.as_deref(),
                Some("the pass panicked"),
                "{report:?}"
            );
            assert!(
                !rig.ledger.read(&run).unwrap().is_empty(),
                "the takeover recorded its run before the panic"
            );
            assert_eq!(
                rig.book.runs_free(1),
                0,
                "no other project's pass may take the slot of a run that is going"
            );
        }
    }

    mod a_finished_run_this_build_cannot_fully_read {
        use super::a_run_this_build_cannot_read::unreadable_row;
        use super::*;
        use crate::factory::ledger::events::Outcome;

        #[test]
        fn is_noted_by_the_sweep_and_does_not_fail_the_pass() {
            let mut rig = Rig::new();
            let run = rig.run_in(5, 1, State::Building);
            rig.ledger
                .write(
                    &run,
                    &Event::Finished {
                        outcome: Outcome::PrOpen,
                        total_ms: 0,
                        gate_attempts: 0,
                        review_cycles: None,
                        pr_url: None,
                        pr_end: None,
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
            unreadable_row(&rig, &run);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert!(
                report.runs.contains(&(run, UNREADABLE_SWEPT.into())),
                "the run is noted: {report:?}"
            );
        }
    }

    mod the_finished_runs_across_a_change_of_lease_holder {
        use super::*;
        use crate::factory::ledger::events::Outcome;

        #[test]
        fn a_run_finished_at_a_higher_generation_comes_first_whatever_its_version() {
            let mut rig = Rig::new();
            let finished = Event::Finished {
                outcome: Outcome::PrOpen,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            };
            let cause = Cause::new(CauseStep::Start, "test");
            // This machine finishes run 3 late in its own versions, at generation 1.
            let first = rig.run_in(3, 1, State::Building);
            for n in 0..20 {
                rig.ledger
                    .write(
                        &first,
                        &Event::StepChanged {
                            step: format!("padding {n}"),
                        },
                        &cause,
                    )
                    .unwrap();
            }
            rig.ledger.write(&first, &finished, &cause).unwrap();
            // The lease passes to another machine, whose versions start low and whose
            // generation is higher: it finishes run 4 last.
            let second = rig.run_in(4, 1, State::Building);
            let taker_id = MachineId(uuid::Uuid::from_u128(0x3));
            let (_taker_dir, taker_store) = open_store();
            let taker = Ledger::new(
                taker_store.clone(),
                taker_id,
                2,
                crate::factory::ledger::testing::shown(),
            );
            taker.write(&second, &finished, &cause).unwrap();
            // Its record reaches this machine as a synced one does.
            let synced = taker_store
                .lock()
                .unwrap()
                .factory_since(taker_id, 0, 10)
                .unwrap();
            assert_eq!(synced.len(), 1);
            assert!(
                synced[0].version < 5,
                "a low version: {}",
                synced[0].version
            );
            rig.store
                .lock()
                .unwrap()
                .apply_factory(&synced[0], taker_id)
                .unwrap();
            rig.pass();
            let runs: Vec<RunId> = rig
                .status()
                .finished
                .iter()
                .map(|finished| finished.run.clone())
                .collect();
            assert_eq!(runs, vec![second, first]);
        }
    }

    mod the_sweep_when_the_store_fails {
        use super::*;
        use crate::factory::ledger::events::Outcome;

        fn finish(rig: &Rig, run: &RunId) {
            rig.ledger
                .write(
                    run,
                    &Event::Finished {
                        outcome: Outcome::PrOpen,
                        total_ms: 0,
                        gate_attempts: 0,
                        review_cycles: None,
                        pr_url: None,
                        pr_end: None,
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
        }

        /// A finished run of `issue`.
        pub(super) fn finished(rig: &Rig, issue: u64) -> RunId {
            let run = rig.run_in(issue, 1, State::Building);
            finish(rig, &run);
            run
        }

        pub(super) fn workspace_of(issue: u64) -> WorkspaceId {
            WorkspaceId(uuid::Uuid::from_u128(0xa00 + u128::from(issue)))
        }

        /// The fleet with the build workspace of each of `issues` live on the builder.
        pub(super) fn fleet_with(issues: &[u64]) -> StoreView {
            let mut view = StoreView::builder().online(me()).online(builder_machine());
            for issue in issues {
                view = view.workspace(Record {
                    owner: builder_machine(),
                    version: 1,
                    deleted: false,
                    body: Workspace {
                        id: workspace_of(*issue),
                        project: project_id(),
                        name: format!("fac/{issue}-1"),
                        branch: format!("fac/{issue}-1"),
                        base: "main".into(),
                        setup: None,
                    },
                });
            }
            view.build()
        }

        /// From the archive of `issue`'s workspace on, every read of the store fails with an
        /// error that is not a decode error: the table is gone, as a store that fails does.
        fn break_store_when_archived(rig: &Rig, issue: u64) {
            break_store_with(rig, issue, "ALTER TABLE factory_records RENAME TO gone");
        }

        /// The same, with `sql` run on the database as the store's failure.
        pub(super) fn break_store_with(rig: &Rig, issue: u64, sql: &'static str) {
            let path = rig._dir.path().join("foundry.db");
            *rig.worker.after_archive.lock().unwrap() = Some(Box::new(move |archived| {
                if archived == workspace_of(issue) {
                    rusqlite::Connection::open(&path)
                        .unwrap()
                        .execute_batch(sql)
                        .unwrap();
                }
            }));
        }

        fn unreadable_notes(report: &PassReport) -> Vec<&RunId> {
            report
                .runs
                .iter()
                .filter(|(_, said)| said == UNREADABLE_SWEPT)
                .map(|(run, _)| run)
                .collect()
        }

        /// Run 3 and run 4 are finished and seen so by a first pass. Then run 3's workspace
        /// is live again, the sweep is due, and the store fails once run 3's is archived.
        #[test]
        fn a_reconcile_that_fails_in_the_store_ends_the_pass_and_notes_no_run() {
            let mut rig = Rig::new();
            let (first, second) = (finished(&rig, 3), finished(&rig, 4));
            assert_eq!(rig.pass().failed, None);
            rig.view = fleet_with(&[3]);
            rig.clock.advance(STUCK_READ_EVERY);
            break_store_when_archived(&rig, 3);
            let report = rig.pass();
            assert!(report.failed.is_some(), "{report:?}");
            assert!(
                report.archived.contains(&workspace_of(3)),
                "run {first}'s workspace was archived before the store failed: {report:?}"
            );
            assert_eq!(
                unreadable_notes(&report),
                Vec::<&RunId>::new(),
                "run {second} is readable: only the store failed: {report:?}"
            );
        }

        /// Run 4 finished after the first pass, so the memo does not know it: asking the store
        /// whether it finished is the first read to fail. A failed question is not an answer of
        /// "not finished": the sweep did not reach run 4, and the pass says so.
        #[test]
        fn a_failed_check_for_a_finished_run_ends_the_pass() {
            let mut rig = Rig::new();
            finished(&rig, 3);
            assert_eq!(rig.pass().failed, None);
            let second = finished(&rig, 4);
            rig.view = fleet_with(&[3]);
            rig.clock.advance(STUCK_READ_EVERY);
            break_store_with(&rig, 3, "ALTER TABLE factory_records DROP COLUMN record");
            let report = rig.pass();
            assert!(
                report.failed.is_some(),
                "the sweep could not ask whether {second} finished: {report:?}"
            );
            assert_eq!(
                unreadable_notes(&report),
                Vec::<&RunId>::new(),
                "{report:?}"
            );
        }

        /// The store fails after run 3's reconcile, and the orphan read of the same run is the
        /// first read to find it.
        #[test]
        fn an_orphan_read_that_fails_in_the_store_ends_the_pass_and_notes_no_run() {
            let mut rig = Rig::new();
            let run = finished(&rig, 3);
            rig.view = fleet_with(&[3]);
            break_store_when_archived(&rig, 3);
            let report = rig.pass();
            assert!(report.failed.is_some(), "{report:?}");
            assert!(
                report.archived.contains(&workspace_of(3)),
                "the reconcile archived it before the store failed: {report:?}"
            );
            assert_eq!(
                unreadable_notes(&report),
                Vec::<&RunId>::new(),
                "run {run} is readable: only the store failed: {report:?}"
            );
        }
    }

    mod a_pass_that_fails_after_a_carried_run_recorded {
        use super::*;
        use crate::factory::github::{OtherKind, Tracker};

        /// The hub, but every call made once `run` has its `claimed` event is answered with an
        /// error, as a GitHub that stops answering in the middle of a step does.
        struct FailsOnceClaimed {
            hub: Arc<Hub>,
            store: Arc<Mutex<Store>>,
            run: RunId,
        }

        impl Tracker for FailsOnceClaimed {
            fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
                let claimed = self
                    .store
                    .lock()
                    .unwrap()
                    .run_has_event(&self.run, "claimed")
                    .unwrap();
                if claimed {
                    return Err(TrackerError::Other {
                        kind: OtherKind::Failed,
                        message: "gh stopped answering".into(),
                    });
                }
                self.hub.gh(args)
            }

            fn label_writes(&self, repo: &str) -> u64 {
                self.hub.label_writes(repo)
            }
        }

        #[test]
        fn leaves_the_slot_of_the_run_it_recorded_held_in_the_book() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 1);
            let run = RunId::new(REPO, 5, 1).unwrap();
            rig.hub.issue(5, &["factory:triage"]);
            rig.hub
                .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                5,
                LOGIN,
                &crate::factory::github::claim_comment(&run, &Target::Machine(builder_machine())),
            );
            rig.tracker = Hiding::new(
                Arc::new(FailsOnceClaimed {
                    hub: rig.hub.clone(),
                    store: rig.store.clone(),
                    run: run.clone(),
                }),
                Arc::new(|text: &str| text.to_string()),
            );
            let report = rig.pass();
            assert!(report.failed.is_some(), "{report:?}");
            assert!(
                !rig.ledger.read(&run).unwrap().is_empty(),
                "the takeover recorded its run before the call failed"
            );
            assert_eq!(
                rig.book.runs_free(1),
                0,
                "no other project's pass may take the slot of a run that is going"
            );
        }
    }

    mod a_run_placed_when_the_pass_begins {
        use super::*;

        /// A run of issue 3 is placed on the builder (two sessions), its session not started.
        /// A claim of issue 5 is carried on, and then the next ready issue is claimed: the
        /// builder holds one session for run 3 and one is free for issue 6, however many
        /// times the pass sets the book from the ledger.
        #[test]
        fn is_reserved_on_its_machine_once_however_often_the_pass_counts_it() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 5);
            rig.shared.limits.insert(builder_machine(), limits(2));
            rig.hub.issue(3, &["factory:triage"]);
            rig.run_in(3, 1, State::Triage);
            let carried = RunId::new(REPO, 5, 1).unwrap();
            rig.hub.issue(5, &["factory:triage"]);
            rig.hub
                .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                5,
                LOGIN,
                &crate::factory::github::claim_comment(&carried, &Target::Machine(me())),
            );
            rig.hub.ready(6);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(rig.claimed_issues(), vec![6], "{report:?}");
        }
    }

    mod one_machine_s_session_limit_across_projects {
        use super::*;
        use crate::factory::github::{Commenting, Tracker, write};

        /// The hub as a tracker that runs `then` once, as it posts its first claim comment:
        /// another project's pass that runs while this one's claim is under way.
        struct Meanwhile<'a> {
            hub: Arc<Hub>,
            then: Mutex<Option<Box<dyn FnOnce() + Send + 'a>>>,
        }

        impl Tracker for Meanwhile<'_> {
            fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
                self.hub.gh(args)
            }

            fn label_writes(&self, repo: &str) -> u64 {
                self.hub.label_writes(repo)
            }
        }

        impl Commenting for Meanwhile<'_> {
            fn hide(&self, text: &str) -> String {
                text.to_owned()
            }

            fn post_claim(
                &self,
                repo: &str,
                issue: u64,
                run: &RunId,
                target: &Target,
            ) -> Result<(), TrackerError> {
                let then = self.then.lock().unwrap().take();
                if let Some(then) = then {
                    then();
                }
                write::post_claim(self, repo, issue, run, target)
            }
        }

        fn pass_over(rig: &mut Rig, tracker: &dyn Commenting) -> PassReport {
            let world = World {
                project: &rig.project,
                lease: &rig.lease,
                guard: rig.guard.as_ref(),
                tracker,
                worker: &rig.worker,
                view: &rig.view,
                ledger: &rig.ledger,
                store: &rig.store,
                me: me(),
                shared: &rig.shared,
                book: &rig.book,
                clock: &*rig.clock,
                credential: rig.credential.clone(),
            };
            run(&world, &mut rig.memo)
        }

        /// Two projects on one book, both claiming as `LOGIN`, whose only machine is the
        /// builder, which takes `sessions`.
        fn two_projects(sessions: u32) -> (Rig, Rig) {
            let mut x = Rig::new();
            x.shared.limits.insert(builder_machine(), limits(sessions));
            x.shared.project_factory.insert(
                other_project(),
                ProjectFactory {
                    on: true,
                    logins: vec![LOGIN.into()],
                    ..Default::default()
                },
            );
            let mut y = Rig::new();
            y.project.id = other_project();
            y.shared = x.shared.clone();
            y.book = x.book.clone();
            (x, y)
        }

        /// The builder's sample at `version` shows `sessions`, and, with `ready`, the
        /// workspace of issue 5 is set up, so a run of 5 starts its session in its claim's
        /// own advance.
        pub(super) fn builder_at(version: u64, sessions: u32, ready: bool) -> StoreView {
            builder_of(version, sessions, ready).build()
        }

        /// The builder of `builder_at`'s view, to add records to.
        fn builder_of(
            version: u64,
            sessions: u32,
            ready: bool,
        ) -> crate::factory::worker::FleetViewBuilder {
            let mut view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(Record {
                    version,
                    ..sample(builder_machine(), sessions)
                })
                .held(
                    builder_machine(),
                    MachineHeld {
                        logins: vec![LOGIN.into()],
                        skill: true,
                        ..Default::default()
                    },
                );
            if ready {
                let workspace = WorkspaceId(uuid::Uuid::from_u128(0x77));
                let terminal = TerminalId(uuid::Uuid::from_u128(0x78));
                view = view
                    .workspace(Record {
                        owner: builder_machine(),
                        version: 1,
                        deleted: false,
                        body: Workspace {
                            id: workspace,
                            project: project_id(),
                            name: "fac/5-1".into(),
                            branch: "fac/5-1".into(),
                            base: "main".into(),
                            setup: Some(terminal),
                        },
                    })
                    .terminal(Record {
                        owner: builder_machine(),
                        version: 1,
                        deleted: false,
                        body: foundry_proto::record::Terminal {
                            id: terminal,
                            workspace,
                            state: foundry_proto::state::TerminalState::Exited,
                            exit_code: Some(0),
                        },
                    });
            }
            view
        }

        /// The session a run of issue 5 starts, in the workspace `builder_at` sets up.
        pub(super) fn session_5() -> SessionId {
            SessionId(uuid::Uuid::from_u128(0x79))
        }

        /// As `builder_at`, and the record of `session_5` on the builder at `session_at`: the
        /// builder's samples newer than it count the session.
        pub(super) fn builder_showing(version: u64, sessions: u32, session_at: u64) -> StoreView {
            builder_of(version, sessions, false)
                .session(Record {
                    owner: builder_machine(),
                    version: session_at,
                    deleted: false,
                    body: Session {
                        id: session_5(),
                        workspace: WorkspaceId(uuid::Uuid::from_u128(0x77)),
                        terminal: TerminalId(uuid::Uuid::from_u128(0x7a)),
                        model: "opus".into(),
                        state: SessionState::Working,
                        name: None,
                    },
                })
                .build()
        }

        fn no_machine(report: &PassReport, issue: u64) -> String {
            let reason = waiting_reason(report, issue).unwrap_or_default();
            assert!(
                reason.starts_with("no machine can take it now"),
                "{reason}: {report:?}"
            );
            reason
        }

        /// Both passes run before the builder's next sample, which shows no session: the
        /// second begins while the first's claim is under way.
        #[test]
        fn two_projects_passes_at_once_place_one_run_on_a_machine_with_one_session_free() {
            let (mut x, mut y) = two_projects(1);
            x.hub.ready(5);
            y.hub.ready(7);
            let mut theirs = None;
            let tracker = Meanwhile {
                hub: x.hub.clone(),
                then: Mutex::new(Some(Box::new(|| theirs = Some(y.pass())))),
            };
            let ours = pass_over(&mut x, &tracker);
            drop(tracker);
            let theirs = theirs.expect("the other project's pass ran during the claim");
            assert_eq!(ours.failed, None, "{ours:?}");
            assert_eq!(x.claimed_issues(), vec![5], "{ours:?}");
            assert!(y.claimed_issues().is_empty(), "{theirs:?}");
            let reason = no_machine(&theirs, 7);
            assert!(
                reason.contains("builder: sessions 1 at limit 1"),
                "{reason}"
            );
        }

        /// The hub as a tracker whose every call fails, or, with `panics`, panics, once `book`
        /// holds a machine for this project: a claim that picked the builder ends there.
        struct FailsOncePicked {
            hub: Arc<Hub>,
            book: Arc<Book>,
            panics: bool,
        }

        impl Tracker for FailsOncePicked {
            fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
                let picked = self
                    .book
                    .lock()
                    .holds
                    .get(&project_id())
                    .is_some_and(|holds| !holds.is_empty());
                if !picked {
                    return self.hub.gh(args);
                }
                assert!(
                    !self.panics,
                    "the test's tracker panics once a machine is picked"
                );
                Err(TrackerError::Timeout {
                    command: "the test's tracker".into(),
                    seconds: 1,
                })
            }

            fn label_writes(&self, repo: &str) -> u64 {
                self.hub.label_writes(repo)
            }
        }

        impl Commenting for FailsOncePicked {
            fn hide(&self, text: &str) -> String {
                text.to_owned()
            }
        }

        /// X's pass ends, failed or panicked, after its claim of 5 picked the builder and
        /// before it recorded a run: nothing is placed there, and the other project claims it.
        fn a_pass_that_ends_after_its_claim_picked(panics: bool) {
            let (mut x, mut y) = two_projects(1);
            x.view = builder_at(1, 0, false);
            y.view = builder_at(1, 0, false);
            x.hub.ready(5);
            y.hub.ready(7);
            let tracker = FailsOncePicked {
                hub: x.hub.clone(),
                book: x.book.clone(),
                panics,
            };
            let ours = pass_over(&mut x, &tracker);
            assert!(ours.failed.is_some(), "{ours:?}");
            assert!(
                x.ledger
                    .read(&RunId::new(REPO, 5, 1).unwrap())
                    .is_ok_and(|events| events.iter().all(|e| e.event != "claimed")),
                "the claim recorded no run: {ours:?}"
            );
            let theirs = y.pass();
            assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
        }

        #[test]
        fn a_pass_that_fails_after_its_claim_picked_a_machine_leaves_it_free() {
            a_pass_that_ends_after_its_claim_picked(false);
        }

        #[test]
        fn a_pass_that_panics_after_its_claim_picked_a_machine_leaves_it_free() {
            a_pass_that_ends_after_its_claim_picked(true);
        }

        /// A run of 5 claimed on a machine that has been unreachable for 15 minutes, its build
        /// workspace asked for and never answered, so the resume step moves the claim.
        fn claimed_on_a_machine_long_gone(x: &Rig) -> (RunId, StoreView) {
            let gone = MachineId(uuid::Uuid::from_u128(0x7a1));
            let run = RunId::new(REPO, 5, 1).unwrap();
            let cause = Cause::new(CauseStep::Start, "test");
            let step = |step: &str| Event::StepChanged { step: step.into() };
            for event in [
                step(&format!("approved {LABELED_AT}")),
                Event::Claimed {
                    machine: gone.to_string(),
                    github_user: LOGIN.into(),
                },
                Event::StateChanged {
                    from: State::Ready,
                    to: State::Triage,
                },
                step("launch-model opus"),
                step("workspace-requested fac/5-1"),
            ] {
                x.ledger.write(&run, &event, &cause).unwrap();
            }
            x.hub.issue(5, &["factory:triage"]);
            x.hub.edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
            let view = builder_of(1, 0, false)
                .unreachable(gone, Duration::from_secs(15 * 60))
                .build();
            (run, view)
        }

        /// The claim moves to the builder, whose workspace is still being set up: the
        /// builder is held for it against the other project's pass, and in a book seeded after
        /// a restart.
        #[test]
        fn a_claim_moved_to_the_builder_holds_it_against_another_project_s_pass() {
            let (mut x, mut y) = two_projects(1);
            let (run, view) = claimed_on_a_machine_long_gone(&x);
            x.view = view.clone();
            let ours = x.pass();
            assert!(
                x.ledger.read(&run).unwrap().iter().any(|event| {
                    event.data["step"]
                        .as_str()
                        .is_some_and(|step| step.starts_with(resume::CLAIM_MOVED))
                }),
                "the claim moved: {ours:?}"
            );
            y.view = view.clone();
            y.hub.ready(7);
            let theirs = y.pass();
            assert!(y.claimed_issues().is_empty(), "{theirs:?}");
            let reason = no_machine(&theirs, 7);
            assert!(
                reason.contains("builder: sessions 1 at limit 1"),
                "{reason}"
            );
            let restarted = Arc::new(Book::default());
            seed(&restarted, &x.ledger, project_id(), REPO).unwrap();
            let (_, mut after) = two_projects(1);
            after.book = restarted;
            after.view = view;
            after.hub.ready(7);
            let theirs = after.pass();
            assert!(after.claimed_issues().is_empty(), "{theirs:?}");
        }

        /// What `placements` reads of run 5's ledger after `steps` are written to it.
        fn placements_after(steps: &[String]) -> (usize, bool, Option<(MachineId, bool)>) {
            let (x, _) = two_projects(1);
            let (run, _) = claimed_on_a_machine_long_gone(&x);
            let cause = Cause::new(CauseStep::Forward, "test");
            for step in steps {
                x.ledger
                    .write(&run, &Event::StepChanged { step: step.clone() }, &cause)
                    .unwrap();
            }
            placements(&x.ledger.read(&run).unwrap())
        }

        #[test]
        fn the_newest_placement_decides_the_machine_and_a_given_up_one_names_none() {
            let gone = MachineId(uuid::Uuid::from_u128(0x7a1));
            let b = builder_machine();
            assert_eq!(placements_after(&[]), (1, false, Some((gone, true))));
            assert_eq!(
                placements_after(&[format!("{}{b}", resume::CLAIM_MOVED)]),
                (2, false, Some((b, true)))
            );
            assert_eq!(
                placements_after(&[
                    format!("{}{b}", resume::CLAIM_MOVED),
                    format!("{}{b}", resume::CLAIM_GIVEN_UP),
                ]),
                (2, true, None)
            );
            assert_eq!(
                placements_after(&[
                    format!("{}1 {b}", resume::MACHINE),
                    format!("{}1 {b}", resume::MACHINE_GIVEN_UP),
                ]),
                (2, true, None)
            );
            assert_eq!(
                placements_after(&[
                    format!("{}1 {b}", feedback::MACHINE),
                    format!("{}1 {b}", feedback::MACHINE_GIVEN_UP),
                    format!("{}1 {gone}", feedback::MACHINE),
                ]),
                (3, false, Some((gone, false)))
            );
        }

        /// The daemon restarts after a claim placed a run on the builder and before its session
        /// started, and the other project's pass runs before this one's: the book seeded from
        /// the ledger holds the builder for the run.
        #[test]
        fn a_claim_placed_before_a_restart_holds_its_machine_once_the_book_is_seeded() {
            let (mut x, _) = two_projects(1);
            x.view = builder_at(1, 0, false);
            x.hub.ready(5);
            let ours = x.pass();
            assert_eq!(x.claimed_issues(), vec![5], "{ours:?}");
            let restarted = Arc::new(Book::default());
            seed(&restarted, &x.ledger, project_id(), REPO).unwrap();
            let (_, mut y) = two_projects(1);
            y.book = restarted;
            y.view = builder_at(1, 0, false);
            y.hub.ready(7);
            let theirs = y.pass();
            assert!(y.claimed_issues().is_empty(), "{theirs:?}");
            let reason = no_machine(&theirs, 7);
            assert!(
                reason.contains("builder: sessions 1 at limit 1"),
                "{reason}"
            );
        }

        /// The session of a run claimed on the builder has started, but the builder's samples
        /// do not show it yet: another project's pass still counts it.
        #[test]
        fn a_run_whose_session_started_holds_its_machine_until_its_samples_show_the_session() {
            let (mut x, mut y) = two_projects(1);
            x.view = builder_at(3, 0, true);
            y.view = builder_at(3, 0, false);
            x.hub.ready(5);
            let report = x.pass();
            assert!(
                report
                    .runs
                    .iter()
                    .any(|(run, said)| run.issue() == 5 && said.contains("session started")),
                "{report:?}"
            );
            y.hub.ready(7);
            let theirs = y.pass();
            assert!(y.claimed_issues().is_empty(), "{theirs:?}");
            let reason = no_machine(&theirs, 7);
            assert!(
                reason.contains("builder: sessions 1 at limit 1"),
                "{reason}"
            );
        }

        /// Once the builder's samples show the session, it is counted once, by the samples.
        #[test]
        fn a_run_whose_session_the_samples_show_is_not_counted_twice() {
            let (mut x, mut y) = two_projects(2);
            x.worker.inner.on_start_session(Ok(session_5()));
            x.view = builder_at(3, 0, true);
            x.hub.ready(5);
            let report = x.pass();
            assert!(
                report
                    .runs
                    .iter()
                    .any(|(run, said)| run.issue() == 5 && said.contains("session started")),
                "{report:?}"
            );
            // The builder samples twice more, each showing the session.
            for version in [4, 5] {
                x.view = builder_at(version, 1, true);
                let report = x.pass();
                assert_eq!(report.failed, None, "{report:?}");
            }
            y.view = builder_showing(6, 1, 4);
            y.hub.ready(7);
            let theirs = y.pass();
            assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
        }

        /// The builder's first sample after the session's record shows it, and another
        /// project's pass reads that sample before this project's next pass: it is counted once.
        #[test]
        fn the_first_sample_after_the_session_started_counts_it_without_this_project_s_next_pass() {
            let (mut x, mut y) = two_projects(2);
            x.worker.inner.on_start_session(Ok(session_5()));
            x.view = builder_at(3, 0, true);
            x.hub.ready(5);
            let report = x.pass();
            assert!(
                report
                    .runs
                    .iter()
                    .any(|(run, said)| run.issue() == 5 && said.contains("session started")),
                "{report:?}"
            );
            y.view = builder_showing(5, 1, 4);
            y.hub.ready(7);
            let theirs = y.pass();
            assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
        }

        /// A sample of the builder older than the session's record, which reaches this machine
        /// after the session started, does not count it: the hold does.
        #[test]
        fn a_sample_written_before_the_session_s_record_does_not_end_its_hold() {
            let (mut x, mut y) = two_projects(1);
            x.worker.inner.on_start_session(Ok(session_5()));
            x.view = builder_at(3, 0, true);
            x.hub.ready(5);
            let report = x.pass();
            assert!(
                report
                    .runs
                    .iter()
                    .any(|(run, said)| run.issue() == 5 && said.contains("session started")),
                "{report:?}"
            );
            y.view = builder_showing(4, 0, 5);
            y.hub.ready(7);
            let theirs = y.pass();
            assert!(y.claimed_issues().is_empty(), "{theirs:?}");
            let reason = no_machine(&theirs, 7);
            assert!(
                reason.contains("builder: sessions 1 at limit 1"),
                "{reason}"
            );
        }

        /// A session record of the builder in the workspace of issue 5, at `version`.
        fn session_record(
            id: SessionId,
            owner: MachineId,
            version: u64,
            state: SessionState,
        ) -> Record<Session> {
            Record {
                owner,
                version,
                deleted: false,
                body: Session {
                    id,
                    workspace: WorkspaceId(uuid::Uuid::from_u128(0x77)),
                    terminal: TerminalId(uuid::Uuid::from_u128(0x7a)),
                    model: "opus".into(),
                    state,
                    name: None,
                },
            }
        }

        /// The builder at `version`, showing `sessions`, with an earlier session of the
        /// workspace of issue 5 that had a turn, and `session_5` in `state`, at version 5.
        fn builder_with_an_earlier_session(
            version: u64,
            sessions: u32,
            state: SessionState,
        ) -> StoreView {
            let earlier = SessionId(uuid::Uuid::from_u128(0x7b));
            builder_of(version, sessions, false)
                .session(session_record(
                    earlier,
                    builder_machine(),
                    2,
                    SessionState::Finished,
                ))
                .turn(SessionTurn {
                    session: earlier,
                    workspace: WorkspaceId(uuid::Uuid::from_u128(0x77)),
                    project: project_id(),
                    turn: 1,
                    prompts: 1,
                    question: false,
                })
                .session(session_record(session_5(), builder_machine(), 5, state))
                .build()
        }

        /// The run's own session is not the one its workspace answers first, and a sample newer
        /// than the other session but older than this one does not end the hold.
        #[test]
        fn a_session_another_session_of_its_workspace_hides_still_holds_its_machine() {
            let (mut x, mut y) = two_projects(1);
            x.worker.inner.on_start_session(Ok(session_5()));
            x.view = builder_at(3, 0, true);
            x.hub.ready(5);
            x.pass();
            y.view = builder_with_an_earlier_session(4, 0, SessionState::Working);
            y.hub.ready(7);
            let theirs = y.pass();
            assert!(y.claimed_issues().is_empty(), "{theirs:?}");
            let reason = no_machine(&theirs, 7);
            assert!(
                reason.contains("builder: sessions 1 at limit 1"),
                "{reason}"
            );
        }

        /// The run's own session ended while another session of its workspace hid it: nothing
        /// of it runs on the builder, and the hold ends.
        #[test]
        fn a_session_that_ended_while_another_hid_it_lets_its_machine_go() {
            let (mut x, mut y) = two_projects(1);
            x.worker.inner.on_start_session(Ok(session_5()));
            x.view = builder_at(3, 0, true);
            x.hub.ready(5);
            x.pass();
            y.view = builder_with_an_earlier_session(6, 0, SessionState::Failed);
            y.hub.ready(7);
            let theirs = y.pass();
            assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
        }

        /// The run's session runs on another machine than the one picked: the hold on the
        /// picked machine ends at once.
        #[test]
        fn a_session_another_machine_runs_lets_the_picked_machine_go() {
            let (mut x, mut y) = two_projects(1);
            x.worker.inner.on_start_session(Ok(session_5()));
            x.view = builder_at(3, 0, true);
            x.hub.ready(5);
            x.pass();
            y.view = builder_of(3, 0, false)
                .session(session_record(session_5(), me(), 9, SessionState::Working))
                .build();
            y.hub.ready(7);
            let theirs = y.pass();
            assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
        }

        /// A session start that never reached the builder launched nothing: the builder's next
        /// sample shows no session, and the run still holds it for the start the next pass sends.
        #[test]
        fn a_session_start_that_never_reached_the_machine_keeps_its_hold() {
            let (mut x, mut y) = two_projects(1);
            x.worker
                .inner
                .on_start_session(Err(crate::factory::worker::WorkerError::Unreachable(
                    "cut off".into(),
                )));
            x.view = builder_at(3, 0, true);
            x.hub.ready(5);
            let report = x.pass();
            assert_eq!(x.claimed_issues(), vec![5], "{report:?}");
            y.view = builder_at(4, 0, false);
            y.hub.ready(7);
            let theirs = y.pass();
            assert!(y.claimed_issues().is_empty(), "{theirs:?}");
            let reason = no_machine(&theirs, 7);
            assert!(
                reason.contains("builder: sessions 1 at limit 1"),
                "{reason}"
            );
        }

        /// A pass of this project that runs again before the builder samples again still counts
        /// the session for the other project.
        #[test]
        fn a_started_session_is_still_counted_after_this_project_s_next_pass_at_the_same_sample() {
            let (mut x, mut y) = two_projects(1);
            x.view = builder_at(3, 0, true);
            y.view = builder_at(3, 0, false);
            x.hub.ready(5);
            x.pass();
            let report = x.pass();
            assert_eq!(report.failed, None, "{report:?}");
            y.hub.ready(7);
            let theirs = y.pass();
            assert!(y.claimed_issues().is_empty(), "{theirs:?}");
            let reason = no_machine(&theirs, 7);
            assert!(
                reason.contains("builder: sessions 1 at limit 1"),
                "{reason}"
            );
        }

        /// A claim that is skipped lets its machine go at once: the next ready issue of the same
        /// pass is placed there.
        #[test]
        fn a_skipped_claim_holds_no_machine() {
            let (mut x, _) = two_projects(1);
            x.hub.ready(5);
            x.hub
                .edit(5, |issue| issue.assignees = vec!["someone".into()]);
            x.hub.ready(6);
            let report = x.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(x.claimed_issues(), vec![6], "{report:?}");
        }

        /// A run that went stuck before its session started holds its machine no more.
        #[test]
        fn a_run_given_up_before_its_session_started_holds_no_machine() {
            let (mut x, mut y) = two_projects(1);
            x.hub.ready(5);
            x.pass();
            assert_eq!(x.claimed_issues(), vec![5]);
            let run = RunId::new(REPO, 5, 1).unwrap();
            x.ledger
                .write(
                    &run,
                    &Event::StateChanged {
                        from: State::Triage,
                        to: State::Stuck,
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
            x.pass();
            y.hub.ready(7);
            let theirs = y.pass();
            assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
        }
    }

    /// #503: one project's own passes, run one after another before the builder samples again,
    /// place no more runs on it than its `max_sessions` leaves room for.
    mod one_project_s_passes_and_a_machine_s_session_limit {
        use super::*;

        /// The six issues the tests make ready or place.
        const READY: [u64; 6] = [11, 12, 13, 14, 15, 16];

        /// One project whose only machine is the builder, which takes four sessions and whose
        /// newest sample shows none, with the fleet's run slots not the limit.
        fn one_project() -> Rig {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.max_runs = 20);
            rig.shared.limits.insert(builder_machine(), limits(4));
            rig
        }

        /// The issues of `issues` claimed on the builder, as the ledger records them.
        fn placed_on_the_builder(rig: &Rig, issues: &[u64]) -> Vec<u64> {
            issues
                .iter()
                .copied()
                .filter(|issue| {
                    rig.ledger
                        .read(&RunId::new(REPO, *issue, 1).unwrap())
                        .is_ok_and(|events| {
                            events.iter().any(|e| {
                                e.event == "claimed"
                                    && e.data["machine"].as_str()
                                        == Some(&builder_machine().to_string())
                            })
                        })
                })
                .collect()
        }

        /// The ready issues the passes left waiting, each with "no machine can take it now".
        fn waiting_for_a_machine(report: &PassReport, issues: &[u64]) -> Vec<u64> {
            issues
                .iter()
                .copied()
                .filter(|issue| {
                    waiting_reason(report, *issue)
                        .is_some_and(|reason| reason.starts_with("no machine can take it now"))
                })
                .collect()
        }

        /// Six issues made ready two at a time, a pass after each two, then two passes more, all
        /// before the builder's next sample: each pass's claims count the runs the passes before
        /// it placed. Four runs are placed on the builder, and the other two wait for a machine.
        #[test]
        fn several_passes_before_the_next_sample_place_four_runs_on_a_machine_of_four() {
            let mut rig = one_project();
            let mut last = None;
            for pass in 0..5 {
                for issue in READY.chunks(2).nth(pass).unwrap_or_default() {
                    rig.hub.ready(*issue);
                }
                let report = rig.pass();
                assert_eq!(report.failed, None, "{report:?}");
                last = Some(report);
            }
            let last = last.unwrap();
            let placed = placed_on_the_builder(&rig, &READY);
            assert_eq!(placed.len(), 4, "{placed:?}: {last:?}");
            assert_eq!(rig.claimed_issues().len(), 4, "{last:?}");
            let left: Vec<u64> = READY.into_iter().filter(|i| !placed.contains(i)).collect();
            assert_eq!(waiting_for_a_machine(&last, &left), left, "{last:?}");
        }

        /// A run of `issue` placed on the builder with its events as the coordinator's store
        /// held them on 2026-11-29: approved, claimed on the builder, `ready→triage`, its
        /// workspace asked for and made, and no session launched. Its issue is in `triage`,
        /// assigned to the login.
        fn placed_as_on_the_day(rig: &Rig, issue: u64) {
            let run = RunId::new(REPO, issue, 1).unwrap();
            let cause = Cause::new(CauseStep::Start, "test");
            let step = |step: String| Event::StepChanged { step };
            let workspace = uuid::Uuid::from_u128(0x5030_0000 + u128::from(issue));
            for event in [
                step(format!("approved {LABELED_AT}")),
                Event::Claimed {
                    machine: builder_machine().to_string(),
                    github_user: LOGIN.into(),
                },
                Event::StateChanged {
                    from: State::Ready,
                    to: State::Triage,
                },
                step(format!("workspace-requested fac/{issue}-1")),
                step(format!("workspace-created {workspace}")),
            ] {
                rig.ledger.write(&run, &event, &cause).unwrap();
            }
            rig.hub.issue(issue, &["factory:triage"]);
            rig.hub
                .edit(issue, |issue| issue.assignees = vec![LOGIN.into()]);
        }

        /// Two runs of the six are placed on the builder as on the day, and the other four are
        /// ready. The book is new and has never held the two runs. With `restarted`, it is
        /// seeded from the ledger as the service seeds it when the daemon starts, and already
        /// counts them on the builder before any pass; without, the first pass's own read of
        /// the ledger is what counts them. Several passes before the builder's next sample place
        /// two more runs on it, four in all, and the last two wait for a machine.
        fn placed_runs_as_on_the_day_and_several_passes(restarted: bool) {
            let mut rig = one_project();
            let (earlier, ready) = READY.split_at(2);
            for issue in earlier {
                placed_as_on_the_day(&rig, *issue);
            }
            for issue in ready {
                rig.hub.ready(*issue);
            }
            if restarted {
                seed(&rig.book, &rig.ledger, project_id(), REPO).unwrap();
                assert_eq!(
                    rig.book.lock().counted(&rig.view).get(&builder_machine()),
                    Some(&2),
                    "the seeded book holds the two runs on the builder"
                );
            }
            let mut last = None;
            for _ in 0..5 {
                let report = rig.pass();
                assert_eq!(report.failed, None, "{report:?}");
                last = Some(report);
            }
            let last = last.unwrap();
            for issue in earlier {
                let events = rig
                    .ledger
                    .read(&RunId::new(REPO, *issue, 1).unwrap())
                    .unwrap();
                assert!(
                    events.iter().all(|e| e.event != "session_launched"),
                    "no session of {issue} launched: {events:?}"
                );
            }
            let placed = placed_on_the_builder(&rig, &READY);
            assert_eq!(placed.len(), 4, "{placed:?}: {last:?}");
            assert_eq!(rig.claimed_issues().len(), 2, "{last:?}");
            let left: Vec<u64> = READY.into_iter().filter(|i| !placed.contains(i)).collect();
            assert_eq!(left.len(), 2, "{left:?}");
            assert_eq!(waiting_for_a_machine(&last, &left), left, "{last:?}");
        }

        #[test]
        fn runs_placed_as_on_the_day_count_toward_the_limit_in_a_book_that_never_held_them() {
            placed_runs_as_on_the_day_and_several_passes(false);
        }

        #[test]
        fn runs_placed_as_on_the_day_count_toward_the_limit_after_a_restart() {
            placed_runs_as_on_the_day_and_several_passes(true);
        }

        /// One project's run whose session the builder's samples show is counted once, by the
        /// samples: with two sessions allowed and one running, this project's next pass places
        /// one more run, and no third.
        #[test]
        fn a_placed_run_whose_session_the_samples_show_is_not_counted_twice() {
            use super::one_machine_s_session_limit_across_projects::{
                builder_at, builder_showing, session_5,
            };
            let mut rig = one_project();
            rig.shared.limits.insert(builder_machine(), limits(2));
            rig.worker.inner.on_start_session(Ok(session_5()));
            rig.view = builder_at(3, 0, true);
            rig.hub.ready(5);
            let report = rig.pass();
            assert!(
                report
                    .runs
                    .iter()
                    .any(|(run, said)| run.issue() == 5 && said.contains("session started")),
                "{report:?}"
            );
            rig.view = builder_showing(5, 1, 4);
            rig.hub.ready(7);
            rig.hub.ready(9);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(rig.claimed_issues(), vec![5, 7], "{report:?}");
            assert_eq!(waiting_for_a_machine(&report, &[9]), vec![9], "{report:?}");
        }
    }

    mod the_sweep_that_ends_part_way {
        use super::the_sweep_when_the_store_fails::{
            break_store_with, finished, fleet_with, workspace_of,
        };
        use super::*;

        /// The store fails in the sweep after it began: the pass fails, and the next pass sweeps
        /// again, so that the finished runs the sweep did not reach do not wait for another
        /// STUCK_READ_EVERY.
        #[test]
        fn is_swept_again_by_the_next_pass() {
            let mut rig = Rig::new();
            finished(&rig, 3);
            finished(&rig, 4);
            assert_eq!(rig.pass().failed, None);
            let swept = rig.memo.swept;
            assert!(swept.is_some());
            rig.view = fleet_with(&[3]);
            rig.clock.advance(STUCK_READ_EVERY);
            // The sweep is due, and the store fails once run 3's workspace is archived.
            break_store_with(&rig, 3, "ALTER TABLE factory_records RENAME TO gone");
            let report = rig.pass();
            assert!(report.failed.is_some(), "{report:?}");
            assert!(report.archived.contains(&workspace_of(3)), "{report:?}");
            assert_eq!(
                rig.memo.swept, swept,
                "a sweep that did not finish is not counted as done"
            );
        }

        /// A run of `issue` that finished stuck.
        fn finished_stuck(rig: &Rig, issue: u64) -> RunId {
            let run = rig.run_in(issue, 1, State::Stuck);
            rig.ledger
                .write(
                    &run,
                    &Event::Finished {
                        outcome: crate::factory::ledger::events::Outcome::Stuck,
                        total_ms: 0,
                        gate_attempts: 0,
                        review_cycles: None,
                        pr_url: None,
                        pr_end: None,
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
            run
        }

        /// A finished stuck run whose issue GitHub refuses to show every time: the pass that
        /// sweeps fails, and the next one sweeps on from the run after it, so one run cannot
        /// fail every pass of its project.
        #[test]
        fn a_sweep_that_stops_at_its_last_run_is_done_at_the_next_pass() {
            let mut rig = Rig::new();
            finished_stuck(&rig, 3);
            assert_eq!(rig.pass().failed, None);
            rig.view = fleet_with(&[3]);
            rig.hub.fail("issue view 3", usize::MAX);
            rig.clock.advance(STUCK_READ_EVERY);
            let first = rig.pass();
            assert!(first.failed.is_some(), "the sweep is due: {first:?}");
            let next = rig.pass();
            assert_eq!(next.failed, None, "it sweeps on after run 3: {next:?}");
            let after = rig.pass();
            assert_eq!(after.failed, None, "{after:?}");
            assert_eq!(rig.status().idle, None, "{:?}", rig.status());
        }

        /// Runs 3, 4 and 5 finished stuck, and GitHub refuses to show any of their issues. The
        /// sweep stops at run 3, and its one retry stops at run 4: that retry counts as the
        /// sweep, so the pass after it does not sweep and ends well, and three failed passes in
        /// a row never make the project idle.
        #[test]
        fn a_sweep_that_fails_again_waits_for_the_next_stuck_read() {
            let mut rig = Rig::new();
            for issue in [3, 4, 5] {
                finished_stuck(&rig, issue);
            }
            assert_eq!(rig.pass().failed, None);
            rig.view = fleet_with(&[3, 4, 5]);
            for issue in [3, 4, 5] {
                rig.hub.fail(&format!("issue view {issue}"), usize::MAX);
            }
            rig.clock.advance(STUCK_READ_EVERY);
            let first = rig.pass();
            assert!(
                first.failed.is_some(),
                "the sweep stops at run 3: {first:?}"
            );
            let retry = rig.pass();
            assert!(
                retry.failed.is_some(),
                "the retry stops at run 4: {retry:?}"
            );
            let next = rig.pass();
            assert_eq!(
                next.failed, None,
                "the next sweep waits for STUCK_READ_EVERY: {next:?}"
            );
            assert_eq!(rig.status().idle, None, "{:?}", rig.status());
        }

        /// Runs 3 and 4 finished stuck and keep a workspace each. Issue 3 cannot be read, and
        /// issue 4 has left `factory:stuck`: the sweep that stops at run 3 goes on from run 4
        /// at the next pass, and archives run 4's workspace. Run 3 is tried again at the
        /// next sweep.
        #[test]
        fn a_run_whose_sweep_always_fails_does_not_keep_the_runs_after_it_from_being_swept() {
            let mut rig = Rig::new();
            finished_stuck(&rig, 3);
            finished_stuck(&rig, 4);
            rig.hub.issue(4, &[]);
            assert_eq!(rig.pass().failed, None);
            rig.view = fleet_with(&[3, 4]);
            rig.hub.fail("issue view 3", usize::MAX);
            rig.clock.advance(STUCK_READ_EVERY);
            let first = rig.pass();
            assert!(
                first.failed.is_some(),
                "the sweep stops at run 3: {first:?}"
            );
            assert!(!first.archived.contains(&workspace_of(4)), "{first:?}");
            let next = rig.pass();
            assert_eq!(next.failed, None, "{next:?}");
            assert!(
                next.archived.contains(&workspace_of(4)),
                "the sweep goes on from run 4: {next:?}"
            );
            rig.clock.advance(STUCK_READ_EVERY);
            let again = rig.pass();
            assert!(
                again.failed.is_some(),
                "the next sweep tries run 3 again: {again:?}"
            );
        }
    }

    /// The reads of one issue a pass repeats only when the issue's `updatedAt` in the snapshot
    /// moves, or when their time is up.
    mod reads_on_a_change {
        use super::*;
        use crate::factory::github::SnapshotIssue;
        use crate::factory::runs::testing::issue_views;

        fn comment_reads(rig: &Rig, issue: u64) -> usize {
            rig.hub
                .calls()
                .iter()
                .filter(|args| {
                    args.iter()
                        .any(|a| a.contains(&format!("issues/{issue}/comments")))
                })
                .count()
        }

        #[test]
        fn an_unheld_building_issue_has_its_comments_read_again_when_it_changes() {
            let mut rig = Rig::new();
            rig.hub.issue(4, &["factory:building"]);
            rig.hub
                .edit(4, |issue| issue.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                4,
                LOGIN,
                "Claimed by machine vps.\n\n<!-- softfac:claim vps -->",
            );
            let foreign = vec![ForeignClaim {
                issue: 4,
                title: "Issue 4".into(),
                state: "building".into(),
            }];
            assert_eq!(rig.pass().foreign, foreign);
            assert_eq!(comment_reads(&rig, 4), 1);
            // Ten passes, the snapshot read again every other one, and nothing changed.
            for _ in 0..10 {
                rig.clock.advance(Duration::from_secs(30));
                assert_eq!(rig.pass().foreign, foreign);
            }
            assert_eq!(comment_reads(&rig, 4), 1);
            // The issue changed: once the snapshot shows it, the comments are read again.
            rig.hub
                .edit(4, |issue| issue.updated_at = "2026-10-04T10:30:00Z".into());
            rig.clock.advance(SNAPSHOT_EVERY);
            assert_eq!(rig.pass().foreign, foreign);
            assert_eq!(comment_reads(&rig, 4), 2);
            rig.clock.advance(Duration::from_secs(30));
            rig.pass();
            assert_eq!(comment_reads(&rig, 4), 2);
        }

        /// With the issue unchanged, its kept claim answers for `RUN_READS_BACKSTOP`, as a
        /// building run's kept reads do (P2d: "`found_claim`'s comment read follows the same
        /// rule"); then its comments are read again.
        #[test]
        fn an_unheld_building_issue_has_its_comments_read_again_after_the_backstop() {
            let mut rig = Rig::new();
            rig.hub.issue(4, &["factory:building"]);
            rig.hub
                .edit(4, |issue| issue.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                4,
                LOGIN,
                "Claimed by machine vps.\n\n<!-- softfac:claim vps -->",
            );
            rig.pass();
            assert_eq!(comment_reads(&rig, 4), 1);
            rig.clock
                .advance(RUN_READS_BACKSTOP - Duration::from_secs(1));
            rig.pass();
            assert_eq!(comment_reads(&rig, 4), 1);
            rig.clock.advance(Duration::from_secs(1));
            rig.pass();
            assert_eq!(comment_reads(&rig, 4), 2);
            rig.clock.advance(Duration::from_secs(30));
            rig.pass();
            assert_eq!(comment_reads(&rig, 4), 2);
        }

        /// A snapshot of `REPO` holding issue 4 at `updated_at`, or no issue.
        fn snapshot_with_issue_4(updated_at: Option<&str>) -> Arc<IssueSnapshot> {
            Arc::new(IssueSnapshot {
                read_at: Duration::ZERO,
                label_writes: 0,
                issues: updated_at
                    .map(|updated_at| SnapshotIssue {
                        number: 4,
                        title: "Issue 4".into(),
                        body: String::new(),
                        updated_at: updated_at.into(),
                        author: None,
                        assignees: vec![],
                        labels: vec!["factory:building".into()],
                    })
                    .into_iter()
                    .collect(),
                cut: false,
            })
        }

        /// A claim is kept only for an issue the snapshot holds: one it does not hold, or no
        /// snapshot at all, has its comments read every time and keeps nothing.
        #[test]
        fn a_claim_is_kept_only_for_an_issue_the_snapshot_holds() {
            let at = Duration::from_secs(30);
            let mut memo = Memo {
                snapshot: Some(snapshot_with_issue_4(Some("2026-10-04T10:00:00Z"))),
                ..Memo::default()
            };
            memo.keep_claim(4, &None, Duration::ZERO);
            assert_eq!(memo.kept_claim(4, at), Some(None));
            // The snapshot no longer holds it: the kept claim does not answer, and a new read
            // keeps nothing.
            memo.snapshot = Some(snapshot_with_issue_4(None));
            assert_eq!(memo.kept_claim(4, at), None);
            memo.keep_claim(4, &None, at);
            assert!(!memo.claims.contains_key(&4));
            // No snapshot: the same.
            memo.snapshot = None;
            memo.keep_claim(4, &None, at);
            assert_eq!(memo.kept_claim(4, at), None);
            assert!(memo.claims.is_empty());
        }

        /// An issue that leaves the listings loses its kept claim: back in them at the same
        /// `updatedAt`, its comments are read again.
        #[test]
        fn an_issue_that_leaves_the_listings_has_its_comments_read_again_when_it_is_back() {
            let mut rig = Rig::new();
            rig.hub.issue(4, &["factory:building"]);
            rig.hub
                .edit(4, |issue| issue.assignees = vec![LOGIN.into()]);
            rig.hub.comment_as(
                4,
                LOGIN,
                "Claimed by machine vps.\n\n<!-- softfac:claim vps -->",
            );
            rig.pass();
            assert_eq!(comment_reads(&rig, 4), 1);
            rig.hub
                .edit(4, |issue| issue.labels = vec!["factory:pr-open".into()]);
            rig.clock.advance(SNAPSHOT_EVERY);
            rig.pass();
            assert_eq!(comment_reads(&rig, 4), 1);
            rig.hub
                .edit(4, |issue| issue.labels = vec!["factory:building".into()]);
            rig.clock.advance(SNAPSHOT_EVERY);
            rig.pass();
            assert_eq!(comment_reads(&rig, 4), 2);
        }

        #[test]
        fn a_building_run_whose_issue_is_in_the_snapshot_reads_no_issue_across_ten_passes() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:building"]);
            rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
            rig.run_in(5, 1, State::Building);
            for _ in 0..10 {
                let report = rig.pass();
                assert_eq!(report.failed, None, "{report:?}");
                rig.clock.advance(Duration::from_secs(30));
            }
            assert_eq!(issue_views(&rig.hub.calls(), 5), 0, "{:?}", rig.hub.calls());
        }

        #[test]
        fn a_building_run_whose_issue_left_the_snapshot_reads_it_live() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:building"]);
            rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
            let run = rig.run_in(5, 1, State::Building);
            rig.pass();
            assert_eq!(issue_views(&rig.hub.calls(), 5), 0);
            // Closed on GitHub: the next snapshot no longer holds it, and the live read says
            // it is closed, which abandons the run.
            rig.hub.edit(5, |i| i.closed = true);
            rig.clock.advance(SNAPSHOT_EVERY);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(issue_views(&rig.hub.calls(), 5), 1, "{:?}", rig.hub.calls());
            assert!(
                rig.ledger
                    .read(&run)
                    .unwrap()
                    .iter()
                    .any(|e| e.event == "finished"),
                "{report:?}"
            );
        }

        /// A building run's approval timeline reads (the watch's `text_stop`) and activity
        /// reads (its forward), as `(timeline, activity)`.
        fn text_and_activity_reads(rig: &Rig) -> (usize, usize) {
            let calls = rig.hub.calls();
            let timeline = calls
                .iter()
                .filter(|args| args.iter().any(|a| a.contains("timelineItems")))
                .count();
            let activity = calls
                .iter()
                .filter(|args| args.iter().any(|a| a.contains("issues/5/comments?since=")))
                .count();
            (timeline, activity)
        }

        /// What a building run's watch and forward keep lives in the pass memo: kept across
        /// passes while the issue's `updatedAt` stays put, read again once the snapshot shows
        /// it moved, and forgotten once the run is finished.
        #[test]
        fn a_building_runs_text_and_activity_reads_are_kept_across_passes_until_its_issue_changes()
        {
            let mut rig = Rig::new();
            let run = super::following_a_building_run::building_with_report(&mut rig);
            // Its session's one turn is read already: it idles, and nothing is sent to it.
            rig.ledger
                .write(
                    &run,
                    &Event::StepChanged {
                        step: "turn-read 1".into(),
                    },
                    &Cause::new(CauseStep::Advance, "test"),
                )
                .unwrap();
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(
                text_and_activity_reads(&rig),
                (1, 1),
                "{:?}",
                rig.hub.calls()
            );
            // Ten passes, the snapshot read again every other one, and nothing changed.
            for _ in 0..10 {
                rig.clock.advance(Duration::from_secs(30));
                let report = rig.pass();
                assert_eq!(report.failed, None, "{report:?}");
            }
            assert_eq!(
                text_and_activity_reads(&rig),
                (1, 1),
                "{:?}",
                rig.hub.calls()
            );
            // The issue changed: once the snapshot shows it, each is read once more.
            rig.hub
                .edit(5, |issue| issue.updated_at = "2026-10-04T10:30:00Z".into());
            rig.clock.advance(SNAPSHOT_EVERY);
            rig.pass();
            assert_eq!(
                text_and_activity_reads(&rig),
                (2, 2),
                "{:?}",
                rig.hub.calls()
            );
            rig.clock.advance(Duration::from_secs(30));
            rig.pass();
            assert_eq!(
                text_and_activity_reads(&rig),
                (2, 2),
                "{:?}",
                rig.hub.calls()
            );
            assert!(rig.memo.reads.lock().unwrap().holds_run(&run));
            // Closed: the run is abandoned, and the pass after forgets what it kept.
            rig.hub.edit(5, |issue| issue.closed = true);
            rig.clock.advance(SNAPSHOT_EVERY);
            rig.pass();
            assert!(
                rig.ledger
                    .read(&run)
                    .unwrap()
                    .iter()
                    .any(|e| e.event == "finished")
            );
            rig.clock.advance(Duration::from_secs(30));
            rig.pass();
            assert!(!rig.memo.reads.lock().unwrap().holds_run(&run));
        }
    }

    mod the_snapshot {
        use super::the_held_up_runs_of_the_status::held_up_run;
        use super::*;
        use crate::factory::github::Tracker;
        use crate::factory::github::read::SNAPSHOT_LABELS;
        use crate::factory::pass::testing::is_search;

        fn searches(rig: &Rig) -> usize {
            rig.hub
                .calls()
                .iter()
                .filter(|args| is_search(args))
                .count()
        }

        fn listings(rig: &Rig) -> usize {
            rig.hub
                .calls()
                .iter()
                .filter(|args| args.len() > 1 && args[0] == "issue" && args[1] == "list")
                .count()
        }

        #[test]
        fn a_pass_with_no_snapshot_sends_one_search_naming_every_factory_label_and_no_listing() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(searches(&rig), 1, "{:?}", rig.hub.calls());
            assert_eq!(listings(&rig), 0, "{:?}", rig.hub.calls());
            let search = rig
                .hub
                .calls()
                .into_iter()
                .find(|args| is_search(args))
                .unwrap();
            let labels = SNAPSHOT_LABELS.join(",");
            assert_eq!(
                labels,
                "factory:ready,factory:triage,factory:needs-info,factory:building,factory:pr-open,factory:stuck,factory:proposed"
            );
            assert!(
                search
                    .iter()
                    .any(|arg| arg.contains(&format!("label:{labels}"))),
                "{search:?}"
            );
            assert!(rig.memo.snapshot.is_some());
        }

        #[test]
        fn with_poll_seconds_at_30_every_other_pass_searches() {
            let mut rig = Rig::new();
            rig.fleet_settings(|f| f.poll_seconds = 30);
            rig.hub.issue(5, &["factory:ready", "postponed"]);
            rig.pass();
            rig.clock.advance(Duration::from_secs(30));
            rig.pass();
            assert_eq!(searches(&rig), 1);
            rig.clock.advance(Duration::from_secs(30));
            rig.pass();
            assert_eq!(searches(&rig), 2);
            assert_eq!(SNAPSHOT_EVERY, Duration::from_secs(60));
        }

        #[test]
        fn a_ready_issue_is_offered_to_the_claims_a_triage_one_to_steps_3_and_4_and_one_with_both_to_both()
         {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:ready", "postponed"]);
            rig.hub.issue(6, &["factory:triage"]);
            rig.hub
                .issue(7, &["factory:ready", "factory:triage", "postponed"]);
            for n in [6, 7] {
                rig.hub.comment_as(
                    n,
                    LOGIN,
                    "Claimed by machine vps.\n\n<!-- softfac:claim vps -->",
                );
            }
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            let waiting: Vec<u64> = report.waiting.iter().map(|w| w.issue).collect();
            assert_eq!(waiting, vec![5, 7], "{report:?}");
            let foreign: Vec<u64> = report.foreign.iter().map(|c| c.issue).collect();
            assert_eq!(foreign, vec![6, 7], "{report:?}");
        }

        #[test]
        fn a_label_write_makes_the_next_pass_search_and_a_comment_or_a_refused_edit_does_not() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:needs-info"]);
            rig.pass();
            assert_eq!(searches(&rig), 1);
            rig.pass();
            assert_eq!(searches(&rig), 1, "nothing moved");
            rig.tracker.post_comment(REPO, 5, "a note").unwrap();
            rig.pass();
            assert_eq!(searches(&rig), 1, "a comment does not move it");
            rig.hub.fail("issue edit", 1);
            rig.tracker.set_state(REPO, 5, State::Stuck).unwrap_err();
            rig.pass();
            assert_eq!(searches(&rig), 1, "a refused edit does not move it");
            rig.tracker.set_state(REPO, 5, State::Stuck).unwrap();
            rig.pass();
            assert_eq!(searches(&rig), 2, "a label write does");
            rig.pass();
            assert_eq!(searches(&rig), 2);
        }

        #[test]
        fn a_claim_the_pass_makes_moves_a_label_so_the_next_pass_searches() {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.pass();
            assert_eq!(rig.claimed_issues(), vec![5]);
            rig.pass();
            assert_eq!(searches(&rig), 2);
        }

        #[test]
        fn a_two_page_answer_is_one_refresh() {
            let mut rig = Rig::new();
            for n in 1..=150 {
                rig.hub.issue(n, &["factory:needs-info"]);
            }
            rig.hub.issue(151, &["factory:ready", "postponed"]);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(searches(&rig), 2, "two pages");
            assert!(waiting_reason(&report, 151).is_some(), "{report:?}");
            rig.pass();
            assert_eq!(searches(&rig), 2, "one refresh, read once");
        }

        #[test]
        fn issues_past_the_limit_in_one_state_cut_that_state_and_no_other() {
            let mut rig = Rig::new();
            for n in 1..=201 {
                rig.hub.issue(n, &["factory:stuck"]);
            }
            rig.hub.ready(300);
            rig.pass();
            let snapshot = rig.memo.snapshot.as_ref().unwrap();
            assert!(snapshot.listing(State::Stuck).cut);
            assert_eq!(snapshot.listing(State::Stuck).items.len(), 200);
            assert!(!snapshot.listing(State::Ready).cut);
            assert_eq!(rig.claimed_issues(), vec![300]);
        }

        #[test]
        fn a_failed_refresh_keeps_the_old_snapshot_and_ends_the_pass() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:ready", "postponed"]);
            rig.pass();
            let kept = rig.memo.snapshot.clone().unwrap();
            rig.clock.advance(Duration::from_secs(121));
            rig.hub.ready(6);
            rig.hub.fail("search(type: ISSUE", 1);
            let report = rig.pass();
            assert!(report.failed.is_some(), "{report:?}");
            assert!(rig.claimed_issues().is_empty());
            assert_eq!(rig.memo.snapshot.as_ref(), Some(&kept));
            assert_eq!(searches(&rig), 2);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(rig.claimed_issues(), vec![6]);
        }

        /// GitHub that moves the clock on by `by` at the first call naming `needle`.
        struct Jumps {
            hub: Arc<Hub>,
            clock: Arc<FakeClock>,
            needle: &'static str,
            by: Duration,
            jumped: AtomicBool,
        }

        impl Tracker for Jumps {
            fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
                if args.join(" ").contains(self.needle) && !self.jumped.swap(true, Ordering::SeqCst)
                {
                    self.clock.advance(self.by);
                }
                self.hub.gh(args)
            }

            fn label_writes(&self, repo: &str) -> u64 {
                self.hub.label_writes(repo)
            }
        }

        /// A pass whose snapshot was read at its start and is `by` old when the claims come.
        fn claims_with_a_snapshot_aged(by: Duration) -> (Rig, PassReport) {
            let mut rig = Rig::new();
            // An issue in triage that nothing claimed: step 3 reads its comments, after the
            // snapshot and before the claims.
            rig.hub.issue(4, &["factory:triage"]);
            rig.hub.ready(5);
            let jumps = Jumps {
                hub: rig.hub.clone(),
                clock: rig.clock.clone(),
                needle: "issues/4/comments",
                by,
                jumped: AtomicBool::new(false),
            };
            rig.tracker = Hiding::new(Arc::new(jumps), Arc::new(|text: &str| text.to_string()));
            let report = rig.pass();
            (rig, report)
        }

        #[test]
        fn a_snapshot_more_than_two_minutes_old_starts_no_claim() {
            let (rig, report) = claims_with_a_snapshot_aged(Duration::from_secs(121));
            assert_eq!(report.failed, None, "{report:?}");
            assert!(rig.claimed_issues().is_empty(), "{:?}", rig.hub.writes());
            assert!(report.claimed.is_empty());
            assert_eq!(
                waiting_reason(&report, 5).as_deref(),
                Some(STALE_SNAPSHOT),
                "{report:?}"
            );
            assert_eq!(searches(&rig), 1);
        }

        #[test]
        fn a_snapshot_two_minutes_old_still_claims() {
            let (rig, report) = claims_with_a_snapshot_aged(SNAPSHOT_CLAIM_AGE);
            assert_eq!(SNAPSHOT_CLAIM_AGE, Duration::from_secs(120));
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(rig.claimed_issues(), vec![5]);
        }

        #[test]
        fn the_stuck_and_needs_info_labels_are_read_from_the_snapshot() {
            let mut rig = Rig::new();
            rig.hub.issue(5, &["factory:stuck"]);
            rig.hub.issue(6, &["factory:needs-info"]);
            held_up_run(&rig, 5, 1, State::Stuck, "no");
            held_up_run(&rig, 6, 1, State::NeedsInfo, "which?");
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(rig.status().held_up.len(), 2);
            assert_eq!(searches(&rig), 1);
            assert_eq!(listings(&rig), 0);
        }
    }

    /// P2d's exit criterion (its Testing §6): an hour of passes at the shape measured on
    /// 2026-11-28 spends under 500 GraphQL points, with the update checks of seven machines
    /// added. The points are what the counter at the `gh` seam (#408) records: the `cost` the
    /// snapshot's search reports, the one document that asks GitHub for it, and a point for each
    /// other GraphQL call it counts, whose answers report none.
    mod a_busy_hour {
        use std::fs;
        use std::path::{Path, PathBuf};

        use serde_json::{Value, json};

        use super::*;
        use crate::factory::github::gh::testing::{WALL0, fake_gh};
        use crate::factory::github::{Budget, Budgets, Gh, LoginBudget, Tracker, budget_of};
        use crate::factory::pass::testing::is_search;
        use crate::factory::runs::testing::{any_issue_views, issue_views, pull_views};

        const TOKEN: &str = "ghp_madeUpToken1234567890abcdefABCDEF";

        /// The bound P2d's exit criterion sets on an hour's GraphQL points.
        const BOUND: u64 = 500;

        /// The update checks of seven machines on the login: six `gh release list` an hour each,
        /// a point apiece (P2d, "Why").
        const UPDATE_CHECKS: u64 = 42;

        /// What a page of the snapshot's search costs, as measured. Every other GraphQL document
        /// costs one point.
        const SEARCH_PAGE_COST: u64 = 2;

        /// The pass cadence, `poll_seconds` at its default.
        const POLL: Duration = Duration::from_secs(30);

        /// How long the simulation runs on the test clock.
        const HOUR: Duration = Duration::from_secs(3600);

        /// The fleet's run slots: one more than the 10 building runs hold. A pr-open run holds
        /// none.
        const MAX_RUNS: u32 = 11;

        /// The builder's sessions: one per building run, and all it may run.
        const SESSIONS: u32 = 10;

        /// The issue each blocked ready issue names, by its `## Depends on` line or by a
        /// dependency link: open, with no `factory:*` label, so no snapshot holds it.
        const BLOCKER: u64 = 1;

        /// The building issue the second case changes.
        const CHANGING: u64 = 200;

        /// The pr-open run's issue, in the first project.
        const PR_OPEN: u64 = 300;

        /// What P2d's table counts in an hour with no change: a pr-open run's pull request is
        /// read every five minutes, and a building run's approval timeline and comments every
        /// 30 minutes.
        const PR_READS: usize = 12;
        const BACKSTOP_READS: usize = 2;

        /// What a ready issue is waiting on.
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Ready {
            /// Its body's `## Depends on` names [`BLOCKER`].
            Text,
            /// A dependency link names [`BLOCKER`].
            Link,
            Clear,
        }

        /// One project's GitHub. The hub answers every call; each GraphQL call then also goes
        /// through a real [`Gh`] on the login's [`LoginBudget`], whose program prints the hub's
        /// answer, so the counter at the seam counts it and adds the cost it reports. A page of
        /// the search is given the `rateLimit` GitHub answers it with, at [`SEARCH_PAGE_COST`];
        /// no other document asks for one.
        struct Counted {
            hub: Arc<Hub>,
            gh: Arc<Gh>,
            /// Where the program reads the answer it prints.
            dir: PathBuf,
        }

        /// The program the counted [`Gh`] runs: it prints `answer`, on stderr with a failure
        /// when `failed` is there.
        fn printing_gh(dir: &Path) -> PathBuf {
            fake_gh(
                dir,
                r#"d=$(dirname "$0")
if [ -f "$d/failed" ]; then cat "$d/answer" >&2; exit 1; fi
cat "$d/answer""#,
            )
        }

        /// The hub's answer to a page of the search, with the cost GitHub reports for it in
        /// place of the hub's.
        fn priced(answer: &str) -> String {
            let mut value: Value = serde_json::from_str(answer).unwrap();
            value["data"]["rateLimit"] = json!({
                "cost": SEARCH_PAGE_COST,
                "remaining": 4000,
                "limit": 5000,
                "resetAt": "2026-11-28T12:00:00Z",
            });
            value.to_string()
        }

        impl Tracker for Counted {
            fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
                let answer = self.hub.gh(args);
                if budget_of(args) != Budget::Graphql {
                    return answer;
                }
                let failed = self.dir.join("failed");
                let printed = match &answer {
                    Ok(stdout) if is_search(args) => priced(stdout),
                    Ok(stdout) => stdout.clone(),
                    Err(error) => error.to_string(),
                };
                fs::write(self.dir.join("answer"), &printed).unwrap();
                if answer.is_err() {
                    fs::write(&failed, "").unwrap();
                } else {
                    let _ = fs::remove_file(&failed);
                }
                let counted = self.gh.gh(args);
                // The hub's own error keeps the meaning the pass reads in it.
                answer.and(counted)
            }

            fn label_writes(&self, repo: &str) -> u64 {
                self.hub.label_writes(repo)
            }
        }

        /// The GraphQL points the counter recorded, given the `searches` among its calls: the
        /// cost the searches reported, and a point for each other GraphQL call, whose answers
        /// report none.
        fn graphql_points(budget: &Mutex<LoginBudget>, searches: u64) -> u64 {
            let budget = budget.lock().unwrap();
            let calls: u64 = budget
                .counts
                .iter()
                .filter(|((kind, _), _)| *kind == Budget::Graphql)
                .map(|(_, n)| *n)
                .sum();
            budget.points + calls - searches
        }

        /// The counter's calls by budget and command, for a failure message.
        fn spent(budget: &Mutex<LoginBudget>) -> String {
            let budget = budget.lock().unwrap();
            format!(
                "{} points from rateLimit; {:?}",
                budget.points, budget.counts
            )
        }

        fn project(n: u128) -> ProjectId {
            ProjectId(uuid::Uuid::from_u128(0x7100 + n))
        }

        /// The view of the fleet: the builder holds the login and the skill, and its
        /// [`SESSIONS`] are all it may run, so a ready issue that finds the slot free finds no machine; and
        /// the workspace and session of each building run of `rig`.
        fn view_of(rig: &Rig, building: &[u64]) -> StoreView {
            let mut view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), SESSIONS))
                .held(
                    builder_machine(),
                    MachineHeld {
                        logins: vec![LOGIN.into()],
                        skill: true,
                        ..Default::default()
                    },
                );
            for n in building {
                let (workspace, session) = ids_of(*n);
                view = view
                    .workspace(Record {
                        owner: builder_machine(),
                        version: 1,
                        deleted: false,
                        body: Workspace {
                            id: workspace,
                            project: rig.project.id,
                            name: format!("fac/{n}-1"),
                            branch: format!("fac/{n}-1"),
                            base: "main".into(),
                            setup: None,
                        },
                    })
                    .session(Record {
                        owner: builder_machine(),
                        version: 2,
                        deleted: false,
                        body: Session {
                            id: session,
                            workspace,
                            terminal: TerminalId(uuid::Uuid::from_u128(0x5_0000 + u128::from(*n))),
                            model: "opus".into(),
                            state: SessionState::Idle,
                            name: None,
                        },
                    })
                    .turn(SessionTurn {
                        session,
                        workspace,
                        project: rig.project.id,
                        turn: 1,
                        prompts: 1,
                        question: false,
                    });
            }
            view.build()
        }

        /// The workspace and session of building issue `n`'s run.
        fn ids_of(n: u64) -> (WorkspaceId, SessionId) {
            let n = u128::from(n);
            (
                WorkspaceId(uuid::Uuid::from_u128(0x3_0000 + n)),
                SessionId(uuid::Uuid::from_u128(0x4_0000 + n)),
            )
        }

        /// A run of `issue` building in a session that ran one turn, which the run has read: it
        /// idles, and nothing is sent to it.
        fn building_run(rig: &Rig, issue: u64) {
            let run = rig.run_in(issue, 1, State::Building);
            let (workspace, session) = ids_of(issue);
            let write = |event: Event| {
                rig.ledger
                    .write(&run, &event, &Cause::new(CauseStep::Start, "test"))
                    .unwrap();
            };
            write(Event::StepChanged {
                step: format!("workspace-created {workspace}"),
            });
            write(Event::SessionLaunched {
                thread_id: session.to_string(),
                worktree: None,
                branch: Some(format!("fac/{issue}-1")),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: Some(format!("Issue {issue}")),
            });
            write(Event::StepChanged {
                step: "turn-read 1".into(),
            });
            rig.hub.issue(issue, &["factory:building"]);
            rig.hub.edit(issue, |i| i.assignees = vec![LOGIN.into()]);
        }

        /// The fleet at the shape measured on 2026-11-28: three projects on one login, 44 ready
        /// issues among them (10 blocked by a `## Depends on` line, 5 by a link, 29 clear), 10
        /// building runs and 1 pr-open run, and one run slot free. Every project's pass shares
        /// the book, the clock and the login's budget.
        struct Fleet {
            rigs: Vec<Rig>,
            budget: Arc<Mutex<LoginBudget>>,
            clock: Arc<FakeClock>,
            /// The ready issues of each project, by what they wait on.
            ready: Vec<Vec<(u64, Ready)>>,
            /// The building issues of each project.
            building: Vec<Vec<u64>>,
            _dir: tempfile::TempDir,
        }

        impl Fleet {
            fn new() -> Self {
                let dir = tempfile::tempdir().unwrap();
                let program = printing_gh(dir.path());
                let clock = Arc::new(FakeClock::new());
                let budget = Budgets::default().of(LOGIN);
                let gh = Arc::new(
                    Gh::new(LOGIN, TOKEN, clock.clone(), budget.clone())
                        .with_program(program)
                        .with_wall(Arc::new(|| WALL0)),
                );
                let book = Arc::new(Book::default());
                let mut rigs = Vec::new();
                let mut ready = Vec::new();
                for p in 0..3u64 {
                    let mut rig = Rig::new();
                    let id = project(u128::from(p));
                    let settings = rig.shared.project_factory.remove(&project_id()).unwrap();
                    rig.shared.project_factory.insert(id, settings);
                    rig.project.id = id;
                    rig.shared
                        .limits
                        .insert(builder_machine(), limits(SESSIONS));
                    rig.fleet_settings(|f| {
                        f.max_runs = MAX_RUNS;
                        f.poll_seconds = 30;
                    });
                    rig.book = book.clone();
                    rig.clock = clock.clone();
                    let counted = Counted {
                        hub: rig.hub.clone(),
                        gh: gh.clone(),
                        dir: dir.path().to_path_buf(),
                    };
                    rig.tracker =
                        Hiding::new(Arc::new(counted), Arc::new(|text: &str| text.to_string()));
                    rig.hub.issue(BLOCKER, &[]);
                    rigs.push(rig);
                    ready.push(Vec::new());
                }
                // The ready issues, dealt round the projects. The blocked ones come first in
                // each project's order, so each is read before the first clear issue finds no
                // machine.
                for i in 0..44u64 {
                    let p = usize::try_from(i % 3).unwrap();
                    let n = 100 + i;
                    let kind = match i {
                        0..10 => Ready::Text,
                        10..15 => Ready::Link,
                        _ => Ready::Clear,
                    };
                    let hub = &rigs[p].hub;
                    hub.ready(n);
                    match kind {
                        Ready::Text => hub.edit(n, |issue| {
                            issue.body = format!("Do it.\n\n## Depends on\n\n- #{BLOCKER}\n");
                        }),
                        Ready::Link => hub.edit(n, |issue| issue.linked = vec![BLOCKER]),
                        Ready::Clear => {}
                    }
                    ready[p].push((n, kind));
                }
                let mut building: Vec<Vec<u64>> = vec![Vec::new(); 3];
                for j in 0..10u64 {
                    building[usize::try_from(j % 3).unwrap()].push(CHANGING + j);
                }
                for (rig, building) in rigs.iter_mut().zip(&building) {
                    for n in building {
                        building_run(rig, *n);
                    }
                    rig.view = view_of(rig, building);
                }
                // Its pull request is 12, as the gate leaves it.
                stuck_runs_failed_starts_review_rounds_and_the_fleets_slots::reviewed_pr_open(
                    &mut rigs[0],
                    PR_OPEN,
                );
                Self {
                    rigs,
                    budget,
                    clock,
                    ready,
                    building,
                    _dir: dir,
                }
            }

            /// Every project's passes for an hour, one every [`POLL`] on the test clock, with
            /// `between` run before each round of passes at its clock reading. Every pass must
            /// end well and claim nothing. Answers the reports of each project's last pass.
            fn hour(&mut self, mut between: impl FnMut(&Fleet, Duration)) -> Vec<PassReport> {
                let mut last = Vec::new();
                let mut at = Duration::ZERO;
                while at < HOUR {
                    between(self, at);
                    last.clear();
                    for rig in &mut self.rigs {
                        let report = rig.pass();
                        assert_eq!(report.failed, None, "at {at:?}: {report:?}");
                        assert!(report.claimed.is_empty(), "at {at:?}: {report:?}");
                        last.push(report);
                    }
                    self.clock.advance(POLL);
                    at += POLL;
                }
                last
            }

            /// The hour's GraphQL points with the update checks added, after the checks that make
            /// the number mean what it says: each read P2d's table counts was made as often as
            /// it says, and building issue `changed`, if any, was read more often.
            fn total(&self, last: &[PassReport], changed: Option<u64>) -> u64 {
                for (p, rig) in self.rigs.iter().enumerate() {
                    let calls = rig.hub.calls();
                    let listings: Vec<&Vec<String>> = calls
                        .iter()
                        .filter(|args| args.len() > 1 && args[0] == "issue" && args[1] == "list")
                        .collect();
                    assert!(listings.is_empty(), "project {p} listed: {listings:?}");
                    assert_eq!(
                        issue_views(&calls, BLOCKER),
                        0,
                        "project {p} read a blocker with gh issue view"
                    );
                    // Nor is the body that names one: it is the snapshot's. No issue the
                    // snapshot holds is read with it either.
                    assert_eq!(any_issue_views(&calls), 0, "project {p} ran gh issue view");
                    // One search a minute, of one page.
                    assert_eq!(calls.iter().filter(|args| is_search(args)).count(), 60);
                    let pr_reads = if p == 0 { PR_READS } else { 0 };
                    assert_eq!(pull_views(&calls), pr_reads, "project {p}");
                    for n in &self.building[p] {
                        let reads = run_reads(rig, *n);
                        if changed == Some(*n) {
                            assert!(
                                reads.0 > BACKSTOP_READS && reads.1 > BACKSTOP_READS,
                                "#{n}: {reads:?}"
                            );
                        } else {
                            assert_eq!(reads, (BACKSTOP_READS, BACKSTOP_READS), "#{n}");
                        }
                    }
                    // Every blocked ready issue was judged blocked. The slot was free, so the
                    // first clear issue went on to its claim and found no machine, and the
                    // clear issues after it wait for the same.
                    for (n, kind) in &self.ready[p] {
                        let reason = waiting_reason(&last[p], *n).unwrap_or_default();
                        match kind {
                            Ready::Text => assert!(reason.contains("Depends on"), "#{n}: {reason}"),
                            Ready::Link => {
                                assert!(
                                    reason.starts_with(&format!("blocked by #{BLOCKER}")),
                                    "#{n}: {reason}"
                                );
                                assert!(!reason.contains("Depends on"), "#{n}: {reason}");
                            }
                            Ready::Clear => assert!(
                                reason.starts_with("no machine can take it now")
                                    || reason.starts_with("waiting behind"),
                                "#{n}: {reason}"
                            ),
                        }
                    }
                }
                assert_eq!(self.rigs[0].book.runs_free(MAX_RUNS), 1);
                // The searches' points reached the counter, at their price, and nothing else
                // reported any.
                let searches = 3 * 60;
                let points = self.budget.lock().unwrap().points;
                assert_eq!(
                    points,
                    searches * SEARCH_PAGE_COST,
                    "{}",
                    spent(&self.budget)
                );
                graphql_points(&self.budget, searches) + UPDATE_CHECKS
            }
        }

        /// The reads of building issue `issue`'s run that wait on a change: its approval
        /// timeline (`text_stop`) and its comments since (`activity_since`).
        fn run_reads(rig: &Rig, issue: u64) -> (usize, usize) {
            let calls = rig.hub.calls();
            let timeline = calls
                .iter()
                .filter(|args| args.iter().any(|a| a.contains("timelineItems")))
                .filter(|args| Hub::number_arg(args) == Some(issue))
                .count();
            let comments = format!("issues/{issue}/comments?since=");
            let activity = calls
                .iter()
                .filter(|args| args.iter().any(|a| a.contains(&comments)))
                .count();
            (timeline, activity)
        }

        #[test]
        fn an_hour_with_no_issue_changing_spends_under_500_graphql_points() {
            let mut fleet = Fleet::new();
            let last = fleet.hour(|_, _| {});
            let total = fleet.total(&last, None);
            for rig in &fleet.rigs {
                assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
            }
            assert!(total < BOUND, "{total} points: {}", spent(&fleet.budget));
        }

        #[test]
        fn an_hour_with_one_building_issue_changing_every_ten_minutes_spends_under_500_points() {
            let mut fleet = Fleet::new();
            let mut changes = 0;
            let last = fleet.hour(|fleet, at| {
                if at > Duration::ZERO && at.as_secs() % 600 == 0 {
                    changes += 1;
                    let minute = at.as_secs() / 60;
                    // Issue CHANGING is the first building issue, of the first project.
                    fleet.rigs[0].hub.edit(CHANGING, |issue| {
                        issue.updated_at = format!("2026-10-04T11:{minute:02}:00Z");
                    });
                }
            });
            assert_eq!(changes, 5);
            let total = fleet.total(&last, Some(CHANGING));
            // Read at the first pass and once at each change, which the snapshot shows at the
            // pass the change comes before; each change comes before the backstop is due.
            assert_eq!(
                run_reads(&fleet.rigs[0], CHANGING),
                (1 + changes, 1 + changes)
            );
            assert!(total < BOUND, "{total} points: {}", spent(&fleet.budget));
        }
    }

    /// What the pass says of a run whose stuck path ended it as `go_stuck_after` found fit
    /// (#516): the stuck path of a stop asked for by hand, with the issue open, closed by a
    /// person between the stop's read and the stuck path's, or closed by the run's own merge;
    /// and that of the time limit, with the issue closed after the limit's own read.
    mod a_run_the_stuck_path_ends {
        use super::*;
        use crate::factory::runs::testing::issue_views;

        /// A building run of issue 5 with a stop asked for, its issue in the pass's snapshot.
        fn stop_asked_for(rig: &Rig) -> RunId {
            rig.hub.issue(5, &["factory:building"]);
            rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
            let run = rig.run_in(5, 1, State::Building);
            rig.ledger
                .write(
                    &run,
                    &Event::StopRequested {
                        by: "operator".into(),
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
            run
        }

        fn said_once(report: &PassReport, run: &RunId) -> String {
            let said: Vec<&String> = report
                .runs
                .iter()
                .filter(|(r, _)| r == run)
                .map(|(_, said)| said)
                .collect();
            assert_eq!(said.len(), 1, "{report:?}");
            said[0].clone()
        }

        fn outcome_of(rig: &Rig, run: &RunId) -> serde_json::Value {
            let finished = rig.ledger.read(run).unwrap().pop().unwrap();
            assert_eq!(finished.event, "finished");
            finished.data
        }

        #[test]
        fn a_run_that_goes_stuck_is_said_to_be_stuck() {
            let mut rig = Rig::new();
            let run = stop_asked_for(&rig);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(said_once(&report, &run), "stuck: stopped by hand");
            assert_eq!(outcome_of(&rig, &run)["outcome"], "stuck");
            assert_eq!(rig.hub.labels(5), ["factory:stuck"]);
        }

        #[test]
        fn a_run_whose_issue_a_person_closed_during_the_pass_is_said_to_be_abandoned() {
            let mut rig = Rig::new();
            let run = stop_asked_for(&rig);
            // The stop reads the issue live once, open, and the stuck path reads it again.
            rig.hub.close_after("issue view 5", 1, 5);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(said_once(&report, &run), "stop: Abandoned");
            // The stop's own read and the stuck path's: the close was found by the second.
            assert_eq!(issue_views(&rig.hub.calls(), 5), 2, "{:?}", rig.hub.calls());
            let finished = outcome_of(&rig, &run);
            assert_eq!(finished["outcome"], "stuck");
            assert!(rig.hub.labels(5).iter().all(|l| l != "factory:stuck"));
        }

        #[test]
        fn a_run_whose_own_merge_closed_the_issue_during_the_pass_is_said_to_be_ended() {
            let mut rig = Rig::new();
            let run = stop_asked_for(&rig);
            rig.ledger
                .write(
                    &run,
                    &Event::PrOpened {
                        pr: 12,
                        url: format!("https://github.com/{REPO}/pull/12"),
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
            {
                let mut hub = rig.hub.lock();
                hub.pulls.insert(12, "fac/5-1".into());
                hub.merged.insert(12);
            }
            rig.hub.close_after("issue view 5", 1, 5);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(said_once(&report, &run), "stop: Ended");
            assert_eq!(issue_views(&rig.hub.calls(), 5), 2, "{:?}", rig.hub.calls());
            assert_eq!(outcome_of(&rig, &run)["pr_end"], "merged");
        }

        /// A building run of issue 5 that reported pull request 12 and has worked past its
        /// limit (`limits.minutes` is 90 and its session launched two hours ago).
        fn past_its_time_limit(rig: &mut Rig) -> RunId {
            use crate::factory::ledger::system_ms;
            const TWO_HOURS_MS: u64 = 2 * 60 * 60 * 1000;
            rig.ledger = rig
                .ledger
                .at(1)
                .with_wall(Arc::new(|| system_ms() - TWO_HOURS_MS));
            let run = super::following_a_building_run::building_with_report(rig);
            rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
            rig.ledger
                .write(
                    &run,
                    &Event::PrOpened {
                        pr: 12,
                        url: format!("https://github.com/{REPO}/pull/12"),
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
            rig.hub.lock().pulls.insert(12, "fac/5-1".into());
            run
        }

        #[test]
        fn a_run_past_its_time_limit_whose_issue_a_person_closed_during_the_pass_is_said_to_be_abandoned()
         {
            let mut rig = Rig::new();
            let run = past_its_time_limit(&mut rig);
            // The limit's own-merge check reads the issue live once, open; the stuck path's
            // read finds it closed.
            rig.hub.close_after("issue view 5", 1, 5);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(said_once(&report, &run), "limit: Abandoned");
            assert_eq!(issue_views(&rig.hub.calls(), 5), 2, "{:?}", rig.hub.calls());
            let finished = rig.ledger.read(&run).unwrap().pop().unwrap();
            assert_eq!(finished.event, "finished");
            assert_eq!(finished.data["outcome"], "stuck");
            assert_eq!(finished.cause.as_ref().unwrap()["reason"], "issue-closed");
        }

        #[test]
        fn a_run_past_its_time_limit_whose_own_merge_closed_the_issue_during_the_pass_is_said_to_be_ended()
         {
            let mut rig = Rig::new();
            let run = past_its_time_limit(&mut rig);
            rig.hub.lock().merged.insert(12);
            rig.hub.close_after("issue view 5", 1, 5);
            let report = rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(said_once(&report, &run), "limit: Ended");
            assert_eq!(issue_views(&rig.hub.calls(), 5), 2, "{:?}", rig.hub.calls());
            assert_eq!(outcome_of(&rig, &run)["pr_end"], "merged");
        }
    }

    // #614: a building run whose session failed at launch goes stuck within 15 minutes, as #484
    // promised, and does not hold its run slot until `limits.minutes`.
    mod a_session_that_failed_at_launch {
        use std::time::Duration;

        use super::*;
        use crate::factory::runs::progress::UNREACHABLE_FOR;

        fn workspace() -> WorkspaceId {
            WorkspaceId(uuid::Uuid::from_u128(0x614))
        }

        fn session() -> SessionId {
            SessionId(uuid::Uuid::from_u128(0x6140))
        }

        /// The shape observed on 2026-11-30: a run of issue 5 launched its session and went to
        /// `building`, and nothing after. The session shows `failed` with no turn record, and
        /// its workspace is archived.
        fn stranded(rig: &mut Rig) -> RunId {
            let run = RunId::new(REPO, 5, 1).unwrap();
            let start = Cause::new(CauseStep::Start, "test");
            let write = |event: Event, cause: &Cause| {
                rig.ledger.write(&run, &event, cause).unwrap();
            };
            let step = |text: String| Event::StepChanged { step: text };
            write(step(format!("approved {LABELED_AT}")), &start);
            write(
                Event::Claimed {
                    machine: builder_machine().to_string(),
                    github_user: LOGIN.into(),
                },
                &start,
            );
            write(
                Event::StateChanged {
                    from: State::Ready,
                    to: State::Triage,
                },
                &start,
            );
            write(step("launch-model opus".into()), &start);
            write(step("workspace-requested fac/5-1".into()), &start);
            write(step(format!("workspace-created {}", workspace())), &start);
            write(step("approval-rechecked".into()), &start);
            write(step("launch-sending".into()), &start);
            write(
                Event::SessionLaunched {
                    thread_id: session().to_string(),
                    worktree: Some(workspace().to_string()),
                    branch: Some("fac/5-1".into()),
                    model_instance: None,
                    model: Some("opus".into()),
                    model_options: None,
                    resumed_from: None,
                    base: Some("main".into()),
                    title: Some("Issue 5".into()),
                },
                &start,
            );
            write(
                Event::StateChanged {
                    from: State::Triage,
                    to: State::Building,
                },
                &Cause::new(CauseStep::Start, "session-started"),
            );
            rig.view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), 0))
                .held(
                    builder_machine(),
                    MachineHeld {
                        logins: vec![LOGIN.into()],
                        skill: true,
                        ..Default::default()
                    },
                )
                .workspace(Record {
                    owner: builder_machine(),
                    version: 4,
                    deleted: true,
                    body: Workspace {
                        id: workspace(),
                        project: project_id(),
                        name: "fac/5-1".into(),
                        branch: "fac/5-1".into(),
                        base: "main".into(),
                        setup: None,
                    },
                })
                .session(Record {
                    owner: builder_machine(),
                    version: 3,
                    deleted: false,
                    body: Session {
                        id: session(),
                        workspace: workspace(),
                        terminal: TerminalId(uuid::Uuid::from_u128(0x6141)),
                        model: "opus".into(),
                        state: SessionState::Failed,
                        name: None,
                    },
                })
                .build();
            rig.hub.issue(5, &["factory:building"]);
            rig.hub
                .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
            run
        }

        /// Whether the run holds one of the fleet's run slots, as the pass counts them: a
        /// finished run is not listed.
        fn holding(rig: &Rig, run: &RunId) -> bool {
            rig.ledger
                .runs(REPO)
                .unwrap()
                .iter()
                .any(|info| info.id == *run && holds_slot(info))
        }

        fn finished(rig: &Rig, run: &RunId) -> bool {
            rig.ledger
                .read(run)
                .unwrap()
                .iter()
                .any(|event| event.event == "finished")
        }

        fn stuck_code(rig: &Rig, run: &RunId) -> Option<serde_json::Value> {
            rig.ledger
                .read(run)
                .unwrap()
                .into_iter()
                .find(|event| event.event == "stuck")
                .and_then(|event| event.cause)
                .map(|cause| cause["reason"].clone())
        }

        /// Passes a minute apart on the test clock, from the first that sees the failed
        /// session, until the run is finished or the pass at `UNREACHABLE_FOR` has run.
        /// What each pass said of the run, in order.
        fn passes(rig: &mut Rig, run: &RunId) -> Vec<String> {
            let mut said = Vec::new();
            let mut waited = Duration::ZERO;
            loop {
                let report = rig.pass();
                said.extend(
                    report
                        .runs
                        .iter()
                        .filter(|(r, _)| r == run)
                        .map(|(_, s)| s.clone()),
                );
                if finished(rig, run) || waited >= UNREACHABLE_FOR {
                    return said;
                }
                rig.clock.advance(Duration::from_secs(60));
                waited += Duration::from_secs(60);
            }
        }

        /// Whatever the owner answers for the session's first turn (written and not synced,
        /// never written, an error, or no answer), the run is stuck within 15 minutes of the
        /// first pass that sees it, with no resume spent, and no longer holds its slot.
        #[test]
        fn goes_stuck_within_15_minutes_whatever_the_probe_answers_and_lets_its_slot_go() {
            let answers: [(&str, Option<WorkerError>); 4] = [
                ("a turn the owner has", None),
                (
                    "never written",
                    Some(WorkerError::NotWritten("turn 1 will not be written".into())),
                ),
                (
                    "failed",
                    Some(WorkerError::Failed(
                        "the owner runs an older Foundry".into(),
                    )),
                ),
                (
                    "unreachable",
                    Some(WorkerError::Unreachable("timed out".into())),
                ),
            ];
            for (case, answer) in answers {
                let mut rig = Rig::new();
                let run = stranded(&mut rig);
                assert!(holding(&rig, &run), "{case}");
                for _ in 0..=UNREACHABLE_FOR.as_secs() / 60 + 1 {
                    rig.worker.inner.on_turn(match &answer {
                        None => Ok(TurnText {
                            message: String::new(),
                            question: None,
                        }),
                        Some(error) => Err(error.clone()),
                    });
                }
                let said = passes(&mut rig, &run);
                assert!(finished(&rig, &run), "{case}: {said:?}");
                assert!(!holding(&rig, &run), "{case}: {said:?}");
                assert_eq!(
                    stuck_code(&rig, &run),
                    Some(serde_json::Value::from("session-failed-at-launch")),
                    "{case}: {said:?}"
                );
                assert_eq!(rig.hub.labels(5), ["factory:stuck"], "{case}");
                assert!(
                    !rig.ledger
                        .read(&run)
                        .unwrap()
                        .iter()
                        .any(|event| event.event == "session_interrupted"),
                    "{case}: no resume is spent"
                );
            }
        }
    }
}
