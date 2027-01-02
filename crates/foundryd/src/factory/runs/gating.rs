//! A run while its pull request is gated.
//!
//! Ported from `src/runner/gating.ts` (the `gate` function and what it calls, not `regate`).
//! [`advance`] is one pass over a `building` run whose session has reported its pull request
//! (`building::advance` said `ReadyForGate`). A pass does at most one step of the gate and
//! returns; no pass waits on a worker. Each step is recorded in the run's ledger before the
//! thing it records is asked of GitHub or a worker, and a step already recorded is not done
//! again, so a pass cut short and repeated carries on and asks nothing twice. The lease is
//! checked, through `RunContext`'s methods, before every GitHub change and every worker call.
//!
//! What a pass does, in order:
//!
//! 1. A closed issue, a run finished or not building, a stop asked for and a run already in
//!    `pr-open` are settled as the runner settles them (`closed_issue`, `abandon`,
//!    `end_own_merge`, `go_stuck` with `stop-requested`). A run in `pr-open` is feedback's:
//!    the pass writes nothing, except that it finishes the end of a pass an earlier call left
//!    owing (the build session ended, the build workspace archived: see 7).
//! 2. A send owed from an earlier pass (`gate-sending` with no `gate_sent_back`) is finished
//!    first, under the turn it was begun for, whatever the head is doing now (6, to an ended one).
//!    Then a session still at work (starting, working, or waiting for a person), one with no
//!    turn record, one that has run no turn since a failure was sent under the newest, and a run
//!    with no pull request reported are [`GateStep::NotReady`]. A session that cannot be reached
//!    and was at rest when last seen ([`at_rest`]) is not at work: its reported pull request is
//!    gated, and a gate in flight on its machine is read, so a cut-off build machine's gate could
//!    not run as any other's. One that may be at work there on a machine unreachable for 15
//!    minutes is an interruption, and the run is the resume step's (`resume::takes_from_the_gate`,
//!    #367): a gate in flight for it could not run by [`interrupted`] before the interruption is
//!    recorded. Short of 15 minutes it is waited for.
//!    A session the fleet does not show is stuck (`session-gone`).
//! 3. A pull request that is gone, from a fork, off the base or off the run's branches is stuck
//!    (`pr-not-bound`); one that was merged or closed before a pass is recorded ends the run
//!    (`end_run`). One merged or closed after the pass is recorded has the pass finished as it
//!    stands, with nothing marked ready or posted, and the run left to feedback and stop.
//! 4. **Place.** With no gate in flight, the pass places one while a gate slot is free
//!    (`slots.gates_free`, which this pass takes: two runs in one pass do not both take the last).
//!    With none free it is [`GateStep::Queued`] and nothing is asked. Gates waiting for room go
//!    before every new claim, first in, first out (ADR 0109). A pull request GitHub says conflicts
//!    with its base is a failed attempt at once, sent back with the conflict message and taking no
//!    slot. Otherwise the pass reads the pull request's head and the base branch's tip, picks a
//!    machine through `placing::GateRoom` (a run claimed at a host gates at that host, and no
//!    machine is asked), and writes `gate-requested <attempt> <k> <head> <base-tip> <machine>` (the
//!    commit gated, recorded before the create) and then asks for the workspace `gate::request`
//!    builds from the config the context carries (the default branch's, never the worktree's). The
//!    answer is recorded as `gate-created <k> <workspace>` with a `gate_checkout` event (the time a
//!    gate runs is not the run's, `Seen::worked_ms`). A workspace the view already shows under the
//!    gate's name is not asked for again.
//! 5. **Read.** On later passes the gate's setup terminal is read from the fleet view
//!    (`Workspace::setup`, then `FleetView::terminal`). While it runs the pass is
//!    [`GateStep::Running`]. A gate that `gate::could_not_run` (the create failed, no
//!    machine qualifies, the machine unreachable for `MACHINE_GONE_AFTER`, a terminal that
//!    exited with no code) is not a failure: its slot is freed and it is tried again after
//!    `gate::backoff` passes (1, 2, 4, 8), the fifth failure being stuck. It records
//!    `gate-could-not-run <attempt> <k> <failures> <wait> <reason>`, and each pass of the wait
//!    records `gate-waiting <failures>` and is [`GateStep::BackingOff`]. A refusal while a machine
//!    that could take the gate is only at its session or load limit is no failure: the gate is
//!    [`GateStep::Waiting`]. It never spends `gate_retries`, and the attempt keeps its number. A
//!    gate that could not run and whose workspace exists on a machine that is not gone is archived
//!    by force before another is placed; a gone machine's (unreachable for `MACHINE_GONE_AFTER`) is
//!    left to `resume::orphans`, and its slot is free all the same. A gate created whose workspace
//!    or setup terminal the fleet does not show while its machine is online is given
//!    `UNSEEN_PASSES` passes (`gate-unseen <k>`) for the record to arrive, and then could not run.
//!    A terminal that exited is read once: the worker's tail is cut to its last 64 KB and kept in
//!    the `error` of a `gate_cleanup_failed` event whose `dir` is the gate's workspace name (the
//!    one event with a text field of its own, which the ledger cuts and hides on its own, so
//!    nothing done to the tail can reach the verdict), then `gate-ended <k> <exit code>` records
//!    the verdict, a short step. Then the gate's workspace is archived by force by one rule
//!    (`archive_gate`): only `archive` is called, never a create (which would start the pull
//!    request's commands). `gate-archiving <k>`, the call, then `gate-archived <k>`, written only
//!    after a call answered Ok or P1's "is not a live workspace of this machine", never from what
//!    the view shows or does not. A recorded id is always archived by call; with none (a create
//!    that failed or got no answer may have made one) every live workspace the view shows under the
//!    gate's name is, and with none shown the gate waits the unseen grace (blocking the next gate:
//!    nothing is placed until it is archived or left), then is recorded `gate-left <k> <id or ->
//!    <why>` (fixed words) for `resume::orphans` or a person. On an exit path (stuck, stop,
//!    abandon, end) a refused or unreachable archive is recorded left at once and the run goes on,
//!    as the runner notes a leftover checkout it cannot remove; while placing gates, after
//!    `ARCHIVE_TRIES` refusals. Before `pr-open` it departs from the runner, because the issue's
//!    acceptance criterion (no workspace of the run is left) requires it: every gate on a machine
//!    that is not gone, one recorded left included, is archived first, a refusal is asked again
//!    next pass and the run does not move, and after `ARCHIVE_TRIES` refusals the run is stuck ("a
//!    gate workspace could not be archived"). A gate of a gone machine is recorded left and holds
//!    nothing; the spec has that machine archive it when heard from again. A sweep of `gate-left`
//!    workspaces on an online machine belongs to tasks 28 and 30 (a follow-up), the spec keeping a
//!    stuck run's workspaces for a person anyway.
//!
//!    The build and the gate workspaces follow one rule, the gate's with the spec's 5 minutes
//!    for an unreachable gate machine (`gate::MACHINE_GONE_AFTER`) and the build's with its
//!    15 minutes (`progress::UNREACHABLE_FOR`). "Not a live workspace" counts as archived. A
//!    machine the view shows unreachable for its time is gone: the workspace is recorded left
//!    (`gate-left <k> <id> its machine is gone`, `build-left its machine is gone`) with no
//!    call. An "unreachable" answer is not an error and not a refusal: the pass waits
//!    (`NotReady`, or `BackingOff` while placing) and asks again next pass, counted on the
//!    sleep-counting clock from the first such answer (`gate-archive-waiting <k> <generation>
//!    <ms>`, `build-archive-waiting <generation> <ms>`, as the checks wait is counted); once
//!    it has lasted the machine's time the workspace is recorded left as a gone machine's
//!    (`... its archive was unreachable`). Refusals are errors asked again, counted, and after
//!    `ARCHIVE_TRIES` end the run stuck before `pr-open` ("a gate workspace could not be
//!    archived") or from it ("the build workspace could not be archived", where `go_stuck`
//!    puts the pull request back to draft). A create with no answer waits
//!    the unseen grace (`UNSEEN_PASSES`, with the passes left in `BackingOff`) on top of the
//!    backoff before the next gate is placed. Then
//!    `gate_command` lines (those of this gate not yet on record) and
//!    `gate_finished` are written, and the verdict is acted on.
//! 6. **Act.** The pull request is read again. A head that is not the one gated is
//!    `gate-head-moved <attempt> <head>`, whichever the verdict, and the next pass gates the new
//!    head as the next attempt; a pull request merged or closed meanwhile ends the run first (a
//!    merge of the gated head records the pass before it ends, unless a gate session's receipt is
//!    still owed). The attempt number is one more than the run's highest, and a gate's number `k`
//!    is one more than any earlier `gate-requested` of the whole run, so a gate's name is never
//!    reused. A round starts at the run's first gate and again at each return to `building` after
//!    `pr-open` (the same rule resets what this module reads of its own steps).
//!    - **Fail.** A pull request someone took out of draft goes back to draft first
//!      (`pr_set_draft`). With a retry left the failure goes to the session once, as the runner
//!      sends it (`gate-failing <attempt> <kind>` so a send owed is rebuilt, `gate-sending
//!      <attempt> <turn>`, `send_once` under `gate-failure <attempt> <turn>`, `gate_sent_back`):
//!      [`GateStep::SentBack`], and the gate comes back with the session's next report. A session
//!      whose process ended is resumed with it in that pass by `resume::gate_failure_owed`
//!      ([`GateStep::Resuming`]), its launch then the failure as its first message, or stuck naming
//!      the attempt with no `interruption_resumes` left. After a send begun before it ended, its
//!      next turn is asked for first: written, the send was taken and the turn is read; never
//!      written, it is resumed; failing for 15 minutes, `turn-unreadable`. With no retry left the
//!      run is stuck (`gate-retries-used-up`) whatever the session, with the factory's fixed line
//!      in the comment and the output in the ledger only. Back to draft follows `redraft`'s rule
//!      (no answer from GitHub is asked again, a refusal is stuck, a merge meanwhile ends the run).
//!    - **Pass.** `gate_command` lines then `gate-passed <head> <count>` (cause `attempt`),
//!      recorded before anything is marked ready. With `review_gate` on, a local setup exit 0
//!      first places a gate session at that commit: `gate-passed` waits for its accepted receipt,
//!      and no checks are read. Otherwise, with `required_checks`, the checks on that commit are
//!      read (`checks_read`): all passed finishes; one failed is sent back at once as a gate
//!      failure (`messages::check_failed`, key `gate-failure <attempt> <turn>`), or resumed with
//!      it if the session ended (**Fail**), stuck when no retry is left; pending or missing is
//!      [`GateStep::ChecksPending`] until `limits.checks_minutes` have passed since the wait
//!      began, then stuck (`checks-timed-out`, the read recorded first). A head that moved while
//!      the checks were waited for is gated again, like any moved head, instead of stuck. A
//!      recorded pass is finished only on the head it gated, with no exception: on every path the
//!      open pull request's head is compared with the gated commit first, and a head that moved is
//!      put back to draft when it is out of draft (by `redraft`'s rule), recorded, and gated
//!      again, spending a retry unless free (CI, below; stuck when none is left). So nothing
//!      ungated is marked ready, nor is anything left ready on a head that was not gated.
//! 7. **Finish a pass.** The pull request is marked ready first. Only then is the build session
//!    ended (`end_sessions`, recorded as `build-session-ended`), so a session is never ended while
//!    the pass can still be undone; a failure that must go back to a session already recorded
//!    ended in the round is stuck (`session-ended`) and not sent. The end of the session follows
//!    the build workspace's rule of 5: on a gone build machine, or after
//!    `progress::UNREACHABLE_FOR` of "unreachable" answers on the sleep-counting clock
//!    (`build-session-waiting <generation> <ms>`), it is recorded `build-session-left <why>` with
//!    no end, and on an exit path (stuck, stop, an ended run) an "unreachable" answer is recorded
//!    left at once. Then the results are posted once, the label moves to `pr-open` and the status
//!    comment is written (`apply_actions` of `pr-ready`, so `state_changed` is last); then the
//!    build workspace is archived by force (`build-archiving`, the call, `build-archived`), after
//!    the label, because a branch already on `origin` is all that is left to keep and an archive
//!    before it would leave a `building` run with no workspace if a write failed. The pass is
//!    [`GateStep::Passed`] once all of it is done, the build workspace archived or left (see 5); a
//!    pass cut short, failing or waiting finishes it on the next call, which asks for no end of
//!    sessions, ready, comment or label again (`gate-ready-marked <attempt>` notes the ready
//!    mark). A pull request merged on the gated head while the gate ran, with no gate session's
//!    receipt owed, has its pass recorded and finished and the run ended in that pass; when the
//!    finish is cut short or waits, the next pass finishes the recorded pass and leaves the run in
//!    `pr-open`, and ending it as merged is the feedback step's (task 28), as for any merge after
//!    a recorded pass: the runner's two steps. A `pr-open` run whose pass is finished is answered
//!    from the ledger `advance` read, with nothing more read or asked.
//!
//! The text sent to the session is `messages::gate_failed` over the tail, and the stuck
//! comment is `messages::stuck`, as the other steps do. The public `Reason:` of a stuck
//! comment holds fixed factory words; what a worker or the placement said goes in the stuck
//! detail, in the ledger only.
//!
//! The wait for `required_checks` is counted on the sleep-counting clock (`ctx.clock`), as
//! every wait the factory measures is, and not on the wall clock (`limits.minutes`, which the
//! spec takes from the events' timestamps, is the one exception, and `building` keeps it). No
//! reading of that clock survives a coordinator change, so the start is recorded with the
//! lease generation it was read under: `checks-waiting <generation> <ms>`, written when the
//! wait begins. A later pass counts `now - recorded` only when the generation is the same and
//! `now` is not below the recorded reading; otherwise (a takeover, or a reboot that reset the
//! clock) it records a new start and the wait begins again. A takeover can therefore lengthen
//! the wait, and never ends it early. The step is read from the round's steps and cleared by
//! a new `gate-passed`.
//!
//! **An attempt gated in CI** (`gate_in_ci`, `docs/specs/ci-gate.md`). Before step 4 places
//! anything, after the conflict check, a project with `gate_in_ci` chooses where the attempt is
//! gated (`choose`): a base that is not the default branch is gated locally; otherwise the changed
//! files are read, every page, then the pull request again, and a head or base that moved between
//! the two reads records nothing (`NotReady`, the next pass chooses again). A path that is
//! `.github` or under it, before or after a rename, or a list of `MAX_LISTED_FILES` or more, is
//! gated locally, exactly as without the key. Anything else records `ci-waiting <attempt> <head>
//! <generation> <ms> <base>` (`Step::CiWaiting`, which holds the time worked as a gate's checkout
//! does), places no workspace and takes no slot unless `review_gate` places a gate session
//! (`ci.rs`), which takes a gate slot, holds a red check, and must store an accepted receipt before
//! `gate-passed`. Each pass while it waits (`wait_ci`) reads the pull request and the Actions-only
//! checks on the recorded head (`CodeHost::actions_checks`) and takes the first that holds: merged
//! or closed ends the run with no pass; a head or base that moved is `gate-head-moved`, a spent
//! retry, and the next attempt is chosen again (binding check first for a base off the run's): with
//! `review_gate` off before any check is read, and on after the old head's are, where pending,
//! missing or cancelled ones make it a free `gate-moved-while-pending`; a recorded decision stands;
//! GitHub's conflict fails the attempt with the conflict message; a failed check is sent back as a
//! check failure; pending or missing waits up to `checks_minutes` from the wait's start, on the
//! clock the checks wait uses (a takeover restarts it with a `checks-waiting` step), then is stuck
//! (`checks-timed-out`); all passed records the attempt's `gate_command` lines (one per check,
//! `required check <name>`, exit code 0, and 1 for a failed one on a failure) and its
//! `gate_finished`, so the attempt counts as any other, then `gate-passed`, then the read with each
//! check's result and link, and finishes the pass as step 7 does, the results comment
//! (`gate::ci_results_comment`) built from that recorded read. A read that fails in the wait
//! decides nothing and is the pass's error until `checks_minutes` have passed, then the run is
//! stuck naming what could not be read. A pass gated in CI that a later pass finds on record is
//! read by the Actions runs alone, as it was decided, on the checks its own lines name when the
//! config no longer lists any, and a check it finds failed is also written as a failing line.
//!
//! The placement settings (`SharedSettings`) are a parameter: `RunContext` holds none, and
//! `placing::GateRoom` needs them.
//!
//! Where it differs from the runner:
//!
//! - The gate runs in a workspace of a machine, not in a local checkout under a lock: a gate
//!   in flight is the steps above, the fleet view and the gate slot, where the runner's was a
//!   lock file, a checkout directory and `FactoryGate.run`. The runner's `running` answer is
//!   [`GateStep::Running`]; its `queued`, [`GateStep::Queued`] (the caller's `Slots`, not a
//!   count of lock files). Foundry's gate checks out the head alone and does not merge the
//!   base, so a conflict is only what GitHub says (`mergeable`), with no paths.
//! - The gate's results come from the setup terminal's exit code and tail, not from command
//!   lines the gate wrote: a passed gate has one `gate_command` line per configured command
//!   with exit code 0 and no duration (so the results comment's table shows exit codes only:
//!   `gate::gate_results_comment` always has a time column, and it reads `0.0 s`), and a
//!   failed one a single line for the command `gate::result` names, with
//!   the terminal's exit code. When the tail names none (the pull request's code can erase
//!   the setup's own line), nothing is invented: the failure is the gate's commands as a
//!   whole, written `provision and gate commands joined with " && "`, and the output is the
//!   whole tail, as `gate::result` gives it.
//! - A head that moved is gated again, spending a retry unless free (CI, above); the runner's gate
//!   left it or stuck it (`checks-head-moved`). [`HEAD_KEPT_MOVING`] is the stop when none is left.
//! - A gate that could not run backs off by passes and never counts as an attempt; the runner
//!   had no such failure of its own.
//! - A failure sent back, and a stuck comment, say [`CONFIG_DIFFERS`] when `.dw/config.yml` at
//!   the head differs from the default branch's (`gate::config_differs`).
//! - The session is ended and its workspace archived by force at the pass, where the runner
//!   archived the thread and removed its worktree and left a `worktree_removed` line: Foundry
//!   writes no such line, and a build workspace that cannot be archived is asked again next
//!   pass, with the label already moved, by the rule of 5 (left when its machine is gone,
//!   stuck after `ARCHIVE_TRIES` refusals). Every gate workspace of the run is archived by
//!   force as well, and a run that ends, is abandoned or goes stuck archives its gate in
//!   flight (recorded first), but a stuck run keeps a gate session's workspace, its session ended.
//! - A turn number stands where the runner's run ordinal did, as in `building`: a failure is
//!   sent under the prompt count the turn raised (the shared `send_once` key and count).
//! - The pull request is bound by its branch and base through `binding::check`, the check
//!   `building` calls, with the same words (`the session reported PR #12 but ...`).
//!
//! Runner cases with no counterpart here:
//!
//! - `regate`, `last_pass`, `unchangedSince`, the relaunch of a failed regate and every case
//!   of the `regate:` groups (a `pr-open` run is the feedback step's, task 28, and a feedback
//!   round's new head comes back through this step).
//! - The gate log shown in the session's thread (`showGateLog`), the gate lock and
//!   `FactoryGate.run`'s checkout, leftover checkouts on disk and their removal
//!   (`removeLeftovers`; the runner's `gate_cleanup_failed` is reused, see below) and
//!   worktree removal (`worktree_removed`):
//!   replaced by the gate workspace, whose setup terminal the Factory view shows, and the
//!   forced archive of both workspaces.
//! - T3 thread status (`threadStatus`, `sessionBusy`, `THREAD_GONE` over a thread id): the
//!   fleet's session state and newest turn; a session the fleet does not show is `session-gone`.
//! - `gate refuses a run from another repo` and `gate on a run with no file`: a `RunId` names
//!   the repo and the ledger is the store.
//! - The issue text judged again before a pass is recorded (`textStop`, the cases about a
//!   changed issue text and a history that cannot be judged, and the approval on record): the
//!   text check is `watch`'s, which another task owns, as in `building`.
//! - `readyBy` (who marked a pull request ready): the tracker has no such read, so
//!   `pr_ready_outside` is written with no `by`.
//! - `apply marks the PR ready and posts the gate results once` and the other `apply:` cases:
//!   `apply_actions` is task 22's and is tested there.
//! - The forward-wait cases (`gate: waiting for the run a forwarded message starts`): a
//!   forward is another step's, the gate only waits while the session works.
//! - The runner's command-id cases are ported under their own names (`the second failure is
//!   sent with its own command id and the ordinal it read`, and the two "same command id"
//!   cases): `send_once`'s key and prompt count replace the id.
//! - `a PR out of draft is only accepted after the pass was recorded` and `a PR that is not a
//!   draft is refused when no attempt is open`: `building` puts a pull request that is out of
//!   draft back to draft when the session reports it, and the gate notes one marked ready
//!   while it ran (`pr_ready_outside`) instead of refusing it.
//! - `advance hands a recorded pass to the gate without looking at the PR`: `building`'s step.
//! - `a failed re-gate relaunches on that base, records it, and gates the fix against it`,
//!   `a ledger whose last gate line is a base-move gate_regate resumes the attempt and passes
//!   once` and the other re-gate cases of the `gate:` groups: `regate`.
//! - `the changed text path of the gate survives a failure of each call`, `the issue text is
//!   checked again before a pass is recorded and a change stops the run`, `a history that
//!   cannot be judged stops the gate with the same fixed reason as watch` and `a run with no
//!   approval on record is not marked ready`: the text check, as above.
//! - `a gate that cannot start a command is an error and writes no command line`, `a
//!   transient T3 error at gate time is an error and writes nothing` and `a thread that is
//!   gone at gate time sends the issue to stuck`'s T3 half: a gate that cannot be placed or
//!   started is `gate::could_not_run`, which backs off (`foundrys_own`).
//!
//! Runner cases whose Foundry counterpart has another name, because Foundry's behaviour
//! changes it:
//!
//! - `a PR marked ready by someone else while the gate ran still passes and names who` and `a
//!   PR marked ready outside is noted without who when GitHub names no one or cannot say`:
//!   `a_pr_marked_ready_outside_while_the_gate_ran_still_passes_and_is_noted_without_who`.
//! - `a head that moved while the checks ran is stuck and nothing is marked ready`:
//!   `a_head_that_moved_while_the_checks_ran_is_gated_again_and_nothing_is_marked_ready`
//!   (the spec gates a moved head again).
//! - `closed by the merge of a pull request whose pass is recorded is finished in two steps`:
//!   `closed_by_the_merge_of_a_pull_request_whose_pass_is_recorded_is_finished_without_marking_it_ready`
//!   (one pass finishes it as it stands, and ending the run is the feedback step's).
//!
//! Where the gate's output goes. Every gate's tail is written as the runner's
//! `gate_cleanup_failed { dir: <gate workspace name>, error: <tail> }` event, the only event
//! with a text field of its own that the ledger cuts and hides by itself, so that no cut or
//! hiding can reach the short `gate-ended <k> <code>` verdict and untrusted output is never
//! a `step_changed` that `read_progress` could read as a marker. The name is not what it says:
//! the export and a runner reader show it as a failed cleanup of a checkout named like the
//! gate, `Seen::cleanup_failed` fills with gate workspace names, and nothing in Foundry reads
//! it to decide a cleanup. The gate's number is found by comparing `dir` with
//! `gate::name(run, k)`. A dedicated gate-output event belongs in `ledger/events.rs` and is a
//! follow-up outside this issue's files.
//!
//! `start.rs` counts a gate in flight as a `gate_checkout` with no `gate_finished`, which
//! disagrees with `gate_running` during a backoff: a gate that could not run has a checkout and
//! no `gate_finished` (none is written for it) and holds no slot. Task 30 should fold that
//! rule into `gating::gate_running`.
//!
//! A created gate the fleet does not show is given `UNSEEN_PASSES` passes, and not a time on the
//! sleep-counting clock, because what it waits for is the record to sync, which is a matter of
//! the passes (each pass reads a fresh view) and not of seconds; a pass that cannot read the
//! fleet is an error and is not counted.

