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
    Seen, newest_round_machine, read_placement, read_progress, session_of, stuck_machine,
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
                        session: session_of(&k.seen),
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
                        sessions: session_of(&k.seen).into_iter().collect(),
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
                        session: progress.as_ref().and_then(session_of),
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
mod tests;