mod archive;
mod carrying;
mod ci;
pub(in crate::factory) mod failure;
pub use ci::read_required_checks;
mod reviewing;
pub(super) use reviewing::{
    COUNCIL_LOST, COUNCIL_NOT_STARTED, CouncilOf, SEAT_SILENT, reviewed_by_review_gate,
};
mod send_back;
mod staying;
pub(in crate::factory) use staying::with_its_reviewer;

use std::cell::{Cell, OnceCell};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;
use std::time::Duration;

use foundry_proto::director_thread::CouncilAbsent;
use foundry_proto::factory::{IssueKey, Provider, RunEvent, RunId, SessionTurn};
use foundry_proto::ids::{MachineId, SessionId, WorkspaceId};
use foundry_proto::settings::SharedSettings;
use foundry_proto::state::{SessionState, TerminalState};

use failure::{Kind, MERGE_COMMAND};

use super::base_merge::{self, Needed};
use super::binding;
use super::building::finish_posted_questions;
use super::progress::{
    CiWaiting, PassRecord, Seen, ci_waiting_of, is_lost, parse_machine, read_is_green,
    read_progress, resume_interrupted, step_text,
};
use super::redraft::{Redrafted, redraft};
use super::resume::ResumeStep;
use super::round::{agent_of, stuck_step};
use super::stuck::StuckCode;
use super::{
    ActionPayload, Closing, Ending, Issue, Progress, RunContext, RunError, Stop, abandon,
    apply_actions, closed_issue, end_own_merge, end_run, go_stuck_after, issue_detail, post_once,
    progress_from, recorded_code, recorded_decision, recorded_reason, ruling, session_id,
    without_session, workspace_id,
};
use crate::factory::config;
use crate::factory::council::{self, ready};
use crate::factory::gate::{self, CommandResult, GateResult};
use crate::factory::gate_spend::{self, Open, Tally};
use crate::factory::github::{CheckState, CheckStatus, Mergeable, PullRequest};
use crate::factory::ledger::cut_output;
use crate::factory::ledger::events::{Cause, CauseStep, CheckRead, Event, causes, names};
use crate::factory::ledger::steps::{CouncilEnd, CouncilKind, QueuedKind, SessionStuck, Step};
use crate::factory::lifecycle::{Action, Event as LifecycleEvent, State, transition};
use crate::factory::messages::{self, Message, SESSION_GONE, STOPPED_BY_HAND, prepare_output_tail};
use crate::factory::placing::{self, Floor, Reach, Slots};
use crate::factory::receipt;
use crate::factory::review;
use crate::factory::text::{self, is_commit_id};
use crate::factory::worker::{CouncilSeatStart, CreateWorkspace, FileRead, Target, WorkerError};
use crate::review_prompts::{Prompts, Unwhole};

/// How many such failures make a gate workspace one that can never be archived.
pub const ARCHIVE_TRIES: u32 = 3;
/// How many such passes in all, the one that records it included, make a created gate one
/// that could not run.
pub const UNSEEN_PASSES: u32 = 6;

pub const COUNCIL_START_EVERY: Duration = Duration::from_secs(5 * 60);

/// The public reason of a run whose pull request head kept moving until no retry was left.
pub const HEAD_KEPT_MOVING: &str = "the pull request's head kept moving, so the gate could not settle on a commit within gate_retries";

/// The public reason of a failure that has no session to go back to: the build session was
/// ended at a pass that was then undone.
pub const SESSION_ENDED: &str = "the build session was ended when the pass was begun, so a failure after it has no session to go back to";

/// The sentence added to a failure sent back and to a stuck comment when the `.dw/config.yml`
/// at the pull request's head is not the default branch's.
pub const CONFIG_DIFFERS: &str = "This pull request changes .dw/config.yml, but the factory gates with the default branch's copy, so a change to provision or gate here has no effect until it is on the default branch.";

/// What one pass of [`advance`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GateStep {
    /// Every command passed, the pull request is ready, the label is `pr-open`, the build
    /// session is ended and its workspace archived. The run stays open for feedback.
    Passed {
        pr: u64,
    },
    /// A failed attempt was sent into the session; the gate waits for it to report again.
    SentBack {
        attempt: u32,
    },
    Resuming {
        attempt: u32,
    },
    /// The run went stuck; `reason` is what the ledger records.
    Stuck {
        reason: String,
    },
    /// Nothing to gate yet: no pull request reported, the run not building, or its session at
    /// work. Also the answer of a pass that found the head moved (the next pass gates the new
    /// head) and of a failed check read while the session works.
    NotReady,
    NeedsInfo,
    /// The pull request was merged or closed (or its own merge closed the issue): the run ended.
    Ended,
    /// A person closed the issue: the run ended, nothing written on GitHub.
    Abandoned,
    /// The gate is placed and its setup terminal has not exited.
    Running,
    /// The gate passed, or the attempt is gated in CI, and the required checks are not all in:
    /// read again next pass.
    ChecksPending,
    /// No gate slot is free: nothing was written or asked.
    Queued,
    /// A gate could not run; `passes_left` more passes pass before it is tried again.
    BackingOff {
        passes_left: u32,
    },
    /// The gate waits. On a busy fleet nothing was placed or written. At a host the gate was
    /// placed and recorded but no workspace was made, and the build workspace may have been asked
    /// to rest again (its pause is not done, or the host has no room). No retry was spent.
    Waiting {
        reason: String,
    },
}

const NO_CRITERIA: &str = "The issue has no acceptance criteria.";

/// One pass over `run`, whose session reported its pull request. See the module's words.
pub fn advance(
    ctx: &RunContext<'_>,
    run: &RunId,
    shared: &SharedSettings,
    slots: &mut Slots,
    room: &dyn placing::GateRoom,
) -> Result<GateStep, RunError> {
    let events = ctx.ledger.read(run)?;
    let seen = read_progress(&events);
    if seen.finished {
        return Ok(GateStep::NotReady);
    }
    let (Some(thread), Some(last)) = (seen.thread_id.clone(), seen.last_pr.clone()) else {
        return Ok(GateStep::NotReady);
    };
    let mut gate = Gate {
        ctx,
        run,
        shared,
        room,
        issue: run.issue(),
        pr: last.pr,
        url: last.url,
        session: session_id(&thread)?,
        read: None,
        provider: agent_of(&seen),
        issue_body: OnceCell::new(),
        slot_wait: Cell::new(None),
    };
    // A closed issue is a person's move, or the run's own merged pull request, which ends the
    // run here unless a recorded pass has the gate finish it.
    let (closing, read) = closed_issue(ctx, run, &seen)?;
    gate.read = read;
    match closing {
        Closing::PersonsMove => {
            gate.end_session(true)?;
            gate.archive_all()?;
            abandon(ctx, run, &without_session(&seen), CauseStep::Gate)?;
            return Ok(GateStep::Abandoned);
        }
        Closing::OwnMerge(pull) if seen.pass.is_none() => {
            gate.end_session(true)?;
            gate.archive_all()?;
            end_own_merge(ctx, run, &without_session(&seen), CauseStep::Gate, &pull)?;
            return Ok(GateStep::Ended);
        }
        Closing::OwnMerge(_) | Closing::Open => {}
    }
    let free = slots.gates_free;
    let step = gate.pass(&events, slots);
    let kept = gate.keep_waiting(&events);
    let step = step?;
    kept?;
    let held = gate_holds_slot(&events) || slots.gates_free < free;
    if held && gate_waits_to_hear(&ctx.ledger.read(run)?) {
        slots.gates_free += 1;
    }
    Ok(step)
}

/// Whether `events` show a gate in flight, which holds one of the fleet's gate slots: placed
/// (`gate-requested`) and neither archived (`gate-archived`) nor given up on
/// (`gate-could-not-run`) since.
pub fn gate_running(events: &[RunEvent]) -> bool {
    Log::read(events).in_flight().next().is_some()
}

pub fn pr_open_unfinished(events: &[RunEvent]) -> bool {
    let seen = read_progress(events);
    seen.state == Some(State::PrOpen) && !seen.finished && !cleaned_up(&Log::read(events))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CouncilPass {
    pub(super) head: String,
    pub(super) base: String,
    pub(super) in_ci: bool,
    pub(super) needs_person: Option<u32>,
    pub(super) end: CouncilEnd,
    pub(super) every_seat_ran: bool,
    pub(super) posted_ms: u64,
}

pub(super) fn council_pass(events: &[RunEvent]) -> Option<CouncilPass> {
    let seen = read_progress(events);
    let pass = seen.pass.filter(|_| seen.state == Some(State::PrOpen))?;
    let log = Log::read(events);
    if !log.ready_marked.contains(&pass.attempt) {
        return None;
    }
    let req = log.council_pass(pass.attempt, &pass.sha)?;
    let council = req.council.as_ref()?;
    let mut base = None;
    let mut posted_ms = None;
    for event in events {
        match step_text(event).map(|text| Step::parse(&text)) {
            Some(Step::CouncilSaved {
                kind: CouncilKind::Review,
                review,
                head,
                base: reviewed,
                ..
            }) if review == council.review && head.eq_ignore_ascii_case(&pass.sha) => {
                base = Some(reviewed);
            }
            Some(Step::CouncilPosted { k, .. }) if k == req.k => posted_ms = Some(event.ms),
            _ => {}
        }
    }
    Some(CouncilPass {
        in_ci: log.is_ci(pass.attempt),
        needs_person: log.needing_a_person(pass.attempt, &pass.sha),
        end: council.end.clone()?,
        every_seat_ran: council.missing.is_empty(),
        base: base?,
        posted_ms: posted_ms?,
        head: pass.sha,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::factory) struct GatePass {
    pub(in crate::factory) attempt: u32,
    pub(in crate::factory) head: String,
    pub(in crate::factory) reviewed: bool,
}

pub(in crate::factory) fn gate_pass(
    events: &[RunEvent],
    config: &config::ProjectConfig,
) -> Option<GatePass> {
    if !config.follows_the_gate() {
        return passed_by(events, config.review);
    }
    let by_gate = passed_by(events, config::Review::ReviewGate)?;
    if by_gate.reviewed {
        return Some(by_gate);
    }
    passed_by(events, config::Review::Council)
}

fn passed_by(events: &[RunEvent], review: config::Review) -> Option<GatePass> {
    let seen = read_progress(events);
    let pass = seen.pass.filter(|_| seen.state == Some(State::PrOpen))?;
    let log = Log::read(events);
    let reviewed = match review {
        config::Review::Off => false,
        _ if log.carried(pass.attempt, &pass.sha).is_some() => true,
        config::Review::ReviewGate | config::Review::Shadow => {
            log.passed_review(pass.attempt, &pass.sha).is_some()
        }
        config::Review::Council => log.council_passed(pass.attempt, &pass.sha),
    };
    Some(GatePass {
        attempt: pass.attempt,
        head: pass.sha,
        reviewed,
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GateWork {
    pub machine: Option<MachineId>,
    pub workspaces: Vec<WorkspaceId>,
    pub sessions: Vec<SessionId>,
}

pub fn gate_work(events: &[RunEvent]) -> GateWork {
    let log = Log::read(events);
    let mut work = GateWork::default();
    for (_, req) in log.all_reqs().filter(|(_, req)| req.held()) {
        let workspace = req.created.as_deref().and_then(|t| workspace_id(t).ok());
        if let Some(id) = workspace.filter(|id| !work.workspaces.contains(id)) {
            work.workspaces.push(id);
        }
        let session = req.session_id.as_deref().and_then(|t| session_id(t).ok());
        if let Some(id) = session.filter(|id| !work.sessions.contains(id)) {
            work.sessions.push(id);
        }
    }
    work.machine = log.in_flight().find_map(|(_, req)| req.machine_id());
    work
}

pub fn could_not_run(events: &[RunEvent]) -> Option<(String, u32)> {
    let log = Log::read(events);
    log.gates
        .active_cnr()
        .or_else(|| log.reviews.active_cnr())
        .map(|cnr| (cnr.reason.clone(), cnr.failures))
}

fn cleaned_up(log: &Log) -> bool {
    log.session_done()
        && (log.build_archived || log.build_left)
        && log.all_reqs().all(|(_, req)| !req.held())
}

pub fn queued(events: &[RunEvent]) -> Option<(u32, QueuedKind, u64)> {
    Log::read(events).queued_now
}

pub fn gate_session_workspace(run: &RunId, events: &[RunEvent]) -> Option<String> {
    Log::read(events)
        .in_flight()
        .find(|(kind, req)| *kind == ReqKind::Gate && req.session)
        .map(|(_, req)| gate::name(run, req.k))
}

pub fn gate_session_running(events: &[RunEvent]) -> bool {
    Log::read(events)
        .in_flight()
        .any(|(kind, req)| kind == ReqKind::Gate && req.session && req.receipt.is_none())
}

pub fn end_gate_sessions(ctx: &RunContext<'_>, events: &[RunEvent]) -> Result<(), RunError> {
    end_sessions_where(ctx, &Log::read(events), false, |req| {
        !req.cnr && req.receipt.is_none()
    })
}

fn end_sessions_where(
    ctx: &RunContext<'_>,
    log: &Log,
    exit: bool,
    ending: impl Fn(&Req) -> bool,
) -> Result<(), RunError> {
    for req in log
        .gates
        .reqs
        .iter()
        .filter(|req| req.session && req.held())
        .filter(|req| !(exit && req.end_refused >= ARCHIVE_TRIES))
        .filter(|req| ending(req))
    {
        let Some(created) = req.created.as_deref() else {
            continue;
        };
        let state = session_shown(ctx, req)?;
        if state.is_some_and(SessionState::is_ended) {
            continue;
        }
        match ctx.end_sessions(workspace_id(created)?) {
            Ok(()) => {}
            Err(RunError::Worker(WorkerError::Unreachable(_) | WorkerError::NotRouted(_)))
                if exit => {}
            Err(RunError::Worker(_)) if !live(state) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn session_shown(ctx: &RunContext<'_>, req: &Req) -> Result<Option<SessionState>, RunError> {
    let id = req.session_id.as_deref().map(session_id).transpose()?;
    Ok(id.and_then(|id| ctx.view.session_state(id)))
}

fn exhausted(failures: u32) -> bool {
    gate::backoff(failures).is_none()
}

fn kept_when_stuck(kind: ReqKind, req: &Req) -> bool {
    kind == ReqKind::Gate && req.session
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Move {
    Free,
    Spent,
}

impl Move {
    fn event(self) -> gate_spend::Event {
        match self {
            Self::Free => gate_spend::Event::MovedWhileChecksPending,
            Self::Spent => gate_spend::Event::HeadMoved,
        }
    }
}

fn live(state: Option<SessionState>) -> bool {
    state.is_some_and(|state| !state.is_ended() && state != SessionState::Unreachable)
}

fn end_live_in(ctx: &RunContext<'_>, req: &Req) -> Result<(), RunError> {
    if live(session_shown(ctx, req)?) {
        end_session_in(ctx, req)
    } else {
        Ok(())
    }
}

fn session_wrote(read: &FileRead, req: &Req) -> bool {
    receipt::read_only_session_wrote(&req.sha, Some(&read.head), &read.status)
}

fn stop_council_in(ctx: &RunContext<'_>, req: &Req) -> Result<(), RunError> {
    let (Some(created), true) = (req.created.as_deref(), req.council.is_some()) else {
        return Ok(());
    };
    if let Err(error) = ctx.worker()?.stop_council(workspace_id(created)?) {
        tracing::debug!(k = req.k, %error, "the council review could not be stopped");
    }
    Ok(())
}

fn end_session_in(ctx: &RunContext<'_>, req: &Req) -> Result<(), RunError> {
    match end_surfacing_refusal_in(ctx, req) {
        Err(RunError::Worker(_)) => Ok(()),
        done => done,
    }
}

fn end_surfacing_refusal_in(ctx: &RunContext<'_>, req: &Req) -> Result<(), RunError> {
    let Some(created) = req.created.as_deref() else {
        return Ok(());
    };
    match end_call(ctx, workspace_id(created)?) {
        Ok(()) | Err(RunError::Worker(WorkerError::Unreachable(_) | WorkerError::NotRouted(_))) => {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

pub fn review_running(events: &[RunEvent]) -> bool {
    Log::read(events)
        .in_flight()
        .any(|(kind, _)| kind == ReqKind::Review)
}

/// Whether `events` show a gate that holds one of the fleet's gate slots: one in flight
/// ([`gate_running`]) that is made, or that was placed on a machine of the fleet. A gate at a host
/// holds none until its workspace is made (P2c, V9: a slot is held by a step whose workspace
/// exists), and one that waits for its machine to hear from the coordinator holds none until its
/// session is to start.
pub fn gate_holds_slot(events: &[RunEvent]) -> bool {
    !waiting_to_hear(events)
        && Log::read(events)
            .in_flight()
            .any(|(_, req)| req.created.is_some() || !matches!(req.target(), Ok(Target::Host(_))))
}

fn gate_waits_to_hear(events: &[RunEvent]) -> bool {
    waiting_to_hear(events) && gate_running(events)
}

fn waiting_to_hear(events: &[RunEvent]) -> bool {
    waits_to_hear_since(events).is_some()
}

fn waits_to_hear_since(events: &[RunEvent]) -> Option<u64> {
    let marks: Vec<(usize, bool)> = events
        .iter()
        .enumerate()
        .filter_map(|(at, event)| Some((at, cause_of(event)?)))
        .filter(|(_, cause)| cause.step == CauseStep::Gate)
        .filter_map(|(at, cause)| match cause.reason.as_str() {
            causes::GATE_WAITS_TO_HEAR => Some((at, true)),
            causes::GATE_HEARS_AGAIN => Some((at, false)),
            _ => None,
        })
        .collect();
    if !marks.last()?.1 {
        return None;
    }
    let now = to_start(events);
    marks.into_iter().fold(None, |since, (at, waits)| {
        let same = waits && to_start(&events[..=at]) == now;
        same.then(|| since.unwrap_or(events[at].ms))
    })
}

fn to_start(events: &[RunEvent]) -> Option<(ReqKind, u32, bool)> {
    let log = Log::read(events);
    let (kind, req) = log.in_flight().last()?;
    Some((kind, req.k, req.review_started || req.session_id.is_some()))
}

fn cause_of(event: &RunEvent) -> Option<Cause> {
    serde_json::from_value(event.cause.clone()?).ok()
}

pub fn gate_retries_used(events: &[RunEvent], attempt: u32) -> u32 {
    u32::try_from(Log::read(events).tally(attempt).gate_retries).unwrap_or(u32::MAX)
}

pub fn gate_attempt(events: &[RunEvent], seen: &Seen) -> Option<u32> {
    let log = Log::read(events);
    let (latest, next) = Gate::next_attempt(seen, &log);
    let stands = seen.pass.as_ref().map(|pass| pass.attempt) == Some(latest);
    let passed = stands && !log.moved.contains(&latest);
    let shown = if passed || seen.state == Some(State::PrOpen) {
        latest
    } else {
        next
    };
    Some(shown).filter(|attempt| *attempt > 0)
}

/// Why a gate at a host that waited is not made yet: no gate slot is free for it.
pub const NO_GATE_SLOT: &str = "no gate slot is free, so the gate waits for one";

/// Why a gate in flight on a machine that is not gone could not run when the interruption of
/// its run's session stopped it: the words of its `gate-could-not-run` step.
pub const GATE_CUT_OFF: &str = "the build session was interrupted";

/// What [`interrupted`] made of the gate in flight.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Interrupted {
    /// No gate is in flight, or it could not run and its slot is free: the interruption is
    /// recorded.
    Clear,
    /// Its forced archive is not done yet: answered "unreachable" and waited out, or a gate
    /// the fleet does not show yet given its passes. The gate keeps its slot, and the
    /// interruption waits with it.
    Waiting,
    /// Its failure to run was the fifth of its attempt: the run is stuck, as any gate's
    /// fifth failure makes it, and no interruption is recorded. `reason` is the public one.
    Stuck { reason: String },
    /// The gate's stuck path found a person had closed the issue: the run is abandoned, and no
    /// interruption is recorded.
    Abandoned,
    /// The gate's stuck path found the run's own merge had closed the issue: the run has ended,
    /// and no interruption is recorded.
    Ended,
}

/// What the gate's stuck path made of the run, as [`Interrupted`] says it. The other steps
/// are not ends of a stuck path.
fn stuck_path_end(step: GateStep) -> Result<Interrupted, RunError> {
    match step {
        GateStep::Stuck { reason } => Ok(Interrupted::Stuck { reason }),
        GateStep::Abandoned => Ok(Interrupted::Abandoned),
        GateStep::Ended => Ok(Interrupted::Ended),
        GateStep::Passed { .. }
        | GateStep::SentBack { .. }
        | GateStep::Resuming { .. }
        | GateStep::NotReady
        | GateStep::NeedsInfo
        | GateStep::Running
        | GateStep::ChecksPending
        | GateStep::Queued
        | GateStep::BackingOff { .. }
        | GateStep::Waiting { .. } => Err(RunError::Invalid(
            "the gate's stuck path did not end the run".into(),
        )),
    }
}

pub fn interrupted(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
) -> Result<Interrupted, RunError> {
    let log = Log::read(events);
    // A fifth failure to run written by a pass cut short before its stuck path began.
    let fifth = log
        .gates
        .active_cnr()
        .filter(|cnr| exhausted(cnr.failures))
        .cloned();
    let fifth_review = log
        .reviews
        .active_cnr()
        .filter(|cnr| exhausted(cnr.failures))
        .cloned();
    if fifth.is_none()
        && let Some(cnr) = fifth_review
    {
        ctx.held()?;
        let Some(gate) = Gate::of_the_ledger(ctx, run, &read_progress(events))? else {
            return Ok(Interrupted::Clear);
        };
        return stuck_path_end(gate.review_stuck(
            review::Stuck::CouldNotRun,
            Some(&cnr.reason),
            None,
        )?);
    }
    let Some((kind, req)) = log
        .gates
        .reqs
        .last()
        .filter(|req| {
            fifth.is_some()
                || (!req.cnr && req.ended.is_none() && req.held())
                || req.cut_short(&log)
        })
        .map(|req| (ReqKind::Gate, req))
        .or_else(|| {
            log.reviews
                .reqs
                .last()
                .filter(|req| {
                    (!req.cnr && req.ended.is_none() && req.held()) || req.cut_short(&log)
                })
                .map(|req| (ReqKind::Review, req))
        })
        .map(|(kind, req)| (kind, req.clone()))
    else {
        return Ok(Interrupted::Clear);
    };
    // A lost lease writes nothing: `archive_gate` records its first step before it calls.
    ctx.held()?;
    let Some(gate) = Gate::of_the_ledger(ctx, run, &read_progress(events))? else {
        return Ok(Interrupted::Clear);
    };
    if kind == ReqKind::Gate
        && !req.cnr
        && let Some(&verdict) = log.session_stuck.get(&req.k)
    {
        return stuck_path_end(gate.stuck(verdict.into(), Stop::new(verdict.text()))?);
    }
    if let Some(cnr) = fifth {
        return stuck_path_end(gate.stuck(
            StuckCode::GateCouldNotRun,
            gate.could_not_run_stop(&log, cnr.attempt, &cnr.reason)?,
        )?);
    }
    if req.cut_short(&log) {
        return match gate.could_not_run(&log, req.attempt, req.k, GATE_CUT_OFF)? {
            GateStep::BackingOff { .. } => Ok(Interrupted::Clear),
            stuck_path => stuck_path_end(stuck_path),
        };
    }
    let gone = if kind == ReqKind::Review {
        gate.gate_machine_gone(&req)
    } else {
        req.machine_id().and_then(|machine| {
            gate::could_not_run(
                None,
                ctx.view.unreachable_for(Target::Machine(machine)),
                None,
            )
        })
    };
    if gone.is_none() {
        match gate.archive_gate(kind, &req, Mode::Place)? {
            Archive::Done => {}
            Archive::Waiting | Archive::Refused(_) => return Ok(Interrupted::Waiting),
        }
    }
    let (_, log) = gate.fresh()?;
    // A gate not shown yet is given its passes (`gate-unseen`) and may still be made.
    let held = log
        .all_reqs()
        .find(|(_, r)| r.k == req.k)
        .is_some_and(|(_, r)| r.held());
    if gone.is_none() && held {
        return Ok(Interrupted::Waiting);
    }
    let reason = gone.as_deref().unwrap_or(GATE_CUT_OFF);
    match gate.could_not_run(&log, req.attempt, req.k, reason)? {
        GateStep::BackingOff { .. } => Ok(Interrupted::Clear),
        stuck_path => stuck_path_end(stuck_path),
    }
}

// ----- what the gate's own steps say -----

/// One gate placed: `gate-requested`, and what followed it.
#[derive(Clone, Debug, Default)]
struct Req {
    attempt: u32,
    k: u32,
    sha: String,
    base: String,
    machine: String,
    created: Option<String>,
    ended: Option<(i32, String)>,
    archiving: bool,
    archived: bool,
    cnr: bool,
    /// The gate was recorded as left (`gate-left`).
    left: Option<String>,
    /// Forced archives that failed, other than as unreachable.
    archive_failed: u32,
    end_refused: u32,
    dropped: bool,
    /// The lease generation and sleep-counting clock reading (ms) the archive was first
    /// answered "unreachable" at (`gate-archive-waiting`).
    archive_waiting: Option<(u64, u64)>,
    /// Passes that found the created gate's workspace or terminal missing from the fleet.
    unseen: u32,
    session: bool,
    review_started: bool,
    session_id: Option<String>,
    retired: Vec<String>,
    receipt: Option<bool>,
    criteria: Vec<String>,
    needs_person: Vec<receipt::NeedsPerson>,
    needs_person_unread: bool,
    council: Option<CouncilReq>,
    for_council: bool,
    asked_again: bool,
}

const REJECTED_FOR_ITS_FORM: &str = "the receipt was rejected only for its form";

#[derive(Clone, Debug)]
struct CouncilReq {
    review: u32,
    base: String,
    seats: Option<Vec<CouncilSeatStart>>,
    missing: Vec<CouncilAbsent>,
    end: Option<CouncilEnd>,
    saved: Option<Vec<String>>,
    posted: Option<u64>,
}

impl CouncilReq {
    fn has_findings(&self) -> bool {
        self.saved.as_ref().is_some_and(|open| !open.is_empty())
    }

    fn passed(&self) -> bool {
        self.posted.is_some() && self.clean()
    }

    fn clean(&self) -> bool {
        council::is_clean(
            self.seats.as_deref(),
            self.end.as_ref(),
            self.saved.as_deref(),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReqKind {
    Gate,
    Review,
}

impl Req {
    fn machine_id(&self) -> Option<MachineId> {
        parse_machine(&self.machine)
    }

    fn target(&self) -> Result<Target, RunError> {
        self.machine
            .parse()
            .map_err(|_| RunError::Invalid(format!("the gate's machine {:?}", self.machine)))
    }

    fn held(&self) -> bool {
        !self.archived && self.left.is_none()
    }

    fn cut_short(&self, log: &Log) -> bool {
        !self.session
            && !self.cnr
            && self.ended.is_none()
            && !self.held()
            && !self.dropped
            && !log.moved.contains(&self.attempt)
    }
}

impl ReqKind {
    fn workspace_name(self, run: &RunId, k: u32) -> String {
        match self {
            ReqKind::Gate => gate::name(run, k),
            ReqKind::Review => gate::review_name(run, k),
        }
    }
}

#[derive(Clone, Debug)]
struct SavedRound {
    k: u32,
    attempt: u32,
    saved: review::Saved,
}

#[derive(Clone, Debug)]
struct Cnr {
    attempt: u32,
    failures: u32,
    reason: String,
    reqs_at: usize,
}

#[derive(Default)]
struct Lane {
    reqs: Vec<Req>,
    cnrs: Vec<Cnr>,
    retried: Vec<u32>,
    waited: u32,
}

impl Lane {
    fn active_cnr(&self) -> Option<&Cnr> {
        self.cnrs
            .last()
            .filter(|cnr| cnr.reqs_at == self.reqs.len())
    }

    fn could_not_run(&mut self, attempt: u32, failures: u32, reason: String) {
        self.waited = 0;
        self.cnrs.push(Cnr {
            attempt,
            failures,
            reason,
            reqs_at: self.reqs.len(),
        });
    }
}

/// The gate's steps of the round the run is in, read from its events.
#[derive(Default)]
struct Log {
    gates: Lane,
    reviews: Lane,
    /// Attempts whose head moved.
    moved: BTreeSet<u32>,
    queued: BTreeMap<(u32, QueuedKind), u64>,
    queued_now: Option<(u32, QueuedKind, u64)>,
    free_moves: BTreeSet<u32>,
    moved_off_a_conflict: BTreeSet<u32>,
    session_stuck: BTreeMap<u32, SessionStuck>,
    /// What each failed attempt is, as `gate-failing` says.
    failing: BTreeMap<u32, String>,
    /// Attempts whose `gate_finished` is written.
    finished: BTreeSet<u32>,
    session_ended: bool,
    /// Attempts whose pass marked the pull request ready (`gate-ready-marked`).
    ready_marked: BTreeSet<u32>,
    /// The end of the build session was given up on (`build-session-left`).
    session_left: bool,
    /// As `Req::archive_waiting`, for the end of the build session (`build-session-waiting`).
    session_waiting: Option<(u64, u64)>,
    build_archiving: bool,
    build_archived: bool,
    build_failed: u32,
    /// As `Req::archive_waiting`, for the build workspace (`build-archive-waiting`).
    build_waiting: Option<(u64, u64)>,
    /// The build workspace was given up on (`build-left`).
    build_left: bool,
    /// The highest attempt and gate number of the whole run, and the attempt when this round
    /// began: a round's budget counts from `base_attempt`, a gate's name is never reused.
    base_attempt: u32,
    max_attempt: u32,
    max_k: u32,
    /// The output each gate left, by the gate's workspace name.
    tails: BTreeMap<String, String>,
    /// The run these steps are of.
    run: Option<RunId>,
    /// The `gate_command` lines written since the newest `gate-requested` or `ci-waiting`, as
    /// (attempt, command, exit code).
    lines: Vec<(u32, String, i64)>,
    /// The generation and sleep-counting clock reading (ms) the checks wait began at.
    checks_wait: Option<(u64, u64)>,
    /// The attempts gated in CI (`ci-waiting`), with how many gates had been requested when each
    /// was written.
    ci: Vec<(CiWaiting, usize)>,
    saved: Vec<SavedRound>,
    review_passed: BTreeSet<u32>,
    carried: BTreeMap<u32, carrying::Carried>,
    settles_sent: BTreeMap<u32, Vec<String>>,
    posted: Option<(u32, String)>,
    reread: BTreeSet<u32>,
    checks_spent: Duration,
    reread_since: Option<(u64, u64)>,
    passed: BTreeMap<u32, (String, u32)>,
    kept_checks: BTreeMap<u32, Vec<String>>,
    ruled_from: BTreeMap<u32, u32>,
    ruling_heads: BTreeMap<u32, String>,
    last_ruling: Option<u32>,
    ruled_wrong: Option<u32>,
    ruled_gate: Option<RuledGate>,
    placed_for: BTreeMap<u32, bool>,
    placed_built_in: BTreeSet<u32>,
    review_prompts: BTreeMap<u32, Prompts>,
    unwhole_prompts: BTreeMap<u32, Unwhole>,
}

#[derive(Clone, Debug)]
struct RuledGate {
    attempt: u32,
    from: u32,
    head: String,
}

/// The state a `checks_read` line writes for `state`.
fn state_name(state: CheckState) -> &'static str {
    match state {
        CheckState::Passed => "passed",
        CheckState::Failed => "failed",
        CheckState::Pending => "pending",
        CheckState::Missing => "missing",
    }
}

/// The `checks_read` event of `checks` on `sha`. A read of an attempt gated in CI (`detailed`)
/// keeps each check's result and link, which its results comment lists.
fn checks_read(sha: &str, checks: &[CheckStatus], detailed: bool) -> Event {
    Event::ChecksRead {
        sha: sha.to_owned(),
        checks: checks
            .iter()
            .map(|check| CheckRead {
                name: check.name.clone(),
                state: state_name(check.state).to_owned(),
                conclusion: Some(check.conclusion.clone())
                    .filter(|conclusion| detailed && !conclusion.is_empty()),
                url: check.url.clone().filter(|_| detailed),
            })
            .collect(),
    }
}

/// The public reason of a wait for the required checks that ran out: `missing` when a check
/// never had a result.
fn checks_timed_out(minutes: u64, missing: bool) -> String {
    if missing {
        format!("a required check was not reported within {minutes} minutes")
    } else {
        format!("the required checks did not finish within {minutes} minutes")
    }
}

/// What a read of the required checks says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChecksSay {
    /// A check failed.
    Failed,
    /// Every check passed, and there is at least one.
    Passed,
    /// Neither yet: a check is pending or missing.
    Waiting,
}

/// What `checks` say, the same for a local gate's pass and an attempt gated in CI.
fn checks_say(checks: &[CheckStatus]) -> ChecksSay {
    if checks.iter().any(|check| check.state == CheckState::Failed) {
        ChecksSay::Failed
    } else if !checks.is_empty() && checks.iter().all(|check| check.state == CheckState::Passed) {
        ChecksSay::Passed
    } else {
        ChecksSay::Waiting
    }
}

/// The names of the checks in `checks` that failed.
fn failed_names(checks: &[CheckStatus]) -> Vec<String> {
    checks
        .iter()
        .filter(|check| check.state == CheckState::Failed)
        .map(|check| check.name.clone())
        .collect()
}

const DONE_AGAIN: &str = "the session reported the same commit again after the gate sent it back";

/// What an attempt gated in CI could not read, in the stuck comment of a wait GitHub never
/// answered.
const CI_UNREAD_PULL: &str = "the pull request";
const CI_UNREAD_CHECKS: &str = "the required checks";

/// The `gate_command` line of a required check on an attempt gated in CI: `required check <name>`.
fn check_command(name: &str) -> String {
    format!("{CHECK_COMMAND}{name}")
}

/// What a required check's `gate_command` line starts with, before the check's name.
const CHECK_COMMAND: &str = "required check ";

/// The error of a pull request bound to the run that a read no longer finds.
fn gone() -> RunError {
    RunError::Invalid("a bound pull request is gone".into())
}

/// Where an attempt is gated: see `Gate::choose`.
enum Choice {
    /// In a gate workspace, as without `gate_in_ci`.
    Local,
    /// On the pull request's Actions checks, which is the second read of it.
    Ci(PullRequest),
    /// The head or the base moved between the reads: nothing is recorded.
    Again,
}

impl Log {
    fn lane(&self, kind: ReqKind) -> &Lane {
        match kind {
            ReqKind::Gate => &self.gates,
            ReqKind::Review => &self.reviews,
        }
    }

    fn all_reqs(&self) -> impl Iterator<Item = (ReqKind, &Req)> {
        let gates = self.gates.reqs.iter().map(|req| (ReqKind::Gate, req));
        gates.chain(self.reviews.reqs.iter().map(|req| (ReqKind::Review, req)))
    }

    fn all_reqs_mut(&mut self) -> impl Iterator<Item = &mut Req> {
        self.gates.reqs.iter_mut().chain(&mut self.reviews.reqs)
    }

    /// The build session is ended, or given up on.
    fn session_done(&self) -> bool {
        self.session_ended || self.session_left
    }

    fn read(events: &[RunEvent]) -> Log {
        let mut log = Log {
            run: events.first().map(|event| event.run.clone()),
            ..Log::default()
        };
        for event in events {
            let decoded = || Event::from_parts(&event.event, &event.data);
            match event.event.as_str() {
                names::STATE_CHANGED => {
                    if let Some(Event::StateChanged {
                        to: State::Building,
                        ..
                    }) = decoded()
                    {
                        // A round starts again when the run comes back to building.
                        let (attempt, k) = (log.max_attempt, log.max_k);
                        let kept_checks = log.kept_checks();
                        log = Log {
                            run: log.run.take(),
                            base_attempt: attempt,
                            max_attempt: attempt,
                            max_k: k,
                            passed: std::mem::take(&mut log.passed),
                            kept_checks,
                            ruling_heads: std::mem::take(&mut log.ruling_heads),
                            last_ruling: log.last_ruling,
                            ruled_gate: log.ruled_gate.take(),
                            ..Log::default()
                        };
                    }
                }
                names::GATE_COMMAND => {
                    if let Some(Event::GateCommand {
                        attempt,
                        command,
                        exit_code,
                        ..
                    }) = decoded()
                    {
                        log.note(attempt, 0);
                        log.lines.push((attempt, command, i64::from(exit_code)));
                    }
                }
                names::GATE_SENT_BACK | names::GATE_CHECKOUT => {
                    if let Some(
                        Event::GateSentBack { attempt, .. } | Event::GateCheckout { attempt, .. },
                    ) = decoded()
                    {
                        log.note(attempt, 0);
                    }
                }
                name if carrying::is_word_event(name) => log.drop_carried(),
                names::GATE_CLEANUP_FAILED => {
                    if let Some(Event::GateCleanupFailed { dir, error }) = decoded() {
                        // The gate's output, in a field the ledger cuts on its own, under the
                        // gate's name.
                        log.tails.insert(dir, error);
                    }
                }
                names::GATE_FINISHED => {
                    if let Some(Event::GateFinished { attempt, .. }) = decoded() {
                        log.finished.insert(attempt);
                    }
                }
                names::STEP_CHANGED => {
                    if let Some(Event::StepChanged { step }) = decoded() {
                        if let Step::GatePassed { sha, n } = Step::parse(&step)
                            && let Some(attempt) = event
                                .cause
                                .as_ref()
                                .and_then(|cause| cause.get("attempt"))
                                .and_then(serde_json::Value::as_u64)
                                .and_then(|attempt| u32::try_from(attempt).ok())
                        {
                            log.passed.insert(attempt, (sha.to_lowercase(), n));
                            log.last_ruling = None;
                        }
                        log.step(&step);
                    }
                }
                names::CHECKS_READ => {
                    if let Some(Event::ChecksRead { sha, checks }) = decoded() {
                        log.checks_read(&sha, &checks);
                    }
                }
                _ => {}
            }
        }
        let tails: Vec<Option<String>> = log
            .all_reqs()
            .map(|(_, req)| log.tail_of(req.k).cloned())
            .collect();
        for (req, tail) in log.all_reqs_mut().zip(tails) {
            if let Some((_, text)) = &mut req.ended {
                *text = tail.unwrap_or_default();
            }
        }
        log.ruled_wrong = log.last_ruling.filter(|&k| ruling::ruled_wrong(events, k));
        log
    }

    /// The output the gate `k` left, found by its workspace's name.
    fn tail_of(&self, k: u32) -> Option<&String> {
        let run = self.run.as_ref()?;
        self.tails
            .get(&gate::name(run, k))
            .or_else(|| self.tails.get(&gate::review_name(run, k)))
    }

    fn rejected_for_its_form(&self, req: &Req) -> Option<&String> {
        let run = self.run.as_ref().filter(|_| req.asked_again)?;
        self.tails.get(&gate::receipt_name(run, req.k))
    }

    fn kind_of(&self, k: u32) -> ReqKind {
        if self.reviews.reqs.iter().any(|req| req.k == k) {
            ReqKind::Review
        } else {
            ReqKind::Gate
        }
    }

    fn move_kind(&self, attempt: u32) -> Move {
        if self.free_moves.contains(&attempt) {
            Move::Free
        } else {
            Move::Spent
        }
    }

    fn conflict_stands(&self, attempt: u32, pull: &PullRequest) -> bool {
        match pull.mergeable {
            Mergeable::Conflicting => true,
            Mergeable::Mergeable => self.conflict_committed(attempt),
            Mergeable::Unknown => self.conflict_recorded(attempt),
        }
    }

    fn conflict_committed(&self, attempt: u32) -> bool {
        match self.failing.get(&attempt) {
            Some(kind) => Kind::of(kind) == Some(Kind::Conflict),
            None => self.conflict_recorded(attempt) && self.work_stopped(attempt),
        }
    }

    fn work_stopped(&self, attempt: u32) -> bool {
        let review_dropped = self
            .reviews
            .reqs
            .iter()
            .rev()
            .find(|req| req.attempt == attempt)
            .is_some_and(|req| req.dropped);
        let session_stopped = self
            .session_req(attempt)
            .filter(|req| !req.cnr && req.receipt.is_none())
            .is_some_and(|req| req.archiving || !req.held());
        review_dropped || session_stopped
    }

    fn conflict_recorded(&self, attempt: u32) -> bool {
        self.lines
            .iter()
            .rev()
            .find(|(of, command, _)| *of == attempt && command == MERGE_COMMAND)
            .is_some_and(|(_, _, code)| *code != 0)
    }

    fn owed_before_a_conflict(&self, attempt: u32) -> Option<Kind> {
        match self.failing.get(&attempt) {
            Some(kind) => {
                Kind::of(kind).filter(|kind| matches!(kind, Kind::Review | Kind::Receipt))
            }
            None => self
                .session_req(attempt)
                .filter(|req| req.receipt == Some(false))
                .map(|_| Kind::Receipt),
        }
    }

    fn failed_on_a_conflict(&self, attempt: u32) -> bool {
        self.moved_off_a_conflict.contains(&attempt)
            || self
                .failing
                .get(&attempt)
                .is_some_and(|kind| Kind::of(kind) == Some(Kind::Conflict))
    }

    fn head_moved(&mut self, attempt: u32) {
        self.queued_now = None;
        self.moved.insert(attempt);
        if !self.failing.contains_key(&attempt)
            && self.owed_before_a_conflict(attempt).is_none()
            && !self.ended_with_open_findings(attempt)
            && self.conflict_recorded(attempt)
        {
            self.moved_off_a_conflict.insert(attempt);
        }
        self.note(attempt, 0);
    }

    fn ended_with_open_findings(&self, attempt: u32) -> bool {
        let ran = || {
            self.reviews
                .reqs
                .iter()
                .rev()
                .filter(|req| req.attempt == attempt && !req.cnr)
        };
        ran()
            .find(|req| req.council.is_none() && req.ended.is_some())
            .is_some_and(|req| {
                let tail = self.tail_of(req.k).map_or("", String::as_str);
                reviewing::ended_open(self, req, tail)
            })
            || ran()
                .find_map(|req| req.council.as_ref())
                .is_some_and(CouncilReq::has_findings)
    }

    fn follows_a_conflict(&self, attempt: u32) -> bool {
        attempt
            .checked_sub(1)
            .is_some_and(|before| self.failed_on_a_conflict(before))
    }

    fn is_a_lone_conflict(&self, attempt: u32) -> bool {
        self.failed_on_a_conflict(attempt) && !self.follows_a_conflict(attempt)
    }

    fn lone_conflicts(&self, attempt: u32) -> u64 {
        let lone = (self.base_attempt..attempt)
            .filter(|failed| self.is_a_lone_conflict(*failed) && !self.free_moves.contains(failed))
            .count();
        u64::try_from(lone).unwrap_or(u64::MAX)
    }

    fn tally(&self, attempt: u32) -> Tally {
        let review_rounds = self
            .failing
            .iter()
            .filter(|(failed, kind)| {
                **failed < attempt && matches!(Kind::of(kind), Some(Kind::Review | Kind::Receipt))
            })
            .count();
        let review_rounds = u64::try_from(review_rounds).unwrap_or(u64::MAX);
        let attempts = u64::from(attempt.saturating_sub(self.base_attempt));
        let free_moves = self
            .free_moves
            .iter()
            .filter(|moved| **moved < attempt && **moved >= self.base_attempt)
            .count();
        let free_moves = u64::try_from(free_moves).unwrap_or(u64::MAX);
        let mut sent_back: Vec<&SavedRound> = Vec::new();
        for round in self.saved.iter().rev() {
            let failed_review = self
                .failing
                .get(&round.attempt)
                .is_some_and(|kind| Kind::of(kind) == Some(Kind::Review));
            let counted = sent_back
                .last()
                .is_some_and(|later| later.attempt == round.attempt);
            if round.attempt < attempt && failed_review && !counted {
                sent_back.push(round);
            }
        }
        let mut sent_back = sent_back.into_iter().map(|round| &round.saved.open);
        let last_review = sent_back.next();
        let repeated = last_review
            .zip(sent_back.next())
            .is_some_and(|(last, before)| last.same_findings_as(before));
        Tally {
            gate_retries: attempts
                .saturating_sub(1)
                .saturating_sub(review_rounds)
                .saturating_sub(free_moves)
                .saturating_sub(self.lone_conflicts(attempt)),
            review_rounds,
            last_review: last_review.cloned(),
            repeated,
        }
    }

    fn checks_read(&mut self, sha: &str, checks: &[CheckRead]) {
        let Some((attempt, posted)) = &self.posted else {
            return;
        };
        if read_is_green(checks) && posted.eq_ignore_ascii_case(sha) {
            self.reread.insert(*attempt);
        }
    }

    fn passed_review(&self, attempt: u32, sha: &str) -> Option<&review::Saved> {
        let mut rounds = self.saved.iter().rev();
        let passed = rounds.find(|round| {
            round.attempt == attempt
                && self.review_passed.contains(&round.k)
                && round.saved.status == "done"
                && round.saved.score == "5"
                && round.saved.head.eq_ignore_ascii_case(sha)
        });
        passed.map(|round| &round.saved)
    }

    fn council_passed(&self, attempt: u32, sha: &str) -> bool {
        self.council_pass(attempt, sha).is_some()
    }

    fn council_pass(&self, attempt: u32, sha: &str) -> Option<&Req> {
        self.reviews.reqs.iter().rev().find(|req| {
            req.attempt == attempt
                && !req.cnr
                && !req.dropped
                && req.sha.eq_ignore_ascii_case(sha)
                && req.council.as_ref().is_some_and(CouncilReq::passed)
        })
    }

    fn council_with_findings(&self, attempt: u32, sha: &str) -> Option<&Req> {
        self.reviews
            .reqs
            .iter()
            .rev()
            .find(|req| req.attempt == attempt && req.council.is_some() && !req.cnr && !req.dropped)
            .filter(|req| {
                req.sha.eq_ignore_ascii_case(sha)
                    && req.council.as_ref().is_some_and(CouncilReq::has_findings)
            })
    }

    fn in_flight(&self) -> impl Iterator<Item = (ReqKind, &Req)> {
        let gate = self.gates.reqs.last().map(|req| (ReqKind::Gate, req));
        let review = self.reviews.reqs.last().map(|req| (ReqKind::Review, req));
        gate.into_iter()
            .chain(review)
            .filter(|(_, req)| req.held() && !req.cnr)
    }

    fn could_not_run_count(&self, kind: ReqKind, attempt: u32) -> u32 {
        let lane = self.lane(kind);
        let cnrs = lane.cnrs.iter().filter(|c| c.attempt == attempt).count();
        let retried = lane.retried.iter().filter(|a| **a == attempt).count();
        u32::try_from(cnrs + retried).unwrap_or(u32::MAX)
    }

    fn note(&mut self, attempt: u32, k: u32) {
        self.max_attempt = self.max_attempt.max(attempt);
        self.max_k = self.max_k.max(k);
    }

    fn left_queue(&mut self, attempt: u32) {
        self.queued.remove(&(attempt, QueuedKind::Review));
        self.queued.remove(&(attempt, QueuedKind::Council));
    }

    fn step(&mut self, step: &str) {
        match Step::parse(step) {
            Step::GateRequested {
                attempt,
                k,
                head,
                base,
                target,
            } => {
                self.note(attempt, k);
                self.lines.clear();
                self.queued_now = None;
                self.queued.remove(&(attempt, QueuedKind::Gate));
                self.gates.reqs.push(Req {
                    attempt,
                    k,
                    sha: head,
                    base,
                    machine: target,
                    ..Req::default()
                });
            }
            Step::GateSessionRequested {
                attempt,
                k,
                head,
                base,
                target,
                criteria,
            } => {
                self.note(attempt, k);
                self.lines.clear();
                self.queued_now = None;
                self.left_queue(attempt);
                self.gates.reqs.push(Req {
                    attempt,
                    k,
                    sha: head,
                    base,
                    machine: target,
                    session: true,
                    criteria,
                    for_council: self.is_for_the_council(k),
                    ..Req::default()
                });
            }
            Step::GateSessionReviewer { k, council } => {
                self.placed_for.insert(k, council);
            }
            Step::GateSessionBuiltIn { k } => {
                self.placed_built_in.insert(k);
            }
            Step::GateSessionStarted { k, session } => {
                if let Some(req) = self.req(Some(k)) {
                    req.session_id = Some(session);
                }
            }
            Step::GateSessionRetried {
                attempt, k, reason, ..
            } => {
                self.note(attempt, k);
                if let Some(req) = self.req(Some(k)) {
                    req.asked_again |= reason == REJECTED_FOR_ITS_FORM;
                    req.needs_person.clear();
                    req.needs_person_unread = false;
                    req.end_refused = 0;
                    if let Some(old) = req.session_id.take() {
                        req.retired.push(old);
                    }
                }
                self.gates.retried.push(attempt);
            }
            Step::GateMovedWhilePending { attempt, .. } => {
                self.head_moved(attempt);
                self.free_moves.insert(attempt);
            }
            Step::GateSessionStuck {
                attempt,
                k,
                verdict,
            } => {
                self.note(attempt, k);
                self.session_stuck.insert(k, verdict);
            }
            Step::GateReceiptNeedsPerson { k, items } => {
                if let Some(req) = self.req(Some(k)) {
                    req.needs_person = items;
                }
            }
            Step::GateReceiptPassed { k } => {
                if let Some(req) = self.req(Some(k)) {
                    req.receipt = Some(true);
                }
            }
            Step::GateReceiptFailed { k } => {
                if let Some(req) = self.req(Some(k)) {
                    req.receipt = Some(false);
                }
            }
            Step::GateCouldNotRun {
                attempt,
                k,
                failures,
                reason,
                ..
            } => {
                self.note(attempt, k);
                if let Some(req) = self.req(Some(k)) {
                    req.cnr = true;
                }
                self.gates.could_not_run(attempt, failures, reason);
            }
            Step::GateWaiting { .. } => self.gates.waited += 1,
            Step::GateQueued { attempt, kind, ms } => {
                self.queued.insert((attempt, kind), ms);
                self.queued_now = Some((attempt, kind, ms));
            }
            ci @ Step::CiWaiting { .. } => {
                if let Some(wait) = ci_waiting_of(&ci) {
                    self.note(wait.attempt, 0);
                    // An attempt's lines are its own: a conflict line written before it is not.
                    self.lines.clear();
                    // The wait for the checks begins with the attempt: a takeover restarts it with a
                    // `checks-waiting` step, as the wait after a local gate's pass does.
                    self.checks_wait = Some(wait.since);
                    self.checks_spent = Duration::ZERO;
                    self.reread_since = None;
                    self.ci.push((wait, self.gates.reqs.len()));
                }
            }
            Step::ChecksWaiting { generation, ms } => {
                self.checks_wait = Some((generation, ms));
            }
            Step::ChecksRereading { generation, ms, .. } => {
                self.reread_since = Some((generation, ms));
            }
            Step::ChecksSpent { ms } => {
                self.checks_spent = Duration::from_millis(ms);
            }
            Step::GatePassed { .. } => {
                self.checks_wait = None;
            }
            Step::GateHeadMoved { attempt, .. } => self.head_moved(attempt),
            Step::GateFailing { attempt, kind } => {
                self.note(attempt, 0);
                self.failing.insert(attempt, kind);
                self.last_ruling = None;
            }
            Step::GateReadyMarked { attempt } => {
                self.ready_marked.insert(attempt);
            }
            Step::GateSending { .. }
            | Step::GateResultsCommenting { .. }
            | Step::GateResultsPosted => {}
            Step::GateCreated { k, workspace } => {
                if let Some(req) = self.req(Some(k)) {
                    req.created = Some(workspace);
                }
            }
            Step::GateEnded { k, code } => {
                if let Some(req) = self.req(Some(k)) {
                    req.ended = Some((code, String::new()));
                }
            }
            Step::GateArchiving { k } => {
                if let Some(req) = self.req(Some(k)) {
                    req.archiving = true;
                }
            }
            Step::GateArchived { k } => {
                if let Some(req) = self.req(Some(k)) {
                    req.archived = true;
                }
            }
            Step::GateLeft { k, why, .. } => {
                if let Some(req) = self.req(Some(k)) {
                    req.left = Some(why);
                }
            }
            Step::GateArchiveWaiting { k, generation, ms } => {
                if let Some(req) = self.req(Some(k)) {
                    req.archive_waiting = Some((generation, ms));
                }
            }
            Step::BuildArchiveWaiting { generation, ms } => {
                self.build_waiting = Some((generation, ms));
            }
            Step::BuildLeft { .. } => self.build_left = true,
            Step::GateArchiveFailed { k } => {
                if let Some(req) = self.req(Some(k)) {
                    req.archive_failed += 1;
                }
            }
            Step::GateEndRefused { k } => {
                if let Some(req) = self.req(Some(k)) {
                    req.end_refused += 1;
                }
            }
            Step::ReviewDropped { k } => {
                if let Some(req) = self.req(Some(k)) {
                    req.dropped = true;
                }
            }
            Step::GateUnseen { k } => {
                if let Some(req) = self.req(Some(k)) {
                    req.unseen += 1;
                }
            }
            Step::BuildSessionEnded => self.session_ended = true,
            Step::BuildSessionLeft { .. } => self.session_left = true,
            Step::BuildSessionWaiting { generation, ms } => {
                self.session_waiting = Some((generation, ms));
            }
            Step::BuildArchiving => self.build_archiving = true,
            Step::BuildArchiveFailed => self.build_failed += 1,
            Step::BuildArchived => self.build_archived = true,
            Step::ReconcileSessionEnded
            | Step::ReconcileEndRefused { .. }
            | Step::ReconcileArchiving { .. }
            | Step::ReconcileArchived { .. }
            | Step::ReconcileLeft { .. }
            | Step::RoundArchiving { .. }
            | Step::RoundArchiveAsked { .. }
            | Step::RoundMachine { .. }
            | Step::RoundMachineGivenUp { .. }
            | Step::RoundRequested { .. }
            | Step::RoundWorkspace { .. }
            | Step::RoundEndingSessions { .. }
            | Step::RoundSending { .. }
            | Step::RoundResending { .. }
            | Step::ResumeTurnFailing { .. }
            | Step::ResumeTurnAnswered { .. }
            | Step::ResumeTurnWaiting { .. }
            | Step::ResumeTurnShown { .. }
            | Step::FeedbackRead { .. }
            | Step::ConflictsAsked
            | Step::ConflictsRound { .. }
            | Step::ClaimMoved { .. }
            | Step::ClaimMovedGivenUp { .. }
            | Step::LaunchSending
            | Step::LaunchSendingResumed { .. }
            | Step::LaunchPullRequest { .. }
            | Step::LaunchBase { .. }
            | Step::LaunchModel { .. }
            | Step::LaunchProvider { .. }
            | Step::LaunchResuming { .. }
            | Step::LaunchResending { .. }
            | Step::LaunchEndingSessions
            | Step::SandboxWaiting
            | Step::MachineWaiting
            | Step::MachineWaitOver
            | Step::LaunchTaken { .. }
            | Step::LaunchResent { .. }
            | Step::WorkspaceRequested { .. }
            | Step::WorkspaceCreated { .. }
            | Step::Approved { .. }
            | Step::ApprovalWithdrawn
            | Step::ApprovalRechecked
            | Step::DirectorAccepted { .. }
            | Step::Builder { .. }
            | Step::DirectorAsked { .. }
            | Step::DirectorAnswered { .. }
            | Step::ResumeByComment
            | Step::StuckCommenting { .. }
            | Step::StuckStop { .. }
            | Step::StuckDetail { .. }
            | Step::QuestionsCommenting { .. }
            | Step::SendRefused { .. }
            | Step::SendTyped { .. }
            | Step::TurnRead { .. }
            | Step::ResultLineReminding { .. }
            | Step::ResultLineReminded
            | Step::InterruptionSent { .. }
            | Step::RateLimitedSent { .. }
            | Step::ServerErrorRetry { .. }
            | Step::AgentDiedResumed { .. }
            | Step::ForwardWait { .. }
            | Step::ForwardWaitCancelled { .. }
            | Step::CouncilSeats {
                kind: CouncilKind::Shadow,
                ..
            }
            | Step::CouncilMissing {
                kind: CouncilKind::Shadow,
                ..
            }
            | Step::CommentsUnreadFrom { .. }
            | Step::CommentRefused { .. }
            | Step::CommentDropped { .. }
            | Step::BodyEditRefused { .. }
            | Step::BodyEditDropped { .. }
            | Step::ClaimRepairedFinished
            | Step::ClaimRepairedReleased
            | Step::ClaimAssigning
            | Step::TurnModeRelay => {}
            step @ (Step::SendIntent { .. } | Step::BodyEditForwarded { .. }) => {
                if carrying::brings_words(&step) {
                    self.drop_carried();
                }
            }
            Step::Unknown(text) => self.unread_needs_person(&text),
            Step::ReviewCarried {
                attempt,
                reviewed,
                head,
            } => {
                self.note(attempt, 0);
                self.posted = Some((attempt, head.clone()));
                self.carried
                    .insert(attempt, carrying::Carried { reviewed, head });
            }
            Step::ReviewRequested {
                attempt,
                k,
                head,
                target,
            } => {
                self.note(attempt, k);
                self.queued_now = None;
                self.left_queue(attempt);
                self.reviews.reqs.push(Req {
                    attempt,
                    k,
                    sha: head,
                    machine: target,
                    ..Req::default()
                });
            }
            Step::ReviewSessionRequested {
                attempt,
                k,
                head,
                target,
                workspace,
            } => {
                self.note(attempt, k);
                self.queued_now = None;
                self.left_queue(attempt);
                self.reviews.reqs.push(Req {
                    attempt,
                    k,
                    sha: head,
                    machine: target,
                    created: Some(workspace),
                    session: true,
                    ..Req::default()
                });
            }
            Step::CouncilRequested {
                attempt,
                k,
                head,
                target,
                workspace,
                review,
            } => {
                self.note(attempt, k);
                self.queued_now = None;
                self.left_queue(attempt);
                self.reviews.reqs.push(Req {
                    attempt,
                    k,
                    sha: head,
                    machine: target,
                    created: Some(workspace),
                    session: true,
                    council: Some(CouncilReq {
                        review,
                        base: String::new(),
                        seats: None,
                        missing: Vec::new(),
                        end: None,
                        saved: None,
                        posted: None,
                    }),
                    ..Req::default()
                });
            }
            Step::CouncilEnded { k, end } => {
                if let Some(req) = self.req(Some(k)) {
                    req.ended = Some((0, String::new()));
                    if let Some(council) = &mut req.council {
                        council.end = Some(end);
                    }
                }
            }
            Step::CouncilPosted { k, comment } => {
                let passed = self.req(Some(k)).and_then(|req| {
                    let council = req.council.as_mut()?;
                    council.posted = Some(comment);
                    council.passed().then(|| (req.attempt, req.sha.clone()))
                });
                if passed.is_some() {
                    self.posted = passed;
                }
            }
            Step::ReviewSessionStarted { k } => {
                if let Some(req) = self.req(Some(k)) {
                    req.review_started = true;
                }
            }
            Step::ReviewSettlesSent { k, ids } => {
                self.settles_sent.insert(k, ids);
            }
            Step::ReviewPrompts { k, part } => {
                if let Some(whole) = self.unwhole_prompts.entry(k).or_default().take(part) {
                    self.review_prompts.insert(k, whole);
                }
            }
            Step::CouncilSeats {
                kind: CouncilKind::Review,
                k,
                seats,
            } => {
                if let Some(council) = self.req(Some(k)).and_then(|req| req.council.as_mut()) {
                    council.seats = Some(seats);
                }
            }
            Step::CouncilMissing {
                kind: CouncilKind::Review,
                k,
                missing,
            } => {
                if let Some(council) = self.req(Some(k)).and_then(|req| req.council.as_mut()) {
                    council.missing = missing;
                }
            }
            Step::CouncilBase { k, base } => {
                if let Some(council) = self.req(Some(k)).and_then(|req| req.council.as_mut()) {
                    council.base = base;
                }
            }
            Step::CouncilStarted { k } => {
                if let Some(req) = self.req(Some(k)) {
                    req.review_started = true;
                }
            }
            Step::CouncilSaved {
                kind: CouncilKind::Review,
                review,
                head,
                open,
                ..
            } => {
                if let Some(council) = self
                    .reviews
                    .reqs
                    .iter_mut()
                    .rev()
                    .filter(|req| req.sha.eq_ignore_ascii_case(&head))
                    .filter_map(|req| req.council.as_mut())
                    .find(|council| council.review == review && council.end.is_some())
                {
                    council.saved = Some(open);
                }
            }
            Step::ReviewCouldNotRun {
                attempt,
                k,
                failures,
                reason,
                ..
            } => {
                self.note(attempt, k);
                if let Some(req) = self.req(Some(k)) {
                    req.cnr = true;
                }
                self.reviews.could_not_run(attempt, failures, reason);
            }
            Step::ReviewWaiting { .. } => self.reviews.waited += 1,
            Step::ReviewSaved {
                k,
                status,
                round,
                score,
                head,
                blockers,
                actions,
                settled,
                comment,
                ids,
            } => {
                let attempt = self
                    .reviews
                    .reqs
                    .iter()
                    .find(|req| req.k == k)
                    .map_or(0, |req| req.attempt);
                let saved = SavedRound {
                    k,
                    attempt,
                    saved: review::Saved {
                        status,
                        round,
                        score,
                        head,
                        open: Open {
                            blockers,
                            actions,
                            ids,
                        },
                        settled,
                        comment,
                    },
                };
                self.saved.push(saved);
            }
            Step::ReviewPassed { k } => {
                self.review_passed.insert(k);
                let posted = self
                    .all_reqs()
                    .find(|(_, req)| req.k == k)
                    .map(|(_, req)| (req.attempt, req.sha.clone()));
                self.posted = posted;
            }
            Step::RulingRequested { k, head, .. } => {
                self.ruling_heads.insert(k, head.to_lowercase());
            }
            Step::RulingSaved { k, .. } => {
                self.last_ruling = Some(k);
                self.ruled_gate = None;
            }
            Step::RulingUnseen { .. }
            | Step::RulingStarted { .. }
            | Step::RulingRefused { .. }
            | Step::RulingEnded { .. }
            | Step::RulingLogin { .. }
            | Step::RulingBase { .. }
            | Step::RulingSecretWaiting { .. }
            | Step::RulingSecretHeld { .. }
            | Step::RulingSecretCommenting { .. }
            | Step::RulingSecretPosted { .. }
            | Step::CouncilFinding { .. }
            | Step::CouncilSaved { .. }
            | Step::CouncilShadowAsked { .. }
            | Step::CouncilShadowChosen { .. }
            | Step::CouncilShadowStarted { .. }
            | Step::CouncilShadowWhy { .. }
            | Step::CouncilShadow { .. }
            | Step::MergeWaiting { .. }
            | Step::MergeUnknown { .. }
            | Step::MergeHeld { .. }
            | Step::MergeSent { .. }
            | Step::MergeRecorded { .. }
            | Step::MergeCommented { .. }
            | Step::QueueJoined { .. }
            | Step::QueueBuilding { .. }
            | Step::QueueBuilt { .. }
            | Step::QueueResult { .. }
            | Step::QueueLeft { .. }
            | Step::QueueSentBack { .. }
            | Step::QueueOrdered { .. }
            | Step::QueueWindow { .. }
            | Step::QueueUnbuilt { .. }
            | Step::QueueSteppedOut { .. }
            | Step::QueueRefused { .. }
            | Step::QueueHeld { .. }
            | Step::QueueCleared { .. } => {}
            Step::RulingGateRequested {
                attempt,
                k,
                head,
                target,
                from,
            } => {
                self.note(attempt, k);
                self.queued_now = None;
                self.left_queue(attempt);
                self.ruled_from.insert(attempt, from);
                let (needs_person, needs_person_unread) = self
                    .passing_receipt(from, &head)
                    .map_or((Vec::new(), true), |req| {
                        (req.needs_person.clone(), req.needs_person_unread)
                    });
                self.gates.reqs.push(Req {
                    attempt,
                    k,
                    sha: head.clone(),
                    machine: target,
                    session: true,
                    receipt: Some(true),
                    needs_person,
                    needs_person_unread,
                    for_council: self.is_for_the_council(k),
                    ..Req::default()
                });
                self.ruled_gate = Some(RuledGate {
                    attempt,
                    from,
                    head: head.to_lowercase(),
                });
            }
        }
    }

    fn passing_receipt(&self, attempt: u32, sha: &str) -> Option<&Req> {
        self.gates.reqs.iter().rev().find(|req| {
            req.attempt == attempt && req.sha.eq_ignore_ascii_case(sha) && req.receipt == Some(true)
        })
    }

    fn needing_a_person(&self, attempt: u32, sha: &str) -> Option<u32> {
        let req = self
            .passing_receipt(attempt, sha)
            .filter(|req| !req.needs_person_unread)?;
        u32::try_from(req.needs_person.len()).ok()
    }

    fn unread_needs_person(&mut self, text: &str) {
        let mut words = text.split_whitespace();
        if words.next() != Some("gate-receipt-needs-person") {
            return;
        }
        let k = words.next().and_then(|k| k.parse().ok());
        let named = self.gates.reqs.iter().rposition(|req| Some(req.k) == k);
        let req = match named {
            Some(at) => self.gates.reqs.get_mut(at),
            None => self.gates.reqs.last_mut(),
        };
        if let Some(req) = req {
            req.needs_person_unread = true;
        }
    }

    fn req(&mut self, k: Option<u32>) -> Option<&mut Req> {
        let k = k?;
        self.all_reqs_mut().find(|req| req.k == k)
    }

    fn local_pass(&self) -> Option<&Req> {
        let at = self.gates.reqs.iter().rposition(|req| !req.session)?;
        let setup = &self.gates.reqs[at];
        let after = &self.gates.reqs[at + 1..];
        let passed = !setup.cnr && setup.ended.as_ref().is_some_and(|(code, _)| *code == 0);
        let sessions = !after.is_empty()
            && after
                .iter()
                .all(|req| req.session && req.attempt == setup.attempt);
        (passed && sessions).then_some(setup)
    }

    fn is_for_the_council(&self, k: u32) -> bool {
        self.placed_for.get(&k).copied().unwrap_or(false)
    }

    fn placed_for_built_in(&self, review: &Req) -> bool {
        let gate = self
            .gates
            .reqs
            .iter()
            .rev()
            .find(|gate| {
                gate.session
                    && gate.attempt == review.attempt
                    && gate.created.is_some()
                    && gate.created == review.created
            })
            .or_else(|| self.session_req(review.attempt));
        gate.is_some_and(|gate| self.placed_built_in.contains(&gate.k))
    }

    fn retry_of(&self, review: &Req) -> Option<&Req> {
        self.reviews
            .reqs
            .iter()
            .rev()
            .find(|first| {
                first.session
                    && first.council.is_none()
                    && first.review_started
                    && first.k < review.k
            })
            .filter(|first| {
                first.attempt == review.attempt
                    && first.sha.eq_ignore_ascii_case(&review.sha)
                    && (first.cnr || first.dropped)
            })
    }

    fn session_req(&self, attempt: u32) -> Option<&Req> {
        self.gates
            .reqs
            .iter()
            .rev()
            .find(|req| req.session && req.attempt == attempt)
    }

    fn setup_req(&self, attempt: u32) -> Option<&Req> {
        self.gates
            .reqs
            .iter()
            .rev()
            .find(|req| !req.session && req.attempt == attempt)
    }

    /// The attempt gated in CI that no gate but a gate session has been requested since: the one
    /// that waits, unless it is closed.
    fn ci_wait(&self) -> Option<&CiWaiting> {
        self.ci
            .last()
            .filter(|(_, reqs_at)| {
                self.gates.reqs[(*reqs_at).min(self.gates.reqs.len())..]
                    .iter()
                    .all(|req| req.session)
            })
            .map(|(wait, _)| wait)
    }

    /// The `ci-waiting` step of `attempt` when it was gated in CI: its newest gating is that
    /// step, with no gate requested for it since.
    fn ci_of(&self, attempt: u32) -> Option<&CiWaiting> {
        self.ci
            .iter()
            .find(|(wait, reqs_at)| {
                wait.attempt == attempt
                    && !self.gates.reqs[(*reqs_at).min(self.gates.reqs.len())..]
                        .iter()
                        .any(|req| req.attempt == attempt && !req.session)
            })
            .map(|(wait, _)| wait)
    }

    /// Whether `attempt` was gated in CI.
    fn is_ci(&self, attempt: u32) -> bool {
        self.ci_of(attempt).is_some()
            || (self.setup_req(attempt).is_none()
                && self.ruled_from.get(&attempt).is_some_and(|from| {
                    self.ci_of(*from).is_some() || self.kept_checks.contains_key(from)
                }))
    }

    fn kept_checks(&self) -> BTreeMap<u32, Vec<String>> {
        let mut kept = self.kept_checks.clone();
        let attempts: BTreeSet<u32> = self
            .ci
            .iter()
            .map(|(wait, _)| wait.attempt)
            .chain(self.ruled_from.keys().copied())
            .collect();
        for attempt in attempts {
            if self.is_ci(attempt) {
                kept.insert(attempt, self.ci_passed_checks(attempt));
            }
        }
        kept
    }

    fn passed_root(&self, attempt: u32) -> Option<(String, u32)> {
        let mut root = attempt;
        let mut visited = BTreeSet::from([attempt]);
        loop {
            if let Some(passed) = self.passed.get(&root) {
                return Some(passed.clone());
            }
            let &from = self.ruled_from.get(&root)?;
            if !visited.insert(from) {
                return None;
            }
            root = from;
        }
    }

    /// The checks attempt `attempt`, gated in CI, recorded as passed: the names its
    /// `required check <name>` lines with exit code 0 give.
    fn ci_passed_checks(&self, attempt: u32) -> Vec<String> {
        let own: Vec<String> = self
            .lines
            .iter()
            .filter(|(line_attempt, _, code)| *line_attempt == attempt && *code == 0)
            .filter_map(|(_, command, _)| command.strip_prefix(CHECK_COMMAND))
            .map(str::to_owned)
            .collect();
        if !own.is_empty() {
            return own;
        }
        if let Some(from) = self.ruled_from.get(&attempt) {
            return match self.kept_checks.get(from) {
                Some(checks) => checks.clone(),
                None => self.ci_passed_checks(*from),
            };
        }
        own
    }
}

/// `n` attempts as the stuck comment counts them: "1 attempt", "2 attempts".
fn attempts(n: u32) -> String {
    format!("{n} {}", if n == 1 { "attempt" } else { "attempts" })
}

/// What a forced archive of a gate came to: see `Gate::archive_gate`.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Archive {
    /// Archived, recorded left, or nothing more to ask this pass.
    Done,
    /// Answered "unreachable" by a machine not given up on yet: asked again next pass.
    Waiting,
    /// Refused `ARCHIVE_TRIES` times before `pr-open`, with what the worker said last.
    Refused(String),
}

/// Where a gate workspace is archived from: see `Gate::archive_gate`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Place,
    Exit,
    PrOpen,
}

const LEFT_GONE: &str = "its machine is gone";
const LEFT_UNSHOWN: &str = "no workspace was shown for it";
const LEFT_UNREACHABLE: &str = "its archive was unreachable";
const LEFT_REFUSED: &str = "its archive was refused";
const LEFT_CREATE_REFUSED: &str = "its create was refused";

/// A forced archive of `id`, where P1's answer that it is not a live workspace counts as done.
fn archive_call(ctx: &RunContext<'_>, id: WorkspaceId) -> Result<(), RunError> {
    match ctx.archive(id) {
        Err(RunError::Worker(WorkerError::Gone(_))) => Ok(()),
        done => done,
    }
}

fn end_call(ctx: &RunContext<'_>, id: WorkspaceId) -> Result<(), RunError> {
    match ctx.end_sessions(id) {
        Err(RunError::Worker(WorkerError::Gone(_))) => Ok(()),
        done => done,
    }
}

/// Whether the session can take a message now: only an idle one.
fn can_take_a_message(state: SessionState) -> bool {
    state == SessionState::Idle
}

fn commands_ran(pass: &PassRecord) -> Vec<CommandResult> {
    let count = usize::try_from(pass.count).unwrap_or(0);
    let mut ran: Vec<CommandResult> = pass
        .lines
        .iter()
        .filter(|line| line.command != MERGE_COMMAND)
        .map(|line| CommandResult {
            command: line.command.clone(),
            exit_code: line.exit_code,
            duration_ms: line.duration_ms,
        })
        .collect();
    ran.split_off(ran.len().saturating_sub(count))
}

fn checks_decided(seen: &Seen, of: impl Fn(&str, Option<u32>) -> bool) -> bool {
    seen.checks_failed
        .as_ref()
        .is_some_and(|failed| of(&failed.sha, failed.attempt))
        || seen
            .checks_timed_out
            .as_ref()
            .is_some_and(|timed| of(&timed.sha, timed.attempt))
}

fn resumed(attempt: u32, step: ResumeStep) -> Result<GateStep, RunError> {
    match step {
        ResumeStep::Archiving { .. } => Ok(GateStep::Resuming { attempt }),
        ResumeStep::Stuck { reason } => Ok(GateStep::Stuck { reason }),
        ResumeStep::Abandoned => Ok(GateStep::Abandoned),
        ResumeStep::Ended => Ok(GateStep::Ended),
        other => Err(RunError::Invalid(format!(
            "the resume of a gate failure owed answered {other:?}"
        ))),
    }
}

fn resume_interruption(events: &[RunEvent]) -> Option<usize> {
    events.iter().rposition(resume_interrupted)
}

fn failing_of(event: &RunEvent) -> Option<(u32, Kind)> {
    match Step::parse(&step_text(event)?) {
        Step::GateFailing { attempt, kind } => Some((attempt, Kind::of(&kind)?)),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Anchor {
    Failing,
    Ruled,
}

fn interrupted_since(events: &[RunEvent], attempt: u32, anchor: Anchor) -> bool {
    let at = (0..events.len()).rposition(|at| match anchor {
        Anchor::Failing => failing_of(&events[at]).is_some_and(|(n, _)| n == attempt),
        Anchor::Ruled => ruling::saved_of(events, at).is_some(),
    });
    matches!((at, resume_interruption(events)), (Some(at), Some(interrupted)) if interrupted > at)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owed {
    Failure(Kind),
    Ruling(u32),
}

pub(super) fn owed_attempt(events: &[RunEvent]) -> Option<(usize, u32)> {
    owed(events).map(|(at, attempt, _)| (at, attempt))
}

fn sent_back_of(event: &RunEvent) -> Option<u32> {
    if event.event != names::GATE_SENT_BACK {
        return None;
    }
    match Event::from_parts(&event.event, &event.data) {
        Some(Event::GateSentBack { attempt, .. }) => Some(attempt),
        _ => None,
    }
}

fn sending_of(event: &RunEvent) -> Option<u32> {
    match Step::parse(&step_text(event)?) {
        Step::GateSending { attempt, .. } => Some(attempt),
        _ => None,
    }
}

fn sent_unrecorded(events: &[RunEvent], attempt: u32, ordinal: u32) -> bool {
    let Some(at) = events.iter().rposition(|event| {
        step_text(event)
            .is_some_and(|text| Step::parse(&text) == Step::GateSending { attempt, ordinal })
    }) else {
        return false;
    };
    !events[at..]
        .iter()
        .filter_map(sent_back_of)
        .any(|sent| sent == attempt)
}

fn owed(events: &[RunEvent]) -> Option<(usize, u32, Owed)> {
    let interrupted = resume_interruption(events)?;
    let from = events[..interrupted]
        .iter()
        .rposition(|event| event.event == names::SESSION_LAUNCHED)
        .map_or(0, |at| at + 1);
    owed_between(events, from, interrupted).map(|(attempt, owed)| (interrupted, attempt, owed))
}

fn owed_between(events: &[RunEvent], from: usize, until: usize) -> Option<(u32, Owed)> {
    let sent: BTreeSet<u32> = events[from..until]
        .iter()
        .filter_map(sent_back_of)
        .collect();
    (from..until).rev().find_map(|at| {
        let event = &events[at];
        if let Some((attempt, kind)) = failing_of(event) {
            return (!sent.contains(&attempt)).then_some((attempt, Owed::Failure(kind)));
        }
        let (k, true) = ruling::saved_of(events, at)? else {
            return None;
        };
        let attempt = events[..at].iter().rev().find_map(sending_of)?;
        let sent = events[at..until]
            .iter()
            .filter_map(sent_back_of)
            .any(|sent| sent == attempt);
        (!sent).then_some((attempt, Owed::Ruling(k)))
    })
}

fn unsent(events: &[RunEvent]) -> Option<(u32, Owed)> {
    if recorded_code(&read_progress(events)) != Some(StuckCode::GateFailureUnsent) {
        return None;
    }
    let from = events
        .iter()
        .rposition(|event| event.event == names::SESSION_LAUNCHED)
        .map_or(0, |at| at + 1);
    owed_between(events, from, events.len())
}

pub(super) fn went_unsent(events: &[RunEvent]) -> bool {
    unsent(events).is_some()
}

pub(super) struct Owing<'a, 'c> {
    ctx: &'a RunContext<'c>,
    run: &'a RunId,
    events: &'a [RunEvent],
    owed: Option<(u32, Owed)>,
    unsent: bool,
    read: OnceCell<Option<OwedGate<'a, 'c>>>,
}

struct OwedGate<'a, 'c> {
    gate: Gate<'a, 'c>,
    seen: Seen,
    log: Log,
    pull: Option<PullRequest>,
}

impl<'a, 'c> Owing<'a, 'c> {
    pub(super) fn unsent(ctx: &'a RunContext<'c>, run: &'a RunId, events: &'a [RunEvent]) -> Self {
        Self {
            ctx,
            run,
            events,
            owed: unsent(events),
            unsent: true,
            read: OnceCell::new(),
        }
    }

    pub(super) fn to_a_resume(
        ctx: &'a RunContext<'c>,
        run: &'a RunId,
        events: &'a [RunEvent],
    ) -> Self {
        Self {
            ctx,
            run,
            events,
            owed: owed(events).map(|(_, attempt, owed)| (attempt, owed)),
            unsent: false,
            read: OnceCell::new(),
        }
    }

    pub(super) fn base_merge(&self) -> Result<Option<Needed>, RunError> {
        let Some((attempt, Owed::Failure(kind))) = self.owed else {
            return Ok(None);
        };
        if kind == Kind::Command {
            return Ok(None);
        }
        Ok(self.read()?.and_then(|read| {
            let pull = read.pull.as_ref()?;
            read.gate
                .base_to_merge(&read.seen, &read.log, attempt, kind, pull)
        }))
    }

    pub(super) fn failure(
        &self,
        room: Option<usize>,
        merged: Option<&str>,
    ) -> Result<Option<Message>, RunError> {
        let Some((attempt, owed)) = self.owed else {
            return Ok(None);
        };
        if self.unsent && self.read()?.is_some_and(|read| read.pull.is_none()) {
            return Ok(None);
        }
        let kind = match owed {
            Owed::Failure(kind) => kind,
            Owed::Ruling(k) => return ruling::ruled_message(self.ctx, self.run, self.events, k),
        };
        let Some(read) = self.read()? else {
            return Err(RunError::Invalid(format!(
                "run {} owes the failure of gate attempt {attempt} with no session or pull request on record",
                self.run
            )));
        };
        let pull = read.pull.as_ref().ok_or_else(gone)?;
        read.gate
            .failure_message(&read.seen, &read.log, attempt, kind, pull, room, merged)
            .map(Some)
    }

    fn read(&self) -> Result<Option<&OwedGate<'a, 'c>>, RunError> {
        if let Some(read) = self.read.get() {
            return Ok(read.as_ref());
        }
        let read = match Gate::of_the_ledger(self.ctx, self.run, &read_progress(self.events))? {
            Some(gate) => {
                let (seen, log) = gate.fresh()?;
                let pull = self.ctx.tracker()?.pull_request(self.ctx.repo(), gate.pr)?;
                Some(OwedGate {
                    gate,
                    seen,
                    log,
                    pull,
                })
            }
            None => None,
        };
        Ok(self.read.get_or_init(|| read).as_ref())
    }
}

/// Whether the session is at work, so that nothing is gated or read of it yet. A session that
/// finished or failed is not: its last turn stands and is gated. Nor is one that cannot be
/// reached and was [`at_rest`] when last seen: the gate needs the pull request it reported, not
/// the session, and a gate in flight on its machine must be read to be found gone. Whether it can
/// be sent a message is `can_take_a_message`'s, which is stricter.
fn busy(state: SessionState, seen: &Seen, turn: Option<&SessionTurn>) -> bool {
    match state {
        SessionState::Idle | SessionState::Finished | SessionState::Failed => false,
        SessionState::Unreachable => !at_rest(seen, turn),
        _ => true,
    }
}

/// Whether nothing shows that a session on a machine that cannot be reached is at work there:
/// the fleet shows it as last seen, its newest turn read, no prompt after that turn and no
/// question, and the ledger has no message sent to it that the fleet does not show yet.
pub(super) fn at_rest(seen: &Seen, turn: Option<&SessionTurn>) -> bool {
    turn.is_some_and(|turn| {
        turn.turn > 0
            && !turn.question
            && turn.prompts <= turn.turn
            && seen.turn_read.is_some_and(|read| read >= turn.turn)
            && !seen
                .sends
                .values()
                .any(|send| send.count >= turn.prompts && send.may_have_typed())
    })
}

// ----- one pass -----

// Placement, the one reader of the shared settings, is never reached from a gate of the ledger.
static NO_PLACEMENT: LazyLock<SharedSettings> = LazyLock::new(SharedSettings::default);

struct Gate<'a, 'c> {
    ctx: &'a RunContext<'c>,
    run: &'a RunId,
    shared: &'a SharedSettings,
    room: &'a dyn placing::GateRoom,
    issue: IssueKey,
    pr: u64,
    url: String,
    session: SessionId,
    read: Option<Issue>,
    provider: Provider,
    issue_body: OnceCell<String>,
    slot_wait: Cell<Option<(u32, placing::Need, u64)>>,
}

impl<'a, 'c> Gate<'a, 'c> {
    fn of_the_ledger(
        ctx: &'a RunContext<'c>,
        run: &'a RunId,
        seen: &Seen,
    ) -> Result<Option<Self>, RunError> {
        let (Some(thread), Some(last)) = (seen.thread_id.as_deref(), seen.last_pr.clone()) else {
            return Ok(None);
        };
        Ok(Some(Gate {
            ctx,
            run,
            shared: &NO_PLACEMENT,
            room: &placing::Alone,
            issue: run.issue(),
            pr: last.pr,
            url: last.url,
            session: session_id(thread)?,
            read: None,
            provider: agent_of(seen),
            issue_body: OnceCell::new(),
            slot_wait: Cell::new(None),
        }))
    }
}

impl Gate<'_, '_> {
    fn cause(&self, reason: &str) -> Cause {
        Cause::new(CauseStep::Gate, reason)
    }

    fn attempt_cause(&self, reason: &str, attempt: Option<u32>) -> Cause {
        match attempt {
            Some(attempt) => self.cause(reason).attempt(attempt),
            None => self.cause(reason),
        }
    }

    fn write(&self, step: &Step, reason: &str, attempt: Option<u32>) -> Result<(), RunError> {
        self.ctx
            .write_step(self.run, step, &self.attempt_cause(reason, attempt))
    }

    fn record(&self, event: Event, reason: &str, attempt: u32) -> Result<(), RunError> {
        self.ctx
            .record(self.run, event, &self.cause(reason).attempt(attempt))
    }

    fn session_need(&self) -> placing::Need {
        placing::Need::of_review(self.ctx.config.review)
    }

    fn reviewer_not_ready(&self) -> Option<String> {
        if self.session_need() != placing::Need::Council {
            return None;
        }
        self.ctx
            .seats_not_ready(self.shared, &self.ctx.council_seats(self.shared))
            .map(|missing| {
                format!("no machine can take the gate with the council's seats: {missing}")
            })
    }

    fn owes_settles(&self, k: u32) -> Result<bool, RunError> {
        Ok(self.ctx.settings.project.director.is_empty()
            && self.ctx.config.review_gate
            && !self.settles_owed(k)?.is_empty())
    }

    fn queue(
        &self,
        log: &Log,
        attempt: u32,
        need: placing::Need,
        room: bool,
        floor: Floor,
    ) -> Result<placing::InLine, RunError> {
        if !room {
            super::building::end_machine_wait(self.ctx, self.run, CauseStep::Gate)?;
        }
        let kind = match need {
            placing::Need::Gate => QueuedKind::Gate,
            placing::Need::Council => QueuedKind::Council,
            _ => QueuedKind::Review,
        };
        let since = log.queued.get(&(attempt, kind)).copied();
        let line = self.room.wait(placing::GateWait {
            run: self.run,
            attempt,
            need,
            room,
            login: &self.ctx.project.fleet_login,
            since,
            now: self.ctx.ledger.now_ms(),
            provider: self.provider,
            floor,
        });
        if since.is_none() || self.fresh()?.0.clock_runs() {
            self.write(
                &Step::GateQueued {
                    attempt,
                    kind,
                    ms: line.since,
                },
                "gate-queued",
                Some(attempt),
            )?;
        }
        Ok(line)
    }

    fn waiting_for_room(
        &self,
        log: &Log,
        attempt: u32,
        need: placing::Need,
        refused: &placing::Refused,
    ) -> Result<GateStep, RunError> {
        let floor = match refused.reader {
            Reach::None => Floor::Any,
            Reach::Ready | Reach::Away => Floor::Settles,
        };
        let line = self.queue(log, attempt, need, true, floor)?;
        super::building::note_machine_wait(self.ctx, self.run, CauseStep::Gate, refused)?;
        let why = refused.of_allowed_machines().unwrap_or_else(|| {
            let head = if refused.paused {
                placing::MACHINES_PAUSED
            } else {
                "no machine can take the gate: "
            };
            format!("{head}{}", refused.reasons.join("; "))
        });
        Ok(GateStep::Waiting {
            reason: format!(
                "waiting for room, {} of {} in the gate queue; {why}",
                line.place, line.of
            ),
        })
    }

    fn place_on(
        &self,
        need: placing::Need,
        k: u32,
    ) -> Result<Result<Target, placing::Refused>, RunError> {
        let mut who = placing::For::project(
            &self.ctx.project.fleet_login,
            self.shared,
            self.ctx.project.id,
        )
        .run_on(self.shared, self.provider);
        if need == placing::Need::Council {
            let seats = self.ctx.council_seats(self.shared);
            who = who.ready_for(self.shared, ready::wanted(&seats));
        }
        let reader = if self.owes_settles(k)? {
            placing::settles_reader(self.ctx.view, self.shared, who.clone(), need)
        } else {
            Reach::None
        };
        if reader != Reach::None {
            who = who.above(Floor::Settles);
        }
        Ok(self
            .room
            .place(
                self.ctx.view,
                self.shared,
                who,
                need,
                self.run,
                &gate::name(self.run, k),
            )
            .map(Target::Machine)
            .map_err(|refused| placing::Refused { reader, ..refused }))
    }

    /// The ledger as it stands.
    fn fresh(&self) -> Result<(Seen, Log), RunError> {
        let events = self.ctx.ledger.read(self.run)?;
        Ok((read_progress(&events), Log::read(&events)))
    }

    fn at(&self, seen: &Seen) -> Progress {
        progress_from(self.run, CauseStep::Gate, seen, State::Building)
    }

    fn retries(&self) -> u64 {
        self.ctx.config.limits.gate_retries
    }

    fn base<'s>(&'s self, seen: &'s Seen) -> &'s str {
        seen.base.as_deref().unwrap_or(&self.ctx.config.base)
    }

    fn commands(&self) -> Vec<String> {
        self.ctx
            .config
            .provision
            .iter()
            .chain(&self.ctx.config.gate)
            .cloned()
            .collect()
    }

    fn build_workspace(&self, seen: &Seen) -> Result<Option<WorkspaceId>, RunError> {
        seen.worktree
            .as_deref()
            .or(seen.workspace.as_deref())
            .map(workspace_id)
            .transpose()
    }

    // ----- ending the run's own workspaces -----

    /// The machine the build workspace is on: its session's owner as the view shows it, else
    /// the machine the ledger places that workspace on.
    fn build_machine(&self, seen: &Seen, workspace: WorkspaceId) -> Option<MachineId> {
        self.ctx
            .view
            .session_of(workspace)
            .map(|record| record.owner)
            .or_else(|| super::progress::workspace_machine(seen, workspace))
    }

    /// Whether the view shows the build machine unreachable for `progress::UNREACHABLE_FOR`.
    fn build_machine_gone(&self, seen: &Seen, workspace: WorkspaceId) -> bool {
        self.build_machine(seen, workspace)
            .is_some_and(|machine| is_lost(self.ctx.view.unreachable_for(Target::Machine(machine))))
    }

    fn builder_out_of_reach(&self, seen: &Seen, state: SessionState) -> Result<bool, RunError> {
        if state != SessionState::Unreachable {
            return Ok(false);
        }
        Ok(self
            .build_workspace(seen)?
            .is_some_and(|workspace| self.build_machine_gone(seen, workspace)))
    }

    /// The build session ended, once, by the build workspace's rule (`archive_build`): on a
    /// gone machine it is recorded left (`build-session-left <why>`) with no call, and an
    /// "unreachable" answer is waited out on the sleep-counting clock
    /// (`build-session-waiting <generation> <ms>`) for `progress::UNREACHABLE_FOR`, then
    /// recorded left. On an exit path (`exit`: the run ends or goes stuck) an "unreachable"
    /// answer is recorded left at once, as a gate's archive is. `false` while it is waited
    /// out.
    fn end_session(&self, exit: bool) -> Result<bool, RunError> {
        let (seen, log) = self.fresh()?;
        if log.session_done() {
            return Ok(true);
        }
        if let Some(workspace) = self.build_workspace(&seen)? {
            let left = |why: &str| {
                self.write(
                    &Step::BuildSessionLeft {
                        why: why.to_owned(),
                    },
                    "build-session-left",
                    None,
                )
                .map(|()| true)
            };
            if self.build_machine_gone(&seen, workspace) {
                return left(LEFT_GONE);
            }
            match self.ctx.end_sessions(workspace) {
                Ok(()) => {}
                Err(RunError::Worker(WorkerError::Unreachable(_) | WorkerError::NotRouted(_))) => {
                    if exit
                        || is_lost(self.waited(
                            log.session_waiting,
                            |generation, ms| Step::BuildSessionWaiting { generation, ms },
                            "build-session-waiting",
                        )?)
                    {
                        return left(LEFT_UNREACHABLE);
                    }
                    return Ok(false);
                }
                Err(error) => return Err(error),
            }
        }
        self.write(&Step::BuildSessionEnded, "build-session-ended", None)?;
        Ok(true)
    }

    fn wait_reading(
        &self,
        since: Option<(u64, u64)>,
    ) -> Result<Result<Duration, (u64, u64)>, RunError> {
        let (generation, now) = self.reading()?;
        Ok(super::time_waited(since, generation, now).ok_or((generation, now)))
    }

    fn reading(&self) -> Result<(u64, u64), RunError> {
        let generation = self.ctx.held()?;
        let now = u64::try_from(self.ctx.clock.now().as_millis()).unwrap_or(u64::MAX);
        Ok((generation, now))
    }

    /// The stuck path, with the build session ended first and once.
    fn stuck(&self, code: StuckCode, stop: Stop) -> Result<GateStep, RunError> {
        self.end_session(true)?;
        self.archive_all_except(kept_when_stuck)?;
        end_sessions_where(self.ctx, &self.fresh()?.1, true, |_| true)?;
        let (seen, _) = self.fresh()?;
        let mut at = self.at(&seen);
        // Ended above, so the stuck path stops nothing. It keeps the build workspace, unless
        // its machine is gone, which `end_session` does not call either.
        let keep = self
            .build_workspace(&seen)?
            .filter(|workspace| !self.build_machine_gone(&seen, *workspace));
        let reason = recorded_reason(&stop);
        let end = go_stuck_after(
            self.ctx,
            self.issue,
            &mut at,
            code,
            stop,
            None,
            Ending::Ended { keep },
        )?;
        Ok(stuck_step(
            end,
            GateStep::Stuck { reason },
            GateStep::Abandoned,
            GateStep::Ended,
        ))
    }

    /// A stuck decision an earlier pass began, finished with the words it recorded.
    fn resume_stuck(&self, seen: &Seen) -> Result<GateStep, RunError> {
        let Some(decision) = recorded_decision(self.run, seen)? else {
            let Some(reason) = &seen.stuck else {
                return Err(RunError::Invalid(format!(
                    "run {} has no stuck path",
                    self.run
                )));
            };
            return self.stuck(StuckCode::StuckResumed, Stop::new(reason.clone()));
        };
        let mut stop = decision.stop;
        stop.detail = seen.stuck_detail.clone();
        if decision.code == StuckCode::ChecksRetriesUsedUp
            && let Some(failed) = &seen.checks_failed
        {
            // The attempt the failure was decided for, read as it was gated.
            let (_, log) = self.fresh()?;
            let ci = failed.attempt.is_some_and(|attempt| log.is_ci(attempt));
            let list = self.failed_checks(ci, &failed.sha, &failed.failed)?;
            stop.session_text = Some(prepare_output_tail(&messages::checks_failure_text(
                &failed.sha,
                &list,
            )));
        }
        self.stuck(decision.code, stop)
    }

    // ----- a gate's workspace -----

    /// The gates of the round archived before the run is `pr-open`: `Some` is the step the
    /// pass ends with instead, `NotReady` while an "unreachable" answer is waited out and
    /// stuck for a workspace that can never be archived.
    fn sweep_for_pr_open(&self) -> Result<Option<GateStep>, RunError> {
        let (_, log) = self.fresh()?;
        for (kind, req) in log.all_reqs().filter(|(_, req)| !req.archived) {
            match self.archive_gate(kind, req, Mode::PrOpen)? {
                Archive::Done => {}
                Archive::Waiting => return Ok(Some(GateStep::NotReady)),
                Archive::Refused(error) => {
                    return Ok(Some(self.archive_stuck(
                        StuckCode::GateArchiveFailed,
                        "a gate workspace could not be archived",
                        &error,
                    )?));
                }
            }
        }
        Ok(None)
    }

    // ----- the pass -----

    /// The pass over `events`, the ledger `advance` read, read again once a left round ends.
    fn pass(&self, events: &[RunEvent], slots: &mut Slots) -> Result<GateStep, RunError> {
        let log = Log::read(events);
        let (seen, log) = if self.end_left_rounds(&log)? {
            self.fresh()?
        } else {
            (read_progress(events), log)
        };
        if seen.stuck.is_some() || seen.stuck_stop.is_some() {
            return self.resume_stuck(&seen);
        }
        if seen.stop_requested && seen.state == Some(State::Building) {
            return self.stuck(StuckCode::StopRequested, Stop::new(STOPPED_BY_HAND));
        }
        match seen.state {
            Some(State::PrOpen) => {
                // A pass that finished everything, its left rounds ended, decides from the ledger
                // it holds and reads nothing more: a `pr-open` run is passed over on every pass.
                if cleaned_up(&log) {
                    return Ok(GateStep::Passed { pr: self.pr });
                }
                if !self.end_session(false)? {
                    return Ok(GateStep::NotReady);
                }
                if let Some(step) = self.sweep_for_pr_open()? {
                    return Ok(step);
                }
                if let Some(step) = self.archive_build()? {
                    return Ok(step);
                }
                return Ok(GateStep::Passed { pr: self.pr });
            }
            Some(State::Building) => {}
            _ => return Ok(GateStep::NotReady),
        }
        self.slot_once_heard(&log, slots)?;
        let pass = seen
            .pass
            .clone()
            .filter(|pass| !log.moved.contains(&pass.attempt));
        let state = self.ctx.view.session_state(self.session);
        let shown = self.ctx.view.session_turn(self.session);
        let turn = shown.map(|t| t.turn);
        if let Some(owed) = seen.owed_send() {
            let Some(state) = state else {
                return self.stuck(StuckCode::SessionGone, Stop::new(SESSION_GONE));
            };
            if state.is_ended() {
                return self.owed_send_to_ended(owed.attempt, owed.run_ordinal, Anchor::Failing);
            }
            if self.builder_out_of_reach(&seen, state)? {
                return self.owed_after_a_send(owed.attempt, None, Anchor::Failing);
            }
            if !can_take_a_message(state) || turn.is_none() {
                return Ok(GateStep::NotReady);
            }
            let kind = log
                .failing
                .get(&owed.attempt)
                .and_then(|kind| Kind::of(kind))
                .ok_or_else(|| {
                    RunError::Invalid(format!("attempt {} has no failure on record", owed.attempt))
                })?;
            return self.send_back(owed.attempt, kind, turn);
        }
        match pass {
            Some(pass) if self.rereads(&log, &pass) => {
                self.reread_after_review(&seen, &log, &pass, state, turn)
            }
            Some(pass) => self.after_pass(&seen, &log, &pass, state, turn),
            None => {
                let Some(state) = state else {
                    return self.stuck(StuckCode::SessionGone, Stop::new(SESSION_GONE));
                };
                let (seen, log) = if seen
                    .sent_back_attempts
                    .iter()
                    .any(|&attempt| Self::session_open(&log, attempt))
                {
                    for &attempt in &seen.sent_back_attempts {
                        if let Some(step) = self.drop_session(attempt, &log)? {
                            return Ok(step);
                        }
                    }
                    self.fresh()?
                } else {
                    (seen, log)
                };
                if busy(state, &seen, shown) || turn.is_none() || !seen.pr_reported {
                    if busy(state, &seen, shown) {
                        super::building::end_waits(
                            self.ctx,
                            self.run,
                            &seen,
                            CauseStep::Gate,
                            causes::SESSION_AT_WORK,
                        )?;
                    }
                    return Ok(GateStep::NotReady);
                }
                if let Some(step) = self.after_ruling(&seen, &log, slots)? {
                    return Ok(step);
                }
                self.attempt(&seen, &log, slots, turn)
            }
        }
    }

    fn slot_once_heard(&self, log: &Log, slots: &mut Slots) -> Result<(), RunError> {
        let Some(since) = waits_to_hear_since(&self.ctx.ledger.read(self.run)?) else {
            return Ok(());
        };
        let Some((kind, req)) = log.in_flight().last() else {
            return Ok(());
        };
        let unheard = |(_, req): (ReqKind, &Req)| {
            req.target()
                .is_ok_and(|target| self.ctx.not_heard(target).is_some())
        };
        if log.in_flight().any(unheard) {
            return Ok(());
        }
        if slots.gates_free == 0 {
            let need = match kind {
                ReqKind::Gate => placing::Need::Gate,
                ReqKind::Review => self.session_need(),
            };
            self.slot_wait.set(Some((req.attempt, need, since)));
            return Ok(());
        }
        slots.gates_free -= 1;
        super::building::write_machine_wait_over(
            self.ctx,
            self.run,
            &self.cause(causes::GATE_HEARS_AGAIN),
        )
    }

    fn keep_waiting(&self, before: &[RunEvent]) -> Result<(), RunError> {
        if !super::building::waits_for_a_machine(before) {
            return Ok(());
        }
        let events = self.ctx.ledger.read(self.run)?;
        let ended = events.iter().skip(before.len()).any(|event| {
            step_text(event).is_some_and(|text| Step::parse(&text) == Step::MachineWaitOver)
        });
        let seen = read_progress(&events);
        let building =
            !seen.finished && seen.state == Some(State::Building) && seen.stuck_stop.is_none();
        if ended
            || !building
            || !gate_waits_to_hear(&events)
            || super::building::waits_for_a_machine(&events)
        {
            return Ok(());
        }
        super::building::write_machine_wait(
            self.ctx,
            self.run,
            &self.cause(causes::GATE_WAITS_TO_HEAR),
        )
    }

    // ----- placing and reading a gate -----

    /// No pass is recorded: the gate in flight is read, a verdict settled, or a gate placed.
    fn attempt(
        &self,
        seen: &Seen,
        log: &Log,
        slots: &mut Slots,
        turn: Option<u64>,
    ) -> Result<GateStep, RunError> {
        let closed = |attempt: u32| Self::closed(seen, log, attempt);
        match log.gates.reqs.last() {
            Some(req) if !req.session && !req.cnr && req.ended.is_none() && req.held() => {
                return self.read_gate(req.clone(), slots, false);
            }
            Some(req) if req.cut_short(log) => {
                return self.could_not_run(log, req.attempt, req.k, GATE_CUT_OFF);
            }
            Some(req)
                if !req.session && !req.cnr && req.ended.is_some() && !closed(req.attempt) =>
            {
                return self.settle(req.clone(), turn, slots);
            }
            _ => {}
        }
        if let Some(setup) = log.local_pass().filter(|setup| !closed(setup.attempt)) {
            return self.settle(setup.clone(), turn, slots);
        }
        if let Some(wait) = log.ci_wait().filter(|wait| !closed(wait.attempt)) {
            if self.gates_in_ci() {
                return self.wait_ci(seen, log, &wait.clone(), None, turn, slots);
            }
            if let Some(step) = self.resume_session_stuck(log, wait.attempt)? {
                return Ok(step);
            }
            if let Some(step) = self.drop_reviews_for(wait.attempt, log)? {
                return Ok(step);
            }
            let (_, log) = self.fresh()?;
            if let Some(step) = self.drop_session(wait.attempt, &log)? {
                return Ok(step);
            }
        }
        let (latest, attempt) = Self::next_attempt(seen, log);
        if let Some(step) = self.wait_out_could_not_run(ReqKind::Gate, log, attempt)? {
            return Ok(step);
        }
        let pull = self.ctx.tracker()?.pull_request(self.ctx.repo(), self.pr)?;
        if let Some(step) = self.unbound(seen, pull.as_ref())? {
            return Ok(step);
        }
        let pull = pull.ok_or_else(gone)?;
        if !pull.open {
            return self.pr_ended(seen, &pull);
        }
        if self.ctx.config.review_gate && self.has_no_criteria()? {
            return self.no_criteria();
        }
        if log.tally(attempt).gate_retries > self.retries() {
            return self.stuck(StuckCode::HeadKeptMoving, Stop::new(HEAD_KEPT_MOVING));
        }
        let head = pull.head_sha.to_lowercase();
        if !is_commit_id(&head) {
            return Err(RunError::Invalid(
                "the pull request's head is not a commit id".into(),
            ));
        }
        if self.ctx.config.gate.is_empty() {
            return Err(RunError::Invalid(
                "the project config names no gate command".into(),
            ));
        }
        if latest > 0
            && attempt == latest + 1
            && self.done_again(seen, log, latest, &head)
            && self.tip_is(&pull, &head)?
            && !self.checks_cleared(log, latest, &head)?
        {
            let spend = log
                .tally(attempt)
                .spend(gate_spend::Event::DoneAgain, &self.ctx.config.limits);
            if let Some(stuck) = spend.stuck {
                return self.stuck(stuck.into(), Stop::new(DONE_AGAIN));
            }
        }
        // GitHub already says the head conflicts: the attempt failed, with no gate or slot.
        if pull.mergeable == Mergeable::Conflicting {
            return self.conflicted(attempt, pull, turn);
        }
        if pull.mergeable == Mergeable::Mergeable {
            self.conflict_gone(log, attempt)?;
        }
        // With `gate_in_ci`, a default-branch pull request outside `.github/` is gated in CI.
        match self.choose(&pull)? {
            Choice::Local => {}
            Choice::Again => return Ok(GateStep::NotReady),
            Choice::Ci(again) => return self.begin_ci(attempt, again, turn, slots),
        }
        if slots.gates_free == 0 {
            self.queue(log, attempt, placing::Need::Gate, false, Floor::Any)?;
            return Ok(GateStep::Queued);
        }
        let base_sha = self
            .ctx
            .tracker()?
            .branch_tip(self.ctx.repo(), self.base(seen))?
            .to_lowercase();
        let k = log.max_k + 1;
        // A run claimed at a host gates there, in a workspace of the host's own: no fleet machine
        // is asked.
        let hosted = seen
            .machine
            .as_deref()
            .and_then(|machine| machine.parse::<Target>().ok())
            .filter(|target| matches!(target, Target::Host(_)));
        let target = match hosted.map_or_else(
            || self.place_on(placing::Need::Gate, k),
            |host| Ok(Ok(host)),
        )? {
            Ok(target) => target,
            Err(refused) => {
                if refused.waits() {
                    return self.waiting_for_room(log, attempt, placing::Need::Gate, &refused);
                }
                let reason = format!(
                    "no machine can take the gate: {}",
                    refused.reasons.join("; ")
                );
                return self.could_not_run(log, attempt, k, &reason);
            }
        };
        slots.gates_free -= 1;
        self.write(
            &Step::GateRequested {
                attempt,
                k,
                head: head.to_string(),
                base: base_sha.to_string(),
                target: target.to_string(),
            },
            "gate-requested",
            Some(attempt),
        )?;
        let req = Req {
            attempt,
            k,
            sha: head,
            base: base_sha,
            machine: target.to_string(),
            ..Req::default()
        };
        self.read_gate(req, slots, true)
    }

    fn closed(seen: &Seen, log: &Log, attempt: u32) -> bool {
        seen.sent_back_attempts.contains(&attempt)
            || seen.passed_attempts.contains(&attempt)
            || log.moved.contains(&attempt)
                && !(log.free_moves.contains(&attempt) && Self::session_open(log, attempt))
    }

    fn next_attempt(seen: &Seen, log: &Log) -> (u32, u32) {
        let latest = log
            .max_attempt
            .max(seen.command_attempts.last().copied().unwrap_or(0))
            .max(seen.sent_back_attempts.last().copied().unwrap_or(0));
        let attempt = if latest == 0 {
            1
        } else if Self::closed(seen, log, latest) {
            latest + 1
        } else {
            latest
        };
        (latest, attempt)
    }

    fn after_ruling(
        &self,
        seen: &Seen,
        log: &Log,
        slots: &mut Slots,
    ) -> Result<Option<GateStep>, RunError> {
        if let Some(ruled) = &log.ruled_gate {
            if log.passed.contains_key(&ruled.attempt) || Self::closed(seen, log, ruled.attempt) {
                return Ok(None);
            }
            let moved = log.moved.contains(&ruled.attempt);
            if !moved && let Some((_, n)) = log.passed_root(ruled.from) {
                self.write(
                    &Step::GatePassed {
                        sha: ruled.head.clone(),
                        n,
                    },
                    "gate-passed",
                    Some(ruled.attempt),
                )?;
                return Ok(Some(GateStep::Running));
            }
            if (moved || self.gates_in_ci())
                && !log.ci.iter().any(|(wait, _)| wait.attempt == ruled.attempt)
                && log.setup_req(ruled.attempt).is_none()
                && let Some(prev) = log.ci_of(ruled.from)
            {
                if let Some(step) =
                    self.left_before_ci(seen, log, ruled.attempt, &ruled.head, &prev.base)?
                {
                    return Ok(Some(step));
                }
                self.rerun_cancelled_ci(&ruled.head)?;
                let (generation, now) = self.reading()?;
                self.write(
                    &Step::CiWaiting {
                        attempt: ruled.attempt,
                        head: ruled.head.clone(),
                        generation,
                        ms: now,
                        base: prev.base.clone(),
                    },
                    "ci-waiting",
                    Some(ruled.attempt),
                )?;
                return Ok(Some(GateStep::Running));
            }
            return Ok(None);
        }
        let Some(ruling) = log.ruled_wrong else {
            return Ok(None);
        };
        let Some(&from) = seen.sent_back_attempts.last() else {
            return Ok(None);
        };
        let (head, passed_n, ci_base) = match log.passed_root(from) {
            Some((head, n)) => (head, Some(n), None),
            None if self.gates_in_ci()
                && log.failing.get(&from).and_then(|kind| Kind::of(kind)) == Some(Kind::Review) =>
            {
                let Some(wait) = log.ci_of(from) else {
                    return Ok(None);
                };
                let Some(req) = log
                    .session_req(from)
                    .filter(|req| req.receipt == Some(true))
                else {
                    return Ok(None);
                };
                (req.sha.to_lowercase(), None, Some(wait.base.clone()))
            }
            None => return Ok(None),
        };
        if log.ruling_heads.get(&ruling) != Some(&head) {
            return Ok(None);
        }
        let (latest, attempt) = Self::next_attempt(seen, log);
        let retrying = latest == from + 1
            && log
                .lane(ReqKind::Review)
                .active_cnr()
                .is_some_and(|cnr| cnr.attempt == latest);
        if attempt != from + 1 || (latest != from && !retrying) {
            return Ok(None);
        }
        let pull = self.ctx.tracker()?.pull_request(self.ctx.repo(), self.pr)?;
        if pull.is_none_or(|pull| {
            !pull.open
                || pull.head_sha.to_lowercase() != head
                || ci_base.as_ref().is_some_and(|base| pull.base_ref != *base)
        }) {
            return Ok(None);
        }
        if let Some(step) = self.wait_out_could_not_run(ReqKind::Review, log, attempt)? {
            return Ok(Some(step));
        }
        if slots.gates_free == 0 {
            self.queue(log, attempt, self.session_need(), false, Floor::Any)?;
            return Ok(Some(GateStep::Queued));
        }
        let k = log.max_k + 1;
        if let Some(reason) = self.reviewer_not_ready() {
            return self
                .could_not_run_as(ReqKind::Review, log, attempt, k, &reason, None)
                .map(Some);
        }
        let target = match self.place_on(self.session_need(), k)? {
            Ok(target) => target,
            Err(refused) if refused.waits() => {
                return self
                    .waiting_for_room(log, attempt, self.session_need(), &refused)
                    .map(Some);
            }
            Err(refused) => {
                let reason = format!(
                    "no machine can take the gate: {}",
                    refused.reasons.join("; ")
                );
                return self
                    .could_not_run_as(ReqKind::Review, log, attempt, k, &reason, None)
                    .map(Some);
            }
        };
        slots.gates_free -= 1;
        self.mark_reviewer(log, attempt, k)?;
        self.write(
            &Step::RulingGateRequested {
                attempt,
                k,
                head: head.clone(),
                target: target.to_string(),
                from,
            },
            "ruling-gate-requested",
            Some(attempt),
        )?;
        match (passed_n, ci_base) {
            (Some(n), _) => {
                self.write(
                    &Step::GatePassed { sha: head, n },
                    "gate-passed",
                    Some(attempt),
                )?;
            }
            (None, Some(base)) => {
                self.rerun_cancelled_ci(&head)?;
                let (generation, now) = self.reading()?;
                self.write(
                    &Step::CiWaiting {
                        attempt,
                        head,
                        generation,
                        ms: now,
                        base,
                    },
                    "ci-waiting",
                    Some(attempt),
                )?;
            }
            (None, None) => {}
        }
        Ok(Some(GateStep::Running))
    }

    fn has_no_criteria(&self) -> Result<bool, RunError> {
        Ok(self.attempt_criteria()?.is_empty())
    }

    pub(super) fn attempt_criteria(&self) -> Result<Vec<String>, RunError> {
        Ok(receipt::criteria(&self.attempt_issue_body()?))
    }

    fn attempt_issue_body(&self) -> Result<String, RunError> {
        if let Some(body) = self.issue_body.get() {
            return Ok(body.clone());
        }
        let issue = match &self.read {
            Some(issue) => issue.clone(),
            None => issue_detail(self.ctx, self.issue)?,
        };
        let mut body = issue.read().body.clone();
        if receipt::criteria(&body).is_empty() {
            body = issue.live(self.ctx)?.body;
        }
        Ok(self.issue_body.get_or_init(|| body).clone())
    }

    fn no_criteria(&self) -> Result<GateStep, RunError> {
        let (seen, _) = self.fresh()?;
        if !seen.questions_posted {
            let cause = self.cause(causes::NO_ACCEPTANCE_CRITERIA);
            post_once(
                self.ctx,
                self.run,
                self.issue,
                |above| Step::QuestionsCommenting {
                    above: Some(above.to_string()),
                },
                seen.questions_commenting,
                NO_CRITERIA,
                &cause,
            )?;
            self.ctx.record(
                self.run,
                Event::QuestionsPosted {
                    questions: NO_CRITERIA.into(),
                },
                &cause,
            )?;
        }
        let (seen, _) = self.fresh()?;
        let mut at = self.at(&seen);
        finish_posted_questions(self.ctx, self.run, &mut at)?;
        Ok(GateStep::NeedsInfo)
    }

    // ----- an attempt gated in CI -----

    /// Whether the project gates in CI: `gate_in_ci` with required checks to gate on.
    fn gates_in_ci(&self) -> bool {
        self.ctx.config.gate_in_ci && !self.ctx.config.required_checks.is_empty()
    }

    /// The pull request was merged or closed before a pass: the run ends, with no pass.
    fn pr_ended(&self, seen: &Seen, pull: &PullRequest) -> Result<GateStep, RunError> {
        self.end_session(true)?;
        self.archive_all()?;
        let at = self.at(&without_session(seen));
        end_run(self.ctx, &at, &self.url, Some(pull), CauseStep::Gate)?;
        Ok(GateStep::Ended)
    }

    fn conflict_holds(
        &self,
        log: &Log,
        attempt: u32,
        pull: &PullRequest,
    ) -> Result<bool, RunError> {
        if log.conflict_stands(attempt, pull) {
            return Ok(true);
        }
        self.conflict_gone(log, attempt)?;
        Ok(false)
    }

    fn conflict_gone(&self, log: &Log, attempt: u32) -> Result<(), RunError> {
        if log.conflict_recorded(attempt) && self.fresh()?.1.conflict_recorded(attempt) {
            self.record(
                Event::GateCommand {
                    attempt,
                    command: MERGE_COMMAND.into(),
                    exit_code: 0,
                    duration_ms: 0,
                },
                "gate-merge-conflict-gone",
                attempt,
            )?;
        }
        Ok(())
    }

    /// GitHub says the head conflicts with its base: attempt `attempt` failed with the conflict,
    /// recorded once as the `merge` line, and goes back with the conflict message.
    fn conflicted(
        &self,
        attempt: u32,
        pull: PullRequest,
        turn: Option<u64>,
    ) -> Result<GateStep, RunError> {
        let (_, log) = self.fresh()?;
        if !log.conflict_recorded(attempt) {
            self.record(
                Event::GateCommand {
                    attempt,
                    command: MERGE_COMMAND.into(),
                    exit_code: 1,
                    duration_ms: 0,
                },
                "gate-merge-conflict",
                attempt,
            )?;
        }
        let owed = log.owed_before_a_conflict(attempt);
        if owed.is_none()
            && !log.failing.contains_key(&attempt)
            && let Some(step) = self.settle_open_verdict(&log, attempt, &pull.head_sha, turn)?
        {
            return Ok(step);
        }
        let kind = owed.unwrap_or(Kind::Conflict);
        if kind == Kind::Review {
            if let Some(step) = self.drop_session(attempt, &log)? {
                return Ok(step);
            }
            return self.send_back(attempt, kind, turn);
        }
        self.fail_attempt(attempt, kind, Some(pull), turn)
    }

    /// Where the attempt on `pull`, the pull request as this pass first read it, is gated.
    /// Without `gate_in_ci`, and for a base that is not the default branch, locally. Otherwise
    /// the changed files are read, every page, then the pull request again: a head or a base
    /// that moved between the reads is [`Choice::Again`]. A path that is `.github` or under it,
    /// before or after a rename, or a list GitHub may have cut short, is gated locally; anything
    /// else in CI. A read that fails is an error, and nothing is recorded for a local choice, so
    /// each pass that places the attempt chooses again.
    fn choose(&self, pull: &PullRequest) -> Result<Choice, RunError> {
        if !self.gates_in_ci() {
            return Ok(Choice::Local);
        }
        let base = &pull.base_ref;
        // A base the step could not record in one word is never one CI can stand for.
        if base.is_empty() || base.contains(char::is_whitespace) {
            return Ok(Choice::Local);
        }
        let tracker = self.ctx.tracker()?;
        let repo = self.ctx.repo();
        if *base != tracker.default_branch(repo)? {
            return Ok(Choice::Local);
        }
        let files = tracker.pull_request_files(repo, self.pr)?;
        let Some(again) = tracker.pull_request(repo, self.pr)? else {
            return Ok(Choice::Again);
        };
        if again.head_sha.to_lowercase() != pull.head_sha.to_lowercase() || again.base_ref != *base
        {
            return Ok(Choice::Again);
        }
        // Only `.github/` is guarded (ci-gate.md C2, C3): tests and build scripts can be
        // edited under either gate, since a local gate runs the pull request's own copies too.
        let guarded = |path: &str| path == ".github" || path.starts_with(".github/");
        let touches_ci = files.files.iter().any(|file| {
            guarded(&file.filename) || file.previous_filename.as_deref().is_some_and(guarded)
        });
        Ok(if touches_ci || !files.complete {
            Choice::Local
        } else {
            Choice::Ci(again)
        })
    }

    /// A gate that could not run: recorded, and waited out, or the run is stuck.
    fn could_not_run(
        &self,
        log: &Log,
        attempt: u32,
        k: u32,
        reason: &str,
    ) -> Result<GateStep, RunError> {
        self.could_not_run_left(log, attempt, k, reason, None)
    }

    /// [`Self::could_not_run`], with the gate recorded left for `left` right after the
    /// `gate-could-not-run` step: a pass cut between the two leaves a gate that could not run,
    /// which is archived or left before another is placed, and never one left that a later
    /// pass would read as in flight.
    fn could_not_run_left(
        &self,
        log: &Log,
        attempt: u32,
        k: u32,
        reason: &str,
        left: Option<&str>,
    ) -> Result<GateStep, RunError> {
        self.could_not_run_as(log.kind_of(k), log, attempt, k, reason, left)
    }

    fn wait_out_could_not_run(
        &self,
        kind: ReqKind,
        log: &Log,
        attempt: u32,
    ) -> Result<Option<GateStep>, RunError> {
        let held = |req: &&Req| req.cnr && req.held();
        let lane = log.lane(kind);
        let cnr = match kind {
            ReqKind::Gate => lane.active_cnr(),
            ReqKind::Review => lane.active_cnr().filter(|cnr| cnr.attempt == attempt),
        };
        let backoff = cnr.as_ref().map(|cnr| gate::backoff(cnr.failures));
        let spent = cnr.as_ref().is_some_and(|cnr| exhausted(cnr.failures));
        for req in lane.reqs.iter().filter(held) {
            if spent && kept_when_stuck(kind, req) {
                continue;
            }
            self.archive_gate(kind, req, Mode::Place)?;
        }
        let waited = lane.waited;
        // A gate that could not run waits its passes out.
        if let Some(cnr) = cnr {
            match backoff.flatten() {
                None if kind == ReqKind::Review => {
                    return self
                        .review_stuck(review::Stuck::CouldNotRun, Some(&cnr.reason), None)
                        .map(Some);
                }
                None => {
                    return self
                        .stuck(
                            StuckCode::GateCouldNotRun,
                            self.could_not_run_stop(log, attempt, &cnr.reason)?,
                        )
                        .map(Some);
                }
                Some(wait) if waited < wait => {
                    let failures = cnr.failures.to_string();
                    let (step, label) = match kind {
                        ReqKind::Gate => (Step::GateWaiting { failures }, "gate-waiting"),
                        ReqKind::Review => (Step::ReviewWaiting { failures }, "review-waiting"),
                    };
                    self.write(&step, label, Some(attempt))?;
                    return Ok(Some(GateStep::BackingOff {
                        passes_left: wait - waited - 1,
                    }));
                }
                Some(_) => {}
            }
        }
        // A gate that could not run and has no workspace shown to archive may have made one:
        // nothing is placed until it is archived or recorded left.
        let (_, now) = self.fresh()?;
        Ok(now
            .lane(kind)
            .reqs
            .iter()
            .filter(held)
            .map(|req| UNSEEN_PASSES.saturating_sub(req.unseen + 1))
            .max()
            .map(|passes_left| GateStep::BackingOff { passes_left }))
    }

    fn record_end(
        &self,
        req: &Req,
        log: &Log,
        dir: &str,
        code: i32,
        read: impl FnOnce() -> Result<String, RunError>,
    ) -> Result<String, RunError> {
        let tail = match log.tail_of(req.k) {
            Some(tail) => tail.clone(),
            None => {
                let tail = cut_output(&read()?).to_owned();
                self.record(
                    Event::GateCleanupFailed {
                        dir: dir.to_owned(),
                        error: tail.clone(),
                    },
                    "gate-output",
                    req.attempt,
                )?;
                tail
            }
        };
        self.write(
            &Step::GateEnded { k: req.k, code },
            "gate-ended",
            Some(req.attempt),
        )?;
        Ok(tail)
    }

    fn could_not_run_as(
        &self,
        kind: ReqKind,
        log: &Log,
        attempt: u32,
        k: u32,
        reason: &str,
        left: Option<&str>,
    ) -> Result<GateStep, RunError> {
        let reason = reason.replace('\n', " ");
        let failures = log.could_not_run_count(kind, attempt).saturating_add(1);
        let wait = gate::backoff(failures);
        let shown = wait.map_or("-".to_owned(), |wait| wait.to_string());
        let (step, label) = match kind {
            ReqKind::Gate => (
                Step::GateCouldNotRun {
                    attempt,
                    k,
                    failures,
                    wait: shown,
                    reason: reason.clone(),
                },
                "gate-could-not-run",
            ),
            ReqKind::Review => (
                Step::ReviewCouldNotRun {
                    attempt,
                    k,
                    failures,
                    wait: shown,
                    reason: reason.clone(),
                },
                "review-could-not-run",
            ),
        };
        self.write(&step, label, Some(attempt))?;
        if let Some(why) = left {
            self.write(
                &Step::GateLeft {
                    k,
                    workspace: "-".into(),
                    why: why.to_owned(),
                },
                "gate-left",
                None,
            )?;
        }
        match wait {
            Some(passes_left) => Ok(GateStep::BackingOff { passes_left }),
            None if kind == ReqKind::Review => {
                self.review_stuck(review::Stuck::CouldNotRun, Some(&reason), None)
            }
            None => self.stuck(
                StuckCode::GateCouldNotRun,
                self.could_not_run_stop(log, attempt, &reason)?,
            ),
        }
    }

    /// The gate `req` placed: asked for if it was not, then its terminal read. A gate at a host
    /// that was not placed in this pass held no gate slot while it waited, so it takes one from
    /// `slots` when it is made, or waits for one.
    fn read_gate(
        &self,
        req: Req,
        slots: &mut Slots,
        placed_now: bool,
    ) -> Result<GateStep, RunError> {
        let ctx = self.ctx;
        let target = req.target()?;
        let name = gate::name(self.run, req.k);
        let found = ctx
            .view
            .workspace_named(ctx.project.id, &name)
            .map(|record| (record.body.id, record.body.setup, record.owner));
        let (gate_workspace, setup, owner) = match found {
            Some((id, setup, owner)) => {
                if req.created.is_none() {
                    self.created(&req, id)?;
                }
                (id, setup, owner)
            }
            None if req.created.is_none() => {
                let request = gate::request(ctx.config, ctx.project.id, &req.sha, self.run, req.k);
                // The session reported its pull request: its workspace is put at rest, so the
                // gate has room. A create asked again rests it again, which is safe.
                let (seen, _) = self.fresh()?;
                // A gate at a host that is not made holds no gate slot (P2c, V9): one placed in
                // this pass gives back the slot its placement took.
                let host = matches!(target, Target::Host(_));
                let leaves_the_queue = || {
                    if !seen.gate_queue_holds {
                        return Ok(());
                    }
                    let cause = self.cause(causes::GATE_QUEUE_LEFT);
                    super::building::write_machine_wait_over(ctx, self.run, &cause)
                };
                let waits = |slots: &mut Slots, reason: String| {
                    leaves_the_queue()?;
                    if host && placed_now {
                        slots.gates_free += 1;
                    }
                    Ok(GateStep::Waiting { reason })
                };
                if let Some(workspace) = self.build_workspace(&seen)? {
                    match ctx.rest(workspace) {
                        Ok(()) => {}
                        // A host's pause that has not finished: the gate is made on a pass
                        // that has seen it finish, and nothing is spent meanwhile.
                        Err(RunError::Worker(WorkerError::Unreachable(reason))) => {
                            return waits(slots, reason);
                        }
                        Err(error) => {
                            leaves_the_queue()?;
                            return Err(error);
                        }
                    }
                }
                // A host with no room for the gate's machine keeps the gate where it is, and
                // keeps the wait as the run's.
                if host {
                    if let Err(reason) = ctx
                        .host()?
                        .map_or(Ok(()), |host| host.gate_room(self.run, req.k))
                    {
                        return waits(slots, reason);
                    }
                    if !placed_now {
                        if slots.gates_free == 0 {
                            let (_, now) = self.fresh()?;
                            self.queue(&now, req.attempt, placing::Need::Gate, false, Floor::Any)?;
                            return Ok(GateStep::Waiting {
                                reason: NO_GATE_SLOT.into(),
                            });
                        }
                        slots.gates_free -= 1;
                        leaves_the_queue()?;
                    }
                }
                return match self.create_gate(&req, target, request)? {
                    Ok(id) => {
                        self.created(&req, id)?;
                        Ok(GateStep::Running)
                    }
                    Err(step) => Ok(step),
                };
            }
            None => {
                let gone = gate::could_not_run(None, ctx.view.unreachable_for(target), None);
                return self.unseen(&req, target, gone);
            }
        };
        let terminal = setup.and_then(|terminal| {
            ctx.view
                .terminal(terminal)
                .map(|(state, code)| (terminal, state, code))
        });
        let gone = gate::could_not_run(
            None,
            ctx.view.unreachable_for(Target::Machine(owner)),
            terminal.map(|(_, state, code)| (state, code)),
        );
        // A host's gate that ended with no exit code says why in its tail (the step that could
        // not be done), which the record keeps instead of the fixed words; a fleet gate's is the
        // pull request's own output and is not read here.
        let gone = match (&gone, terminal, target) {
            (Some(_), Some((id, TerminalState::Exited, None)), Target::Host(_)) => ctx
                .tail(id)
                .ok()
                .map(|tail| text::for_comment(tail.trim()))
                .filter(|tail| !tail.is_empty())
                .or(gone),
            _ => gone,
        };
        if gone.is_some() {
            return self.running_or_gone(&req, gone);
        }
        if terminal.is_none() {
            return self.unseen(&req, Target::Machine(owner), None);
        }
        let Some((terminal, TerminalState::Exited, Some(code))) = terminal else {
            ctx.advance(gate_workspace)?;
            return Ok(GateStep::Running);
        };
        // The output first, then the verdict: the verdict is what settles the gate, and the
        // output is read from the worker once.
        let (_, before) = self.fresh()?;
        self.record_end(&req, &before, &name, code, || ctx.tail(terminal))?;
        let (_, log) = self.fresh()?;
        let Some(ended) = log
            .all_reqs()
            .find(|(_, r)| r.k == req.k)
            .map(|(_, r)| r.clone())
        else {
            return Err(RunError::Invalid(
                "the gate's verdict is not on record".into(),
            ));
        };
        let turn = ctx.view.session_turn(self.session).map(|t| t.turn);
        self.settle(ended, turn, slots)
    }

    /// A created gate whose workspace or setup terminal the fleet does not show. A machine
    /// that is gone is `gone`'s; one that is online is given `UNSEEN_PASSES` passes for the
    /// record to arrive, and then the gate could not run.
    fn unseen(
        &self,
        req: &Req,
        target: Target,
        gone: Option<String>,
    ) -> Result<GateStep, RunError> {
        let view = &self.ctx.view;
        let unheard = matches!(target, Target::Host(_))
            && !view.online(target)
            && view.unreachable_for(target).is_zero();
        if gone.is_some() || req.created.is_none() || !view.online(target) && !unheard {
            return self.running_or_gone(req, gone);
        }
        self.write(
            &Step::GateUnseen { k: req.k },
            "gate-unseen",
            Some(req.attempt),
        )?;
        if req.unseen + 1 < UNSEEN_PASSES {
            return Ok(GateStep::Running);
        }
        let (_, log) = self.fresh()?;
        self.could_not_run(
            &log,
            req.attempt,
            req.k,
            "the gate's workspace is not in the fleet",
        )
    }

    fn running_or_gone(&self, req: &Req, gone: Option<String>) -> Result<GateStep, RunError> {
        match gone {
            None => Ok(GateStep::Running),
            Some(reason) => {
                let (_, log) = self.fresh()?;
                self.could_not_run(&log, req.attempt, req.k, &reason)
            }
        }
    }

    fn create_gate(
        &self,
        req: &Req,
        target: Target,
        request: CreateWorkspace,
    ) -> Result<Result<WorkspaceId, GateStep>, RunError> {
        match self.ctx.create(target, request) {
            Ok(id) => Ok(Ok(id)),
            Err(RunError::Worker(error)) => self.create_refused(req, &error).map(Err),
            Err(error) => Err(error),
        }
    }

    fn create_refused(&self, req: &Req, error: &WorkerError) -> Result<GateStep, RunError> {
        let reason = gate::could_not_run(Some(error), Duration::ZERO, None)
            .unwrap_or_else(|| error.to_string());
        let (_, log) = self.fresh()?;
        // A refusal made nothing (P1 answers a workspace it made with its id):
        // nothing waits to be found, so the gate is left at once.
        let refused = matches!(error, WorkerError::Failed(_));
        self.could_not_run_left(
            &log,
            req.attempt,
            req.k,
            &reason,
            refused.then_some(LEFT_CREATE_REFUSED),
        )
    }

    fn session_workspace(
        &self,
        req: &Req,
        target: Target,
    ) -> Result<Result<WorkspaceId, WorkerError>, RunError> {
        let ctx = self.ctx;
        let name = gate::name(self.run, req.k);
        let found = ctx
            .view
            .workspace_named(ctx.project.id, &name)
            .map(|record| record.body.id);
        let id = match found {
            Some(id) => id,
            None => {
                let request = ctx.project.read_only_workspace(
                    ctx.view,
                    target,
                    name,
                    &req.sha,
                    self.run.to_string(),
                );
                match ctx.create(target, request) {
                    Ok(id) => id,
                    Err(RunError::Worker(error)) => return Ok(Err(error)),
                    Err(error) => return Err(error),
                }
            }
        };
        self.write(
            &Step::GateCreated {
                k: req.k,
                workspace: id.0.to_string(),
            },
            "gate-created",
            Some(req.attempt),
        )?;
        Ok(Ok(id))
    }

    fn created(&self, req: &Req, id: WorkspaceId) -> Result<(), RunError> {
        self.write(
            &Step::GateCreated {
                k: req.k,
                workspace: id.0.to_string(),
            },
            "gate-created",
            Some(req.attempt),
        )?;
        self.record(
            Event::GateCheckout {
                attempt: req.attempt,
                dir: gate::name(self.run, req.k),
                sha: req.sha.clone(),
                base_sha: req.base.clone(),
            },
            "gate-checkout",
            req.attempt,
        )
    }

    // ----- a verdict on record -----

    /// The gate `req` has a verdict: its workspace archived, its commands recorded, and the
    /// verdict acted on.
    fn settle(&self, req: Req, turn: Option<u64>, slots: &mut Slots) -> Result<GateStep, RunError> {
        let Some((code, tail)) = req.ended.clone() else {
            return Err(RunError::Invalid("the gate has no verdict".into()));
        };
        let (_, held) = self.fresh()?;
        if let Some(step) = self.resume_session_stuck(&held, req.attempt)? {
            return Ok(step);
        }
        if let Some(reason) = self.out_of_memory(code, &tail)? {
            return self.could_not_run(&held, req.attempt, req.k, &reason);
        }
        // The verdict waits for the gate's workspace to be archived or left.
        if self.archive_gate(ReqKind::Gate, &req, Mode::Place)? == Archive::Waiting {
            return Ok(GateStep::NotReady);
        }
        let (result, commands) = self.read_tail(code, &tail)?;
        let failing = match &result {
            GateResult::Failed { command, .. } => {
                command.clone().unwrap_or_else(|| commands.join(" && "))
            }
            _ => String::new(),
        };
        let (seen, log) = self.fresh()?;
        let attempt = req.attempt;
        // The lines of this gate that are not yet on record: a pass cut part way is completed,
        // and the line of an earlier conflict is not this gate's.
        let written = log
            .lines
            .iter()
            .filter(|(line_attempt, _, _)| *line_attempt == attempt)
            .count();
        let sessions_since = log.session_req(attempt).is_some();
        if code == 0 && !sessions_since {
            for command in commands.iter().skip(written) {
                self.record(
                    Event::GateCommand {
                        attempt,
                        command: command.clone(),
                        exit_code: 0,
                        duration_ms: 0,
                    },
                    "gate-command",
                    attempt,
                )?;
            }
        } else if code != 0 && written == 0 {
            self.record(
                Event::GateCommand {
                    attempt,
                    command: failing.clone(),
                    exit_code: code,
                    duration_ms: 0,
                },
                "gate-command",
                attempt,
            )?;
        }
        if !log.finished.contains(&attempt) {
            self.record(
                Event::GateFinished {
                    attempt,
                    total_ms: 0,
                },
                "gate-finished",
                attempt,
            )?;
        }
        // What the pull request is now decides what the verdict means.
        let pull = self.ctx.tracker()?.pull_request(self.ctx.repo(), self.pr)?;
        if let Some(step) = self.unbound(&seen, pull.as_ref())? {
            return Ok(step);
        }
        let pull = pull.ok_or_else(gone)?;
        let head = pull.head_sha.to_lowercase();
        if log.moved.contains(&attempt) {
            return self.after_moved(attempt, log.move_kind(attempt));
        }
        let session_gated = self.ctx.config.review_gate || sessions_since;
        if !pull.open {
            if code == 0 && pull.merged && head == req.sha && !session_gated {
                self.record_pass(&req, &commands)?;
                let (seen, _) = self.fresh()?;
                let pass = seen
                    .pass
                    .ok_or_else(|| RunError::Invalid("the pass is not on record".into()))?;
                // The run is ended here only when the pass is finished in this pass. One that
                // waits on an archive or a session's end is finished by the next pass from the
                // pass on record, which leaves the run in `pr-open` for the feedback step to end
                // as merged (the runner's two steps).
                let finished = self.finish_pass(&pass, false)?;
                if !matches!(finished, GateStep::Passed { .. }) {
                    return Ok(finished);
                }
                let (seen, _) = self.fresh()?;
                let mut at = self.at(&seen);
                at.worktree = None;
                end_run(self.ctx, &at, &self.url, Some(&pull), CauseStep::Gate)?;
                return Ok(GateStep::Ended);
            }
            if pull.merged && head != req.sha {
                self.moved(attempt, &head, &log, Move::Spent)?;
                return Ok(GateStep::NotReady);
            }
            let mut at = self.at(&seen);
            at.worktree = None;
            self.end_session(true)?;
            self.archive_all()?;
            end_run(self.ctx, &at, &self.url, Some(&pull), CauseStep::Gate)?;
            return Ok(GateStep::Ended);
        }
        if head != req.sha {
            return self.head_moved(attempt, &pull, &log, Move::Spent);
        }
        if code == 0 && session_gated {
            return self.wait_local(&req, &commands, &pull, turn, slots);
        }
        if code == 0 {
            return self.pass_gated(&req, &commands, &pull, turn);
        }
        self.fail_attempt(attempt, Kind::Command, Some(pull), turn)
    }

    fn pass_gated(
        &self,
        req: &Req,
        commands: &[String],
        pull: &PullRequest,
        turn: Option<u64>,
    ) -> Result<GateStep, RunError> {
        let (seen, _) = self.fresh()?;
        if !pull.is_draft && !seen.ready_outside {
            self.record(
                Event::PrReadyOutside {
                    pr: self.pr,
                    by: None,
                },
                "pr-ready-outside",
                req.attempt,
            )?;
        }
        self.record_pass(req, commands)?;
        let (seen, log) = self.fresh()?;
        let pass = seen
            .pass
            .clone()
            .ok_or_else(|| RunError::Invalid("the pass is not on record".into()))?;
        let state = self.ctx.view.session_state(self.session);
        self.after_pass(&seen, &log, &pass, state, turn)
    }

    fn record_pass(&self, req: &Req, commands: &[String]) -> Result<(), RunError> {
        let (seen, _) = self.fresh()?;
        if seen.passed_attempts.contains(&req.attempt) {
            return Ok(());
        }
        self.write(
            &Step::GatePassed {
                sha: req.sha.clone(),
                n: u32::try_from(commands.len()).unwrap_or(u32::MAX),
            },
            "gate-passed",
            Some(req.attempt),
        )
    }

    fn moved(&self, attempt: u32, head: &str, log: &Log, kind: Move) -> Result<(), RunError> {
        if log.moved.contains(&attempt) {
            return Ok(());
        }
        let head = head.to_string();
        match kind {
            Move::Free => self.write(
                &Step::GateMovedWhilePending { attempt, head },
                "gate-moved-while-pending",
                Some(attempt),
            ),
            Move::Spent => self.write(
                &Step::GateHeadMoved { attempt, head },
                "gate-head-moved",
                Some(attempt),
            ),
        }
    }

    fn mark_reviewer(&self, log: &Log, attempt: u32, k: u32) -> Result<(), RunError> {
        let council = self.council();
        if !council
            && self.ctx.config.review_gate
            && self.shared.review_gate.built_in
            && !log.placed_built_in.contains(&k)
        {
            self.write(
                &Step::GateSessionBuiltIn { k },
                "gate-session-built-in",
                Some(attempt),
            )?;
        }
        if log.is_for_the_council(k) == council {
            return Ok(());
        }
        self.write(
            &Step::GateSessionReviewer { k, council },
            "gate-session-reviewer",
            Some(attempt),
        )
    }

    fn after_moved(&self, attempt: u32, kind: Move) -> Result<GateStep, RunError> {
        let (_, log) = self.fresh()?;
        let event = if log.is_a_lone_conflict(attempt) {
            gate_spend::Event::LoneConflict
        } else {
            kind.event()
        };
        let spend = log.tally(attempt).spend(event, &self.ctx.config.limits);
        if spend.stuck.is_some() {
            return self.stuck(StuckCode::HeadKeptMoving, Stop::new(HEAD_KEPT_MOVING));
        }
        Ok(GateStep::NotReady)
    }

    /// The pull request is not the run's own, or is gone: the stuck step, or `None`.
    fn unbound(
        &self,
        seen: &Seen,
        pull: Option<&PullRequest>,
    ) -> Result<Option<GateStep>, RunError> {
        let Some(unbound) = binding::check(pull, self.pr, self.base(seen), seen) else {
            return Ok(None);
        };
        Ok(Some(self.stuck(StuckCode::PrNotBound, unbound.stop())?))
    }

    // ----- a failed attempt -----

    fn back_to_draft(&self, pull: &PullRequest) -> Result<Option<GateStep>, RunError> {
        let cause = self.cause("pr-set-draft");
        match redraft(self.ctx, self.run, self.pr, pull, &cause)? {
            Redrafted::Kept => Ok(None),
            Redrafted::Closed(now) => {
                self.archive_all()?;
                let (seen, _) = self.fresh()?;
                let mut at = self.at(&seen);
                at.worktree = None;
                self.end_session(true)?;
                end_run(self.ctx, &at, &self.url, Some(&now), CauseStep::Gate)?;
                Ok(Some(GateStep::Ended))
            }
            Redrafted::Refused(unbound) => {
                Ok(Some(self.stuck(StuckCode::PrNotBound, unbound.stop())?))
            }
        }
    }

    // ----- a pass on record -----

    /// The pass is recorded: the required checks are waited for, except on a local attempt gated
    /// through its gate session with `review_gate` on, then the pull request is made ready.
    fn after_pass(
        &self,
        seen: &Seen,
        log: &Log,
        pass: &PassRecord,
        state: Option<SessionState>,
        turn: Option<u64>,
    ) -> Result<GateStep, RunError> {
        if let Some(step) = self.resume_session_stuck(log, pass.attempt)? {
            return Ok(step);
        }
        // A pass gated in CI is read as it was decided, by the Actions runs alone, and finished
        // on a recorded read: with the required checks since dropped from the config, the
        // checks its own lines name are read.
        let ci = log.is_ci(pass.attempt);
        let required = match &self.ctx.config.required_checks {
            names if names.is_empty() && ci => &log.ci_passed_checks(pass.attempt),
            names => names,
        };
        let local_session = self.ctx.config.review_gate
            && !ci
            && log.session_req(pass.attempt).is_some()
            && log.carried(pass.attempt, &pass.sha).is_none();
        let wanted = !required.is_empty()
            && !local_session
            && seen.checks_passed.as_deref() != Some(&pass.sha);
        let pull = self.ctx.tracker()?.pull_request(self.ctx.repo(), self.pr)?;
        // The binding is not looked at again after a recorded pass, as in the runner (gating.ts,
        // `gate`); only a moved head is gated again (the spec's one departure here).
        let Some(pull) = pull.filter(|pull| pull.open) else {
            return self.finish_pass(pass, false);
        };
        // Nothing is finished on a head that was not gated, whoever marked the pull request
        // ready: it goes back to draft, the move is recorded and the new head is gated.
        let head = pull.head_sha.to_lowercase();
        if head != pass.sha {
            if let Some(step) = self.drop_reviews(pass, log)? {
                return Ok(step);
            }
            return self.head_moved(pass.attempt, &pull, log, Move::Spent);
        }
        if !checks_decided(seen, |sha, _| sha == pass.sha)
            && !log.ready_marked.contains(&pass.attempt)
            && self.conflict_holds(log, pass.attempt, &pull)?
        {
            return self.conflicted(pass.attempt, pull, turn);
        }
        if !wanted {
            return self.reviewed_or_finished(pass, turn);
        }
        let attempt = pass.attempt;
        // A failed check of a pass gated in CI is also its failing line, as in its wait.
        let lines_of = |failed: Vec<String>| if ci { failed } else { Vec::new() };
        // A decision on record stands.
        if let Some(failed) = seen
            .checks_failed
            .as_ref()
            .filter(|failed| failed.sha == pass.sha)
        {
            let names = failed
                .failed
                .iter()
                .map(|check| check.name.clone())
                .collect();
            return self.checks_failed(attempt, pull, state, turn, None, &lines_of(names));
        }
        if let Some(timed) = seen
            .checks_timed_out
            .as_ref()
            .filter(|timed| timed.sha == pass.sha)
        {
            return self.checks_ran_out(timed.missing);
        }
        let checks = self.read_checks(ci, &pass.sha, required)?;
        let read = checks_read(&pass.sha, &checks, ci);
        match checks_say(&checks) {
            ChecksSay::Failed => {
                // On a pass gated in CI, as in its wait, a push that landed after the pull
                // request was read wins over the old head's cancelled runs.
                if let Some(wait) = log.ci_of(attempt)
                    && let Some(step) = self.ci_reread(seen, log, &self.checks_budget(log), wait)?
                {
                    return Ok(step);
                }
                let lines = lines_of(failed_names(&checks));
                self.checks_failed(attempt, pull, state, turn, Some(read), &lines)
            }
            ChecksSay::Passed => {
                self.record(read, "required-checks-read", attempt)?;
                self.reviewed_or_finished(pass, turn)
            }
            ChecksSay::Waiting => {
                self.checks_pending(&self.checks_budget(log), attempt, &checks, read)
            }
        }
    }

    fn done_again(&self, seen: &Seen, log: &Log, prev: u32, head: &str) -> bool {
        if !self.ctx.config.review_gate || !seen.sent_back_attempts.contains(&prev) {
            return false;
        }
        let Some(kind) = log.failing.get(&prev).and_then(|kind| Kind::of(kind)) else {
            return false;
        };
        let session = log.session_req(prev);
        let setup = log.setup_req(prev).filter(|_| !log.is_ci(prev));
        let evidence = match kind {
            Kind::Receipt | Kind::Review => session,
            Kind::Checks => session.or(setup),
            Kind::Command => setup,
            Kind::Conflict => None,
        };
        evidence.is_some_and(|req| req.sha.eq_ignore_ascii_case(head))
    }

    fn checks_cleared(&self, log: &Log, prev: u32, head: &str) -> Result<bool, RunError> {
        let required = &self.ctx.config.required_checks;
        if required.is_empty()
            || log.failing.get(&prev).and_then(|kind| Kind::of(kind)) != Some(Kind::Checks)
        {
            return Ok(false);
        }
        let checks = self.read_checks(log.is_ci(prev), head, required)?;
        Ok(checks_say(&checks) != ChecksSay::Failed)
    }

    fn tip_is(&self, pull: &PullRequest, head: &str) -> Result<bool, RunError> {
        let tip = self
            .ctx
            .tracker()?
            .branch_tip(self.ctx.repo(), &pull.head_ref)?;
        Ok(tip.eq_ignore_ascii_case(head))
    }

    fn rereads(&self, log: &Log, pass: &PassRecord) -> bool {
        self.ctx.config.review_gate
            && log.is_ci(pass.attempt)
            && !log
                .ruled_from
                .get(&pass.attempt)
                .is_some_and(|&from| log.passed_root(from).is_some())
            && log.session_req(pass.attempt).is_some()
            && self.review_passed(log, pass.attempt, &pass.sha)
            && !log.reread.contains(&pass.attempt)
            && !log.ready_marked.contains(&pass.attempt)
    }

    /// A required check of attempt `attempt` failed: it goes back to the session once it can take
    /// it, or to `resume::gate_failure_owed` if it ended. `read`, when this pass made it, goes
    /// first. `ci_failed` names the failed checks of an attempt gated in CI, whose failing lines
    /// (and `gate_finished` if none) are written next (`ci_lines`); empty for a local gate's pass.
    fn checks_failed(
        &self,
        attempt: u32,
        pull: PullRequest,
        state: Option<SessionState>,
        turn: Option<u64>,
        read: Option<Event>,
        ci_failed: &[String],
    ) -> Result<GateStep, RunError> {
        let Some(state) = state else {
            return self.stuck(StuckCode::SessionGone, Stop::new(SESSION_GONE));
        };
        let (seen, held) = self.fresh()?;
        let waiting_for_builder = !state.is_ended()
            && !self.builder_out_of_reach(&seen, state)?
            && (!can_take_a_message(state) || turn.is_none());
        if waiting_for_builder && !self.ctx.config.review_gate {
            return Ok(GateStep::NotReady);
        }
        if let Some(read) = read {
            self.record(read, "required-checks-failed", attempt)?;
        }
        if waiting_for_builder {
            return Ok(GateStep::NotReady);
        }
        if let Some(step) = self.drop_reviews_for(attempt, &held)? {
            return Ok(step);
        }
        let (_, held) = self.fresh()?;
        if let Some(step) = self.drop_session(attempt, &held)? {
            return Ok(step);
        }
        if !ci_failed.is_empty() {
            let lines: Vec<(String, i32)> =
                ci_failed.iter().map(|name| (name.clone(), 1)).collect();
            self.ci_lines(attempt, &lines)?;
        }
        self.fail_attempt(attempt, Kind::Checks, Some(pull), turn)
    }

    /// The rest of a passing gate, in this order: every gate workspace archived or left, the
    /// pull request marked ready, then the build session ended (never before the ready mark,
    /// so a pass undone before it still has a session to go back to), the results posted, the
    /// label moved, and the build workspace archived or left. A pull request that is no
    /// longer open gets nothing marked or posted. `Passed` once all of it is done; otherwise
    /// the step the pass ends with, and the next pass carries on.
    fn finish_pass(&self, pass: &PassRecord, still_open: bool) -> Result<GateStep, RunError> {
        if let Some(step) = self.sweep_for_pr_open()? {
            return Ok(step);
        }
        let (seen, log) = self.fresh()?;
        let (_, actions) = transition(State::Building, &LifecycleEvent::PrReady { pr: self.pr })?;
        let cause = self.cause("gate-passed").attempt(pass.attempt);
        // The ready mark first: until it holds, the pass can still be undone, and the session
        // it would have to go back to must be alive. A pull request that is no longer open
        // gets nothing marked or posted, and one marked ready by this pass is not marked
        // again by a pass that carries the finish on (a person's draft since then stands).
        if still_open && !log.ready_marked.contains(&pass.attempt) {
            let mut at = self.at(&seen);
            let mark = [Action::MarkPrReady { pr: self.pr }];
            apply_actions(
                self.ctx,
                self.issue,
                &mut at,
                &mark,
                &cause,
                &ActionPayload::default(),
            )?;
            self.write(
                &Step::GateReadyMarked {
                    attempt: pass.attempt,
                },
                "gate-ready-marked",
                Some(pass.attempt),
            )?;
        }
        if !self.end_session(false)? {
            return Ok(GateStep::NotReady);
        }
        let (seen, _) = self.fresh()?;
        let mut at = self.at(&seen);
        let rest: Vec<Action> = actions
            .into_iter()
            .filter(|action| match action {
                Action::MarkPrReady { .. } => false,
                Action::PostGateResults { .. } => still_open,
                _ => true,
            })
            .collect();
        let results = commands_ran(pass);
        let comment = if log.is_ci(pass.attempt) {
            // The read that decided the pass, as it was recorded: the same after a restart.
            let read = (seen.checks_passed.as_deref() == Some(pass.sha.as_str()))
                .then(|| seen.checks_passed_read.clone())
                .filter(|checks| !checks.is_empty());
            match read {
                Some(checks) => gate::ci_results_comment(&checks, pass.attempt, &pass.sha),
                None if still_open => {
                    return Err(RunError::Invalid(
                        "the read that decided the pass gated in CI is not on record".into(),
                    ));
                }
                // Posted on no pull request: nothing is said of checks not on record.
                None => String::new(),
            }
        } else {
            gate::gate_results_comment(&results, pass.attempt, &pass.sha, &pass.base_sha)
        };
        let comment = match log.passed_review(pass.attempt, &pass.sha) {
            Some(saved) => format!(
                "{comment}\n\n{}",
                gate::review_line(saved.round, &saved.score, &saved.comment)
            ),
            None => match log.carried(pass.attempt, &pass.sha) {
                Some(carried) => format!(
                    "{comment}\n\n{}",
                    gate::carried_line(&carried.reviewed, &carried.head)
                ),
                None => comment,
            },
        };
        let needs = log
            .passing_receipt(pass.attempt, &pass.sha)
            .map(|req| messages::needs_person_section(&pass.sha, &req.needs_person))
            .unwrap_or_default();
        let comment = format!("{comment}{needs}");
        apply_actions(
            self.ctx,
            self.issue,
            &mut at,
            &rest,
            &cause,
            &ActionPayload {
                comment: Some(comment),
                ..ActionPayload::default()
            },
        )?;
        if let Some(step) = self.archive_build()? {
            return Ok(step);
        }
        Ok(GateStep::Passed { pr: self.pr })
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub(in crate::factory::runs) mod tests;
