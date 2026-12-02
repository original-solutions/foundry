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
//!    (`slots.gates_free`, which this pass takes: two runs in one pass do not both take the
//!    last). With none free it is [`GateStep::Queued`] and nothing is written or asked. A
//!    pull request GitHub says conflicts with its base is a failed attempt at once, sent back
//!    with the conflict message and taking no slot. Otherwise the pass reads the pull
//!    request's head and the base branch's tip, picks a machine with `placing::place_gate` (a
//!    run claimed at a host gates at that host, and no machine is asked),
//!    and writes `gate-requested <attempt> <k> <head> <base-tip> <machine>` (the commit gated,
//!    recorded before the create) and then asks for the workspace
//!    `gate::request` builds from the config the context carries (the default branch's, never
//!    the worktree's). The answer is recorded as `gate-created <k> <workspace>` with a
//!    `gate_checkout` event (the time a gate runs is not the run's, `Seen::worked_ms`). A
//!    workspace the view already shows under the gate's name is not asked for again.
//! 5. **Read.** On later passes the gate's setup terminal is read from the fleet view
//!    (`Workspace::setup`, then `FleetView::terminal`). While it runs the pass is
//!    [`GateStep::Running`]. A gate that `gate::could_not_run` (the create failed, no
//!    machine qualifies, the machine unreachable for `MACHINE_GONE_AFTER`, a terminal that
//!    exited with no code) is not a failure: its slot is freed and it is tried again after
//!    `gate::backoff` passes (1, 2, 4, 8), the fifth failure being stuck. It records
//!    `gate-could-not-run <attempt> <k> <failures> <wait> <reason>`, and each pass of the wait
//!    records `gate-waiting <failures>` and is [`GateStep::BackingOff`]. It never spends
//!    `gate_retries`, and the attempt keeps its number. A gate that could not run and whose
//!    workspace exists on a machine that is not gone is archived by force before another is
//!    placed; a gone machine's (unreachable for `MACHINE_GONE_AFTER`) is left to
//!    `resume::orphans`, and its slot is free all the same. A gate created whose workspace or
//!    setup terminal the fleet does not show while its machine is online is given
//!    `UNSEEN_PASSES` passes (`gate-unseen <k>`) for the record to arrive, and then could
//!    not run. A terminal that exited is read once: the worker's tail is cut to its last
//!    64 KB and kept in the `error` of a `gate_cleanup_failed` event whose `dir` is the gate's
//!    workspace name (the one event with a text field of its own, which the ledger cuts and
//!    hides on its own, so nothing done to the tail can reach the verdict), then
//!    `gate-ended <k> <exit code>` records the verdict, a short step. Then the gate's workspace
//!    is archived by force by one rule (`archive_gate`): only `archive` is called, never a
//!    create (which would start the pull request's commands). `gate-archiving <k>`, the call,
//!    then `gate-archived <k>`, written only after a call answered Ok or P1's "is not a live
//!    workspace of this machine", never from what the view shows or does not. A recorded id
//!    is always archived by call; with none (a create that failed or got no answer may have
//!    made one) every live workspace the view shows under the gate's name is, and with none
//!    shown the gate waits the unseen grace (blocking the next gate: nothing is placed until
//!    it is archived or left), then is recorded `gate-left <k> <id or -> <why>` (fixed words)
//!    for `resume::orphans` or a person. On an exit path (stuck, stop, abandon, end) a refused
//!    or unreachable archive is recorded left at once and the run goes on, as the runner notes
//!    a leftover checkout it cannot remove; while placing gates, after `ARCHIVE_TRIES`
//!    refusals. Before `pr-open` it departs from the runner, because the issue's acceptance
//!    criterion (no workspace of the run is left) requires it: every gate on a machine that
//!    is not gone, one recorded left included, is archived first, a refusal is asked again
//!    next pass and the run does not move, and after `ARCHIVE_TRIES` refusals the run is
//!    stuck ("a gate workspace could not be archived"). A gate of a gone machine is recorded
//!    left and holds nothing; the spec has that machine archive it when heard from again. A
//!    sweep of `gate-left` workspaces on an online machine belongs to tasks 28 and 30 (a
//!    follow-up), the spec keeping a stuck run's workspaces for a person anyway.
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
//!    `gate-head-moved <attempt> <head>`, whichever the verdict, and the next pass gates the
//!    new head as the next attempt; a pull request merged or closed meanwhile ends the run
//!    first (a merge of the gated head records the pass before it ends). The attempt number
//!    is one more than the run's highest, and a gate's number `k` is one more than any
//!    earlier `gate-requested` of the whole run, so a gate's name is never reused. A round
//!    starts at the run's first gate and again at each return to `building` after `pr-open`
//!    (the same rule resets what this module reads of its own steps); `gate_retries` is one
//!    counter per round: the round's n-th attempt has spent `n - 1`, and an attempt past
//!    `gate_retries + 1` is not placed, whether the gate before it failed or the head moved.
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
//!      in the comment and the output in the ledger only. Back to draft follows `building`'s rule
//!      (no answer from GitHub is asked again, a refusal is stuck, a merge meanwhile ends the run).
//!    - **Pass.** `gate_command` lines then `gate-passed <head> <count>` (cause `attempt`),
//!      recorded before anything is marked ready. With `required_checks`, the checks on that commit
//!      are read (`checks_read`): all passed finishes; one failed is sent back at once as a gate
//!      failure (`messages::check_failed`, key `gate-failure <attempt> <turn>`), or resumed with it
//!      if the session ended (**Fail**), stuck when no retry is left; pending or missing is
//!      [`GateStep::ChecksPending`] until `limits.checks_minutes` have passed since the wait began,
//!      then stuck (`checks-timed-out`, the read recorded first). A head that moved while the
//!      checks were waited for is gated again, like any moved head, instead of stuck. A recorded
//!      pass is finished only on the head it gated, with no exception: on every path the open pull
//!      request's head is compared with the gated commit first, and a head that moved is put back
//!      to draft when it is out of draft (by `building`'s rule), recorded, and gated again,
//!      spending a retry (stuck when none is left). So nothing ungated is marked ready, nor is
//!      anything left ready on a head that was not gated.
//! 7. **Finish a pass.** The pull request is marked ready first. Only then is the build
//!    session ended (`end_sessions`, recorded as `build-session-ended`), so a session is never
//!    ended while the pass can still be undone; a failure that must go back to a session
//!    already recorded ended in the round is stuck (`session-ended`) and not sent. The end of
//!    the session follows the build workspace's rule of 5: on a gone build machine, or after
//!    `progress::UNREACHABLE_FOR` of "unreachable" answers on the sleep-counting clock
//!    (`build-session-waiting <generation> <ms>`), it is recorded `build-session-left <why>`
//!    with no end, and on an exit path (stuck, stop, an ended run) an "unreachable" answer is
//!    recorded left at once. Then the
//!    results are posted once, the label moves to `pr-open` and the status comment is
//!    written (`apply_actions` of `pr-ready`, so `state_changed` is last); then the build
//!    workspace is archived by force (`build-archiving`, the call, `build-archived`), after
//!    the label, because a branch already on `origin` is all that is left to keep and an
//!    archive before it would leave a `building` run with no workspace if a write failed. The
//!    pass is [`GateStep::Passed`] once all of it is done, the build workspace archived or
//!    left (see 5); a pass cut short, failing or waiting finishes it on the next call, which
//!    asks for no end of sessions, ready, comment or label again (`gate-ready-marked
//!    <attempt>` notes the ready mark). A pull request merged on the gated head while the gate
//!    ran has its pass recorded and finished and the run ended in that pass; when the finish
//!    is cut short or waits, the next pass finishes the recorded pass and leaves the run in
//!    `pr-open`, and ending it as merged is the feedback step's (task 28), as for any merge
//!    after a recorded pass: the runner's two steps. A `pr-open`
//!    run whose pass is finished is answered from the ledger `advance` read, with nothing more
//!    read or asked.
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
//! gated (`choose`): a base that is not the default branch is gated locally; otherwise the
//! changed files are read, every page, then the pull request again, and a head or base that
//! moved between the two reads records nothing (`NotReady`, the next pass chooses again). A path
//! that is `.github` or under it, before or after a rename, or a list of `MAX_LISTED_FILES` or
//! more, is gated locally, exactly as without the key. Anything else records
//! `ci-waiting <attempt> <head> <generation> <ms> <base>` (`progress::CI_WAITING`, which holds
//! the time worked as a gate's checkout does), places no workspace and takes no slot. Each pass
//! while it waits (`wait_ci`) reads the pull request and the Actions-only checks on the
//! recorded head (`Tracker::actions_checks`) and takes the first that holds: merged or closed
//! ends the run with no pass; a head or base that moved is `gate-head-moved` and the next attempt
//! is chosen again (a base off the run's goes through the binding check first), before any
//! check is read, so the old head's cancelled runs spend no retry; a decision on record stands;
//! GitHub's conflict fails the attempt with the conflict message; a failed check is sent back as
//! a check failure; pending or missing waits up to `checks_minutes` from the wait's start, on
//! the clock the checks wait uses (a takeover restarts it with a `checks-waiting` step), then is
//! stuck (`checks-timed-out`); all passed records the attempt's `gate_command` lines (one per
//! check, `required check <name>`, exit code 0, and 1 for a failed one on a failure) and its
//! `gate_finished`, so the attempt counts as any other, then `gate-passed`, then the read with
//! each check's result and link, and finishes the pass as step 7 does, the results comment
//! (`gate::ci_results_comment`) built from that recorded read. A read that fails in the wait
//! decides nothing and is the pass's error until `checks_minutes` have passed, then the run is
//! stuck naming what could not be read. A pass gated in CI that a later pass finds on record is
//! read by the Actions runs alone, as it was decided, on the checks its own lines name when the
//! config no longer lists any, and a check it finds failed is also written as a failing line.
//!
//! The placement settings (`SharedSettings`) are a parameter: `RunContext` holds none, and
//! `placing::place_gate` needs them.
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
//! - A head that moved is gated again and spends a retry (spec); the runner's gate left it for
//!   the next call under the same attempt, and its checks wait made it stuck
//!   (`checks-head-moved`). [`HEAD_KEPT_MOVING`] is the stop when none is left.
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
//!   flight (recorded first).
//! - A turn number stands where the runner's run ordinal did, as in `building`: a failure is
//!   sent under the prompt count the turn raised (the shared `send_once` key and count).
//! - The pull request is bound by its branch and base here with the same words `building`
//!   uses for its binding (`the session reported PR #12 but ...`); `building`'s own check is
//!   private, so this module repeats it.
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
//! Copied from `building.rs`, whose own are private and which this issue may not edit, so a
//! change to one is to be made in both until they are made `pub(super)` there or move into
//! `runs/mod.rs` (a follow-up): `check_binding` with its `Unbound`, `reported_but` and the
//! words of `does_not_exist`; and the back-to-draft rule, which `back_to_draft` repeats
//! around `RunContext::mark_pr_draft`. Whether `gh` got no answer from GitHub is not copied:
//! `github::gh` gives such a failure the kind `OtherKind::NoAnswer`, which both read.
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

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;
use std::time::Duration;

use foundry_proto::factory::{RunEvent, RunId, SessionTurn};
use foundry_proto::ids::{MachineId, SessionId, WorkspaceId};
use foundry_proto::settings::SharedSettings;
use foundry_proto::state::{SessionState, TerminalState};
use serde_json::Value;

use super::progress::{
    CHECKS_TIMED_OUT, CI_WAITING, CiWaiting, GATE_PASSED, GATE_REQUESTED, GATE_SENDING, PassRecord,
    Seen, UNREACHABLE_FOR, parse_ci_waiting, read_progress, resume_interrupted, step_text,
};
use super::resume::{self, ResumeStep};
use super::{
    ActionPayload, Closing, Ending, Progress, RunContext, RunError, SendPayload, Stop, StuckEnd,
    StuckStop, abandon, apply_actions, closed_issue, end_own_merge, end_run, go_stuck_after,
    progress_from, recorded_reason, session_id, workspace_id,
};
use crate::factory::config;
use crate::factory::gate::{self, CommandResult, GateResult};
use crate::factory::github::{
    CheckState, CheckStatus, Mergeable, OtherKind, PullRequest, TrackerError,
};
use crate::factory::ledger::cut_output;
use crate::factory::ledger::events::{Cause, CauseStep, CheckRead, Event, names};
use crate::factory::lifecycle::{Action, Event as LifecycleEvent, State, transition};
use crate::factory::messages::{
    self, BODY_LIMIT, CommandFailure, FailedCheck, GateFailure, Message, SESSION_GONE,
    STOPPED_BY_HAND, prepare_output_tail, prepare_session_text,
};
use crate::factory::placing::{self, Slots};
use crate::factory::text::{self, is_commit_id, sanitize};
use crate::factory::worker::{Target, WorkerError, fleet_machine};
use crate::sessions::factory::BODY_PATH;

/// The step written once the worker has answered the create: `gate-created <k> <workspace id>`.
pub const GATE_CREATED: &str = "gate-created ";
/// The step that records a gate's verdict: `gate-ended <k> <exit code>`. The setup terminal's
/// tail is kept before it, in the `error` of a `gate_cleanup_failed` event whose `dir` is the
/// gate's workspace name: a field the ledger cuts on its own, so no cut or hiding can reach
/// the verdict.
pub const GATE_ENDED: &str = "gate-ended ";
/// The step written before a failed attempt is sent back: `gate-failing <attempt> <kind>`.
pub const GATE_FAILING: &str = "gate-failing ";
/// The step written when a gate's archive is first answered "unreachable" under a lease
/// generation: `gate-archive-waiting <k> <generation> <ms>`, `ms` read on the sleep-counting
/// clock.
pub const GATE_ARCHIVE_WAITING: &str = "gate-archive-waiting ";
/// The step of a forced archive that failed other than as unreachable: `gate-archive-failed <k>`.
pub const GATE_ARCHIVE_FAILED: &str = "gate-archive-failed ";
/// How many such failures make a gate workspace one that can never be archived.
pub const ARCHIVE_TRIES: u32 = 3;
/// The step that records a gate workspace as left, to be found by `resume::orphans` or a
/// person: `gate-left <k> <workspace id or -> <why>`, the why being fixed words.
pub const GATE_LEFT: &str = "gate-left ";
/// The step of a pass that found a created gate's workspace or setup terminal missing from
/// the fleet while its machine is online: `gate-unseen <k>`.
pub const GATE_UNSEEN: &str = "gate-unseen ";
/// How many such passes in all, the one that records it included, make a created gate one
/// that could not run.
pub const UNSEEN_PASSES: u32 = 6;
/// The step that starts the wait for the required checks, on the sleep-counting clock:
/// `checks-waiting <lease generation> <clock reading in ms>`.
pub const CHECKS_WAITING: &str = "checks-waiting ";
/// The step written before the gate workspace is archived: `gate-archiving <k>`.
pub const GATE_ARCHIVING: &str = "gate-archiving ";
/// The step written after it was: `gate-archived <k>`.
pub const GATE_ARCHIVED: &str = "gate-archived ";
/// The step of a gate that could not run:
/// `gate-could-not-run <attempt> <k> <failures> <wait> <reason>`, `wait` the passes to wait.
pub const GATE_COULD_NOT_RUN: &str = "gate-could-not-run ";
/// The step of a pass spent waiting after such a failure: `gate-waiting <failures>`.
pub const GATE_WAITING: &str = "gate-waiting ";
/// The step of a gate whose pull request head moved: `gate-head-moved <attempt> <head now>`.
pub const GATE_HEAD_MOVED: &str = "gate-head-moved ";
/// The step written once the pull request was marked ready at the pass:
/// `gate-ready-marked <attempt>`. Written after the call, which is safe to repeat, so that a
/// pass that waits after it does not mark the pull request ready again.
pub const GATE_READY_MARKED: &str = "gate-ready-marked ";
/// The step written once the build session is ended at the pass.
pub const BUILD_SESSION_ENDED: &str = "build-session-ended";
/// The step written when the end of the build session is first answered "unreachable" under
/// a lease generation: `build-session-waiting <generation> <ms>`, `ms` read on the
/// sleep-counting clock.
pub const BUILD_SESSION_WAITING: &str = "build-session-waiting ";
/// The step of a build session whose end was given up on because its machine is gone or did
/// not answer: `build-session-left <why>`, in fixed words.
pub const BUILD_SESSION_LEFT: &str = "build-session-left ";
/// The step written before the build workspace is archived at the pass.
pub const BUILD_ARCHIVING: &str = "build-archiving";
/// The step written once it was.
pub const BUILD_ARCHIVED: &str = "build-archived";
/// The step written for each refusal of the build workspace's archive that is not "unreachable".
pub const BUILD_ARCHIVE_FAILED: &str = "build-archive-failed";
/// The step written when the build workspace's archive is first answered "unreachable" under a
/// lease generation: `build-archive-waiting <generation> <ms>`, `ms` read on the
/// sleep-counting clock.
pub const BUILD_ARCHIVE_WAITING: &str = "build-archive-waiting ";
/// The step of a build workspace given up on because its machine is gone:
/// `build-left <why>`, in fixed words.
pub const BUILD_LEFT: &str = "build-left ";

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
    /// The gate's workspace waits on its host: the build workspace's pause is not done, or the
    /// host has no room for the gate's machine. Nothing was asked of the host's workspaces,
    /// nothing was written, and no retry was spent.
    Waiting {
        reason: String,
    },
}

/// The `merge` command line a conflict is recorded under.
const MERGE_COMMAND: &str = "merge";

/// One pass over `run`, whose session reported its pull request. See the module's words.
pub fn advance(
    ctx: &RunContext<'_>,
    run: &RunId,
    shared: &SharedSettings,
    slots: &mut Slots,
) -> Result<GateStep, RunError> {
    let events = ctx.ledger.read(run)?;
    let seen = read_progress(&events);
    if seen.finished {
        return Ok(GateStep::NotReady);
    }
    let (Some(thread), Some(last)) = (seen.thread_id.clone(), seen.last_pr.clone()) else {
        return Ok(GateStep::NotReady);
    };
    let gate = Gate {
        ctx,
        run,
        shared,
        issue: run.issue(),
        pr: last.pr,
        url: last.url,
        session: session_id(&thread)?,
    };
    // A closed issue is a person's move, or the run's own merged pull request, which ends the
    // run here unless a recorded pass has the gate finish it.
    let (closing, _) = closed_issue(ctx, run, &seen)?;
    match closing {
        Closing::PersonsMove => {
            gate.archive_all()?;
            abandon(ctx, run, &seen, CauseStep::Gate)?;
            return Ok(GateStep::Abandoned);
        }
        Closing::OwnMerge(pull) if seen.pass.is_none() => {
            gate.archive_all()?;
            end_own_merge(ctx, run, &seen, CauseStep::Gate, &pull)?;
            return Ok(GateStep::Ended);
        }
        Closing::OwnMerge(_) | Closing::Open => {}
    }
    gate.pass(&events, slots)
}

/// Whether `events` show a gate in flight, which holds one of the fleet's gate slots: placed
/// (`gate-requested`) and neither archived (`gate-archived`) nor given up on
/// (`gate-could-not-run`) since.
pub fn gate_running(events: &[RunEvent]) -> bool {
    Log::read(events)
        .reqs
        .last()
        .is_some_and(|req| !req.archived && req.left.is_none() && !req.cnr)
}

/// Whether `events` show a gate that holds one of the fleet's gate slots: one in flight
/// ([`gate_running`]) that is made, or that was placed on a machine of the fleet. A gate placed
/// at a host holds none while it waits for room or for its build workspace's pause, before its
/// workspace is made (P2c, V9: a slot is held by a step whose workspace exists): it takes one
/// when it is made.
pub fn gate_holds_slot(events: &[RunEvent]) -> bool {
    Log::read(events).reqs.last().is_some_and(|req| {
        !req.archived
            && req.left.is_none()
            && !req.cnr
            && (req.created.is_some()
                || !matches!(req.machine.parse::<Target>(), Ok(Target::Host(_))))
    })
}

/// Why a gate at a host that waited is not made yet: no gate slot is free for it.
pub const NO_GATE_SLOT: &str = "no gate slot is free, so the gate waits for one";

/// Why a gate in flight on a machine that is not gone could not run when the interruption of
/// its run's session stopped it: the words of its `gate-could-not-run` step.
pub const GATE_CUT_OFF: &str = "the build session was interrupted";

/// The step a stuck path reports for how `go_stuck_after` ended the run: `reason` when it went
/// stuck, and the step of a closed issue's end otherwise.
fn stuck_step(end: StuckEnd, reason: String) -> GateStep {
    match end {
        StuckEnd::Stuck => GateStep::Stuck { reason },
        StuckEnd::Abandoned => GateStep::Abandoned,
        StuckEnd::Ended => GateStep::Ended,
    }
}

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
        | GateStep::Running
        | GateStep::ChecksPending
        | GateStep::Queued
        | GateStep::BackingOff { .. }
        | GateStep::Waiting { .. } => Err(RunError::Invalid(
            "the gate's stuck path did not end the run".into(),
        )),
    }
}

/// The gate in flight when the session of a run whose pull request is reported is interrupted
/// (#367): cut off at work on a machine unreachable for 15 minutes, or resumed and ended while
/// a gate placed for it runs. Nothing reads a gate while the session may be at work, nor while
/// the run is the resume step's after it, so the resume step calls this before it records the
/// interruption, and the gate could not run by the gate's own rules:
///
/// - On a machine gone for `gate::MACHINE_GONE_AFTER`, it could not run in the gate's words for
///   that, and is archived or left before another gate is placed, as any gone machine's gate.
/// - On a machine that is not gone its commands may still run, so its workspace is archived by
///   force first (`archive_gate` while placing gates): the gate holds its slot until it is
///   archived or recorded left, a refusal is an error asked again next pass, and an
///   "unreachable" answer, or a gate the fleet does not show yet (`UNSEEN_PASSES` passes), is
///   [`Interrupted::Waiting`]. Then it could not run with [`GATE_CUT_OFF`].
///
/// The failure to run is counted for its attempt and waited out as the gate's are, and a fifth
/// is the gate's stuck: a pass cut short before that stuck path began takes it again, and once
/// it has begun the run is the gate's to finish (`resume::takes_from_the_gate`). The newest gate
/// with neither a verdict nor a failure to run is the one in flight, archived or left included,
/// so a pass cut short after the archive writes the failure to run in the next pass, and one
/// cut after a failure to run that was not the fifth finds nothing here.
pub fn interrupted(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
) -> Result<Interrupted, RunError> {
    let log = Log::read(events);
    // A fifth failure to run written by a pass cut short before its stuck path began.
    let fifth = log
        .active_cnr()
        .filter(|cnr| gate::backoff(cnr.failures).is_none())
        .cloned();
    let Some(req) = log
        .reqs
        .last()
        .filter(|req| fifth.is_some() || (!req.cnr && req.ended.is_none()))
        .cloned()
    else {
        return Ok(Interrupted::Clear);
    };
    // A lost lease writes nothing: `archive_gate` records its first step before it calls.
    ctx.held()?;
    let Some(gate) = Gate::of_the_ledger(ctx, run, &read_progress(events))? else {
        return Ok(Interrupted::Clear);
    };
    if let Some(cnr) = fifth {
        return stuck_path_end(gate.stuck("gate-could-not-run", could_not_run_stop(&cnr.reason))?);
    }
    let gone = uuid::Uuid::parse_str(&req.machine)
        .ok()
        .map(MachineId)
        .and_then(|machine| {
            gate::could_not_run(
                None,
                ctx.view.unreachable_for(Target::Machine(machine)),
                None,
            )
        });
    if gone.is_none() {
        match gate.archive_gate(&req, Mode::Place)? {
            Archive::Done => {}
            Archive::Waiting | Archive::Refused(_) => return Ok(Interrupted::Waiting),
        }
    }
    let (_, log) = gate.fresh()?;
    // A gate not shown yet is given its passes (`gate-unseen`) and may still be made.
    let held = log
        .reqs
        .iter()
        .find(|r| r.k == req.k)
        .is_some_and(|r| !r.archived && r.left.is_none());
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
    /// The lease generation and sleep-counting clock reading (ms) the archive was first
    /// answered "unreachable" at (`gate-archive-waiting`).
    archive_waiting: Option<(u64, u64)>,
    /// Passes that found the created gate's workspace or terminal missing from the fleet.
    unseen: u32,
}

/// A `gate-could-not-run` step.
#[derive(Clone, Debug)]
struct Cnr {
    attempt: u32,
    failures: u32,
    reason: String,
    /// How many gates had been requested when it was written.
    reqs_at: usize,
}

/// The gate's steps of the round the run is in, read from its events.
#[derive(Default)]
struct Log {
    reqs: Vec<Req>,
    cnrs: Vec<Cnr>,
    /// Passes spent waiting since the newest `gate-could-not-run`.
    waited: u32,
    /// Attempts whose head moved.
    moved: BTreeSet<u32>,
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

fn number(text: Option<&str>) -> Option<u32> {
    text?.parse().ok()
}

/// `<generation> <ms>`: a lease generation and a sleep-counting clock reading, as a waiting
/// step writes them.
fn clock_reading(text: &str) -> Option<(u64, u64)> {
    let (generation, ms) = text.split_once(' ')?;
    Some((generation.parse().ok()?, ms.parse().ok()?))
}

impl Log {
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
            match event.event.as_str() {
                names::STATE_CHANGED => {
                    // A round starts again when the run comes back to building.
                    if event.data["to"] == State::Building.name() {
                        let (attempt, k) = (log.max_attempt, log.max_k);
                        log = Log {
                            run: log.run.take(),
                            base_attempt: attempt,
                            max_attempt: attempt,
                            max_k: k,
                            ..Log::default()
                        };
                    }
                }
                names::GATE_COMMAND | names::GATE_SENT_BACK | "gate_checkout" => {
                    if let Some(attempt) = event.data["attempt"].as_u64() {
                        let attempt = u32::try_from(attempt).unwrap_or(u32::MAX);
                        log.note(attempt, 0);
                        if event.event == names::GATE_COMMAND
                            && let Some(command) = event.data["command"].as_str()
                        {
                            let code = event.data["exit_code"].as_i64().unwrap_or_default();
                            log.lines.push((attempt, command.to_owned(), code));
                        }
                    }
                }
                "gate_cleanup_failed" => {
                    // The gate's output, in a field the ledger cuts on its own, under the
                    // gate's name.
                    if let (Some(dir), Some(error)) =
                        (event.data["dir"].as_str(), event.data["error"].as_str())
                    {
                        log.tails.insert(dir.to_owned(), error.to_owned());
                    }
                }
                "gate_finished" => {
                    if let Some(attempt) = event.data["attempt"].as_u64() {
                        log.finished
                            .insert(u32::try_from(attempt).unwrap_or(u32::MAX));
                    }
                }
                names::STEP_CHANGED => {
                    if let Some(step) = step_text(event) {
                        log.step(step);
                    }
                }
                _ => {}
            }
        }
        let tails: Vec<Option<String>> = log
            .reqs
            .iter()
            .map(|req| log.tail_of(req.k).cloned())
            .collect();
        for (req, tail) in log.reqs.iter_mut().zip(tails) {
            if let Some((_, text)) = &mut req.ended {
                *text = tail.unwrap_or_default();
            }
        }
        log
    }

    /// The output the gate `k` left, found by its workspace's name.
    fn tail_of(&self, k: u32) -> Option<&String> {
        let run = self.run.as_ref()?;
        self.tails.get(&gate::name(run, k))
    }

    fn note(&mut self, attempt: u32, k: u32) {
        self.max_attempt = self.max_attempt.max(attempt);
        self.max_k = self.max_k.max(k);
    }

    fn step(&mut self, step: &str) {
        if let Some(rest) = step.strip_prefix(GATE_REQUESTED) {
            let mut part = rest.split(' ');
            if let (Some(attempt), Some(k), Some(sha), Some(base), Some(machine)) = (
                number(part.next()),
                number(part.next()),
                part.next(),
                part.next(),
                part.next(),
            ) {
                self.note(attempt, k);
                self.lines.clear();
                self.reqs.push(Req {
                    attempt,
                    k,
                    sha: sha.into(),
                    base: base.into(),
                    machine: machine.into(),
                    ..Req::default()
                });
            }
        } else if let Some(rest) = step.strip_prefix(GATE_CREATED) {
            if let Some((k, id)) = rest.split_once(' ')
                && let Some(req) = self.req(number(Some(k)))
            {
                req.created = Some(id.into());
            }
        } else if let Some(rest) = step.strip_prefix(GATE_ENDED) {
            if let Some((k, code)) = rest.split_once(' ')
                && let Ok(code) = code.parse()
                && let Some(req) = self.req(number(Some(k)))
            {
                req.ended = Some((code, String::new()));
            }
        } else if let Some(k) = step.strip_prefix(GATE_ARCHIVING) {
            if let Some(req) = self.req(number(Some(k))) {
                req.archiving = true;
            }
        } else if let Some(k) = step.strip_prefix(GATE_ARCHIVED) {
            if let Some(req) = self.req(number(Some(k))) {
                req.archived = true;
            }
        } else if let Some(rest) = step.strip_prefix(GATE_COULD_NOT_RUN) {
            let mut part = rest.splitn(5, ' ');
            if let (Some(attempt), Some(k), Some(failures), Some(_wait), Some(reason)) = (
                number(part.next()),
                number(part.next()),
                number(part.next()),
                part.next(),
                part.next(),
            ) {
                self.note(attempt, k);
                if let Some(req) = self.req(Some(k)) {
                    req.cnr = true;
                }
                self.waited = 0;
                self.cnrs.push(Cnr {
                    attempt,
                    failures,
                    reason: reason.into(),
                    reqs_at: self.reqs.len(),
                });
            }
        } else if let Some(rest) = step.strip_prefix(GATE_LEFT) {
            let mut part = rest.splitn(3, ' ');
            let k = number(part.next());
            let why = part.nth(1).unwrap_or_default().to_owned();
            if let Some(req) = self.req(k) {
                req.left = Some(why);
            }
        } else if let Some(rest) = step.strip_prefix(GATE_ARCHIVE_WAITING) {
            if let Some((k, since)) = rest.split_once(' ')
                && let Some(req) = self.req(number(Some(k)))
            {
                req.archive_waiting = clock_reading(since);
            }
        } else if let Some(rest) = step.strip_prefix(BUILD_ARCHIVE_WAITING) {
            self.build_waiting = clock_reading(rest);
        } else if step.starts_with(BUILD_LEFT) {
            self.build_left = true;
        } else if let Some(k) = step.strip_prefix(GATE_ARCHIVE_FAILED) {
            if let Some(req) = self.req(number(Some(k))) {
                req.archive_failed += 1;
            }
        } else if let Some(k) = step.strip_prefix(GATE_UNSEEN) {
            if let Some(req) = self.req(number(Some(k))) {
                req.unseen += 1;
            }
        } else if step.starts_with(GATE_WAITING) {
            self.waited += 1;
        } else if let Some(wait) = parse_ci_waiting(step) {
            self.note(wait.attempt, 0);
            // An attempt's lines are its own: a conflict line written before it is not.
            self.lines.clear();
            // The wait for the checks begins with the attempt: a takeover restarts it with a
            // `checks-waiting` step, as the wait after a local gate's pass does.
            self.checks_wait = Some(wait.since);
            self.ci.push((wait, self.reqs.len()));
        } else if let Some(rest) = step.strip_prefix(CHECKS_WAITING) {
            if let Some(since) = clock_reading(rest) {
                self.checks_wait = Some(since);
            }
        } else if step
            .strip_prefix(GATE_PASSED)
            .is_some_and(|rest| rest.starts_with(' '))
        {
            self.checks_wait = None;
        } else if let Some(rest) = step.strip_prefix(GATE_HEAD_MOVED) {
            if let Some(attempt) = number(rest.split(' ').next()) {
                self.moved.insert(attempt);
                self.note(attempt, 0);
            }
        } else if step.starts_with(GATE_FAILING) {
            if let Some((attempt, kind)) = failing_step(step) {
                self.note(attempt, 0);
                self.failing.insert(attempt, kind.to_owned());
            }
        } else if let Some(attempt) = step.strip_prefix(GATE_READY_MARKED) {
            if let Some(attempt) = number(Some(attempt)) {
                self.ready_marked.insert(attempt);
            }
        } else if step == BUILD_SESSION_ENDED {
            self.session_ended = true;
        } else if step.starts_with(BUILD_SESSION_LEFT) {
            self.session_left = true;
        } else if let Some(rest) = step.strip_prefix(BUILD_SESSION_WAITING) {
            self.session_waiting = clock_reading(rest);
        } else if step == BUILD_ARCHIVING {
            self.build_archiving = true;
        } else if step == BUILD_ARCHIVE_FAILED {
            self.build_failed += 1;
        } else if step == BUILD_ARCHIVED {
            self.build_archived = true;
        }
    }

    fn req(&mut self, k: Option<u32>) -> Option<&mut Req> {
        let k = k?;
        self.reqs.iter_mut().find(|req| req.k == k)
    }

    /// The attempt gated in CI that no gate has been requested since: the one that waits, unless
    /// it is closed.
    fn ci_wait(&self) -> Option<&CiWaiting> {
        self.ci
            .last()
            .filter(|(_, reqs_at)| *reqs_at == self.reqs.len())
            .map(|(wait, _)| wait)
    }

    /// The `ci-waiting` step of `attempt` when it was gated in CI: its newest gating is that
    /// step, with no gate requested for it since.
    fn ci_of(&self, attempt: u32) -> Option<&CiWaiting> {
        self.ci
            .iter()
            .find(|(wait, reqs_at)| {
                wait.attempt == attempt
                    && !self.reqs[(*reqs_at).min(self.reqs.len())..]
                        .iter()
                        .any(|req| req.attempt == attempt)
            })
            .map(|(wait, _)| wait)
    }

    /// Whether `attempt` was gated in CI.
    fn is_ci(&self, attempt: u32) -> bool {
        self.ci_of(attempt).is_some()
    }

    /// The checks attempt `attempt`, gated in CI, recorded as passed: the names its
    /// `required check <name>` lines with exit code 0 give.
    fn ci_passed_checks(&self, attempt: u32) -> Vec<String> {
        self.lines
            .iter()
            .filter(|(line_attempt, _, code)| *line_attempt == attempt && *code == 0)
            .filter_map(|(_, command, _)| command.strip_prefix(CHECK_COMMAND))
            .map(str::to_owned)
            .collect()
    }

    /// The could-not-run no gate has been requested since: a gate waiting to be tried again.
    fn active_cnr(&self) -> Option<&Cnr> {
        self.cnrs
            .last()
            .filter(|cnr| cnr.reqs_at == self.reqs.len())
    }
}

/// What failed an attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// A command of the gate failed.
    Command,
    /// GitHub says the pull request conflicts with its base.
    Conflict,
    /// A required check failed.
    Checks,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Command => "command",
            Kind::Conflict => "conflict",
            Kind::Checks => "checks",
        }
    }

    fn of(name: &str) -> Option<Kind> {
        [Kind::Command, Kind::Conflict, Kind::Checks]
            .into_iter()
            .find(|kind| kind.name() == name)
    }
}

/// `n` attempts as the stuck comment counts them: "1 attempt", "2 attempts".
fn attempts(n: u32) -> String {
    format!("{n} {}", if n == 1 { "attempt" } else { "attempts" })
}

/// Why a pull request is not the session's own, in `building`'s words.
struct Unbound {
    public: String,
    detail: Option<String>,
}

fn reported_but(pr: u64, what: &str) -> String {
    format!("the session reported PR #{pr} but {what}")
}

/// Binds a pull request to a run as `building` does: in this repo, not a fork, merging into
/// `base`, and from one of the run's `branches`.
fn check_binding(
    pull: Option<&PullRequest>,
    pr: u64,
    base: &str,
    branches: &[&str],
) -> Option<Unbound> {
    let plain = |what: &str| Unbound {
        public: reported_but(pr, what),
        detail: None,
    };
    let Some(pull) = pull else {
        return Some(plain("it does not exist"));
    };
    if pull.cross_repository {
        return Some(plain("it comes from a fork"));
    }
    if pull.base_ref != base {
        let run_base = prepare_session_text(base);
        return Some(Unbound {
            public: reported_but(pr, &format!("its base is not the base branch {run_base}")),
            detail: Some(reported_but(
                pr,
                &format!(
                    "its base {} is not the base branch {run_base}",
                    prepare_session_text(&pull.base_ref)
                ),
            )),
        });
    }
    if branches.is_empty() {
        return Some(plain("the session has no branch"));
    }
    if !branches.contains(&pull.head_ref.as_str()) {
        return Some(Unbound {
            public: reported_but(pr, "its branch is not this session's branch"),
            detail: Some(reported_but(
                pr,
                &format!(
                    "its branch {} is not this session's branch",
                    prepare_session_text(&pull.head_ref)
                ),
            )),
        });
    }
    None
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
        Err(RunError::Worker(WorkerError::Failed(said))) if not_live(&said) => Ok(()),
        done => done,
    }
}

/// Whether the worker's answer to an archive is P1's `WorkspaceError::Unknown`: the workspace
/// "is not a live workspace of this machine".
fn not_live(said: &str) -> bool {
    said.contains("is not a live workspace of this machine")
}

/// The stop of a gate that could not run: the factory's words in the comment, what the worker
/// or the placement said in the ledger's detail only.
fn could_not_run_stop(reason: &str) -> Stop {
    Stop {
        reason: "the gate could not run".into(),
        detail: Some(format!("the gate could not run: {reason}")),
        ..Stop::default()
    }
}

/// Whether the session can take a message now: only an idle one.
fn can_take_a_message(state: SessionState) -> bool {
    state == SessionState::Idle
}

fn process_ended(state: SessionState) -> bool {
    matches!(state, SessionState::Finished | SessionState::Failed)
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

fn failing_step(step: &str) -> Option<(u32, &str)> {
    let (attempt, kind) = step.strip_prefix(GATE_FAILING)?.split_once(' ')?;
    Some((number(Some(attempt))?, kind))
}

fn failing_of(event: &RunEvent) -> Option<(u32, Kind)> {
    let (attempt, kind) = failing_step(step_text(event)?)?;
    Some((attempt, Kind::of(kind)?))
}

fn interrupted_since_failing(events: &[RunEvent], attempt: u32) -> bool {
    let failing = events
        .iter()
        .rposition(|event| failing_of(event).is_some_and(|(n, _)| n == attempt));
    matches!((failing, resume_interruption(events)), (Some(failing), Some(interrupted)) if interrupted > failing)
}

pub(super) fn owed_attempt(events: &[RunEvent]) -> Option<(usize, u32)> {
    owed(events).map(|(at, attempt, _)| (at, attempt))
}

fn owed(events: &[RunEvent]) -> Option<(usize, u32, Kind)> {
    let interrupted = resume_interruption(events)?;
    let from = events[..interrupted]
        .iter()
        .rposition(|event| event.event == names::SESSION_LAUNCHED)
        .map_or(0, |at| at + 1);
    let window = &events[from..interrupted];
    let sent: BTreeSet<u64> = window
        .iter()
        .filter(|event| event.event == names::GATE_SENT_BACK)
        .filter_map(|event| event.data.get("attempt").and_then(Value::as_u64))
        .collect();
    window.iter().rev().find_map(|event| {
        let (attempt, kind) = failing_of(event)?;
        (!sent.contains(&u64::from(attempt))).then_some((interrupted, attempt, kind))
    })
}

pub(super) fn owed_failure(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    room: usize,
) -> Result<Option<Message>, RunError> {
    let Some((_, attempt, kind)) = owed(events) else {
        return Ok(None);
    };
    let Some(gate) = Gate::of_the_ledger(ctx, run, &read_progress(events))? else {
        return Err(RunError::Invalid(format!(
            "run {run} owes the failure of gate attempt {attempt} with no session or pull request on record"
        )));
    };
    let (seen, log) = gate.fresh()?;
    let pull = ctx
        .tracker
        .pull_request(ctx.repo(), gate.pr)?
        .ok_or_else(gone)?;
    gate.failure_message(&seen, &log, attempt, kind, &pull, Some(room))
        .map(Some)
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
    issue: u64,
    pr: u64,
    url: String,
    session: SessionId,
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
            issue: run.issue(),
            pr: last.pr,
            url: last.url,
            session: session_id(thread)?,
        }))
    }
}

impl Gate<'_, '_> {
    fn cause(&self, reason: &str) -> Cause {
        Cause::new(CauseStep::Gate, reason)
    }

    fn step(&self, text: &str, reason: &str, attempt: Option<u32>) -> Result<(), RunError> {
        let cause = match attempt {
            Some(attempt) => self.cause(reason).attempt(attempt),
            None => self.cause(reason),
        };
        self.ctx.record_step(self.run, text, &cause)
    }

    fn record(&self, event: Event, reason: &str, attempt: u32) -> Result<(), RunError> {
        self.ctx
            .record(self.run, event, &self.cause(reason).attempt(attempt))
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
    /// the machine the run was claimed on.
    fn build_machine(&self, seen: &Seen, workspace: WorkspaceId) -> Option<MachineId> {
        self.ctx
            .view
            .session_of(workspace)
            .map(|record| record.owner)
            .or_else(|| {
                let claimed = seen.machine.as_deref()?;
                uuid::Uuid::parse_str(claimed).ok().map(MachineId)
            })
    }

    /// Whether the view shows the build machine unreachable for `progress::UNREACHABLE_FOR`.
    fn build_machine_gone(&self, seen: &Seen, workspace: WorkspaceId) -> bool {
        self.build_machine(seen, workspace).is_some_and(|machine| {
            self.ctx.view.unreachable_for(Target::Machine(machine)) >= UNREACHABLE_FOR
        })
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
                self.step(
                    &format!("{BUILD_SESSION_LEFT}{why}"),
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
                Err(RunError::Worker(WorkerError::Unreachable(_))) => {
                    if exit
                        || self.waited(log.session_waiting, BUILD_SESSION_WAITING, None)?
                            >= UNREACHABLE_FOR
                    {
                        return left(LEFT_UNREACHABLE);
                    }
                    return Ok(false);
                }
                Err(error) => return Err(error),
            }
        }
        self.step(BUILD_SESSION_ENDED, "build-session-ended", None)?;
        Ok(true)
    }

    /// The build workspace archived by force, by the rule of `archive_gate` with the build
    /// machine's 15 minutes (`progress::UNREACHABLE_FOR`): `Some` is the step the pass ends
    /// with instead, `NotReady` while an "unreachable" answer is waited out.
    fn archive_build(&self) -> Result<Option<GateStep>, RunError> {
        let (seen, log) = self.fresh()?;
        if log.build_archived || log.build_left {
            return Ok(None);
        }
        if let Some(workspace) = self.build_workspace(&seen)? {
            let left = |why: &str| {
                self.step(&format!("{BUILD_LEFT}{why}"), "build-left", None)
                    .map(|()| None)
            };
            if self.build_machine_gone(&seen, workspace) {
                return left(LEFT_GONE);
            }
            if !log.build_archiving {
                self.step(BUILD_ARCHIVING, "build-archiving", None)?;
            }
            match archive_call(self.ctx, workspace) {
                Ok(()) => {}
                Err(error @ RunError::LeaseLost(_)) => return Err(error),
                Err(RunError::Worker(WorkerError::Unreachable(_))) => {
                    let waited = self.waited(log.build_waiting, BUILD_ARCHIVE_WAITING, None)?;
                    if waited >= UNREACHABLE_FOR {
                        return left(LEFT_UNREACHABLE);
                    }
                    return Ok(Some(GateStep::NotReady));
                }
                Err(error) => {
                    self.step(BUILD_ARCHIVE_FAILED, "build-archive-failed", None)?;
                    if log.build_failed + 1 >= ARCHIVE_TRIES {
                        return Ok(Some(self.archive_stuck(
                            "build-archive-failed",
                            "the build workspace could not be archived",
                            &error.to_string(),
                        )?));
                    }
                    return Err(error);
                }
            }
        }
        self.step(BUILD_ARCHIVED, "build-archived", None)?;
        Ok(None)
    }

    /// How long a wait has lasted on the sleep-counting clock, from the reading `since`
    /// recorded under this lease generation. With none, or one of another generation or above
    /// the clock now (a takeover, or a reboot that reset the clock), a new start is recorded
    /// as `<prefix><generation> <ms>` and the wait is zero: a takeover can lengthen a wait,
    /// never end it early.
    fn waited(
        &self,
        since: Option<(u64, u64)>,
        prefix: &str,
        attempt: Option<u32>,
    ) -> Result<Duration, RunError> {
        let generation = self.ctx.held()?;
        let now = u64::try_from(self.ctx.clock.now().as_millis()).unwrap_or(u64::MAX);
        if let Some(waited) = super::time_waited(since, generation, now) {
            return Ok(waited);
        }
        let reason = prefix.split(' ').next().unwrap_or(prefix);
        self.step(&format!("{prefix}{generation} {now}"), reason, attempt)?;
        Ok(Duration::ZERO)
    }

    /// The run is stuck: a workspace of it can never be archived, which the issue's acceptance
    /// criterion (none left at `pr-open`) does not allow to pass. `what` names the workspace
    /// in the factory's words.
    fn archive_stuck(&self, code: &str, what: &str, error: &str) -> Result<GateStep, RunError> {
        let stop = Stop {
            reason: what.into(),
            detail: Some(format!("{what}: {}", error.replace('\n', " "))),
            ..Stop::default()
        };
        self.stuck(code, stop)
    }

    /// The stuck path, with the build session ended first and once.
    fn stuck(&self, code: &str, stop: Stop) -> Result<GateStep, RunError> {
        self.end_session(true)?;
        self.archive_all()?;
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
        Ok(stuck_step(end, reason))
    }

    /// A stuck decision an earlier pass began, finished with the words it recorded.
    fn resume_stuck(&self, seen: &Seen) -> Result<GateStep, RunError> {
        let Some(raw) = &seen.stuck_stop else {
            let Some(reason) = &seen.stuck else {
                return Err(RunError::Invalid(format!(
                    "run {} has no stuck path",
                    self.run
                )));
            };
            return self.stuck("stuck-resumed", Stop::new(reason.clone()));
        };
        let decision: StuckStop = serde_json::from_str(raw).map_err(|error| {
            RunError::Invalid(format!("the stuck decision of {}: {error}", self.run))
        })?;
        let mut stop = decision.stop;
        stop.detail = seen.stuck_detail.clone();
        if decision.code == "checks-retries-used-up"
            && let Some(failed) = &seen.checks_failed
        {
            // The attempt the failure was decided for, read as it was gated.
            let (_, log) = self.fresh()?;
            let ci = failed.attempt.is_some_and(|attempt| log.is_ci(attempt));
            let list = self.failed_checks(ci, &failed.sha, &failed.failed);
            stop.session_text = Some(prepare_output_tail(&messages::checks_failure_text(
                &failed.sha,
                &list,
            )));
        }
        self.stuck(&decision.code, stop)
    }

    // ----- a gate's workspace -----

    /// One rule for a gate workspace. Only `archive` is ever called, never a create (which
    /// would start the pull request's commands), and `gate-archived` is written only after a
    /// call answered Ok or P1's "is not a live workspace of this machine", never from what the
    /// view shows or does not. A recorded id is always archived by call, whatever the view
    /// shows. With none recorded (the create failed or got no answer, and may have made one)
    /// every live workspace the view shows under the gate's name is. If none is shown, the
    /// gate waits `UNSEEN_PASSES` passes off an exit path, and after that, or on one, it is
    /// recorded `gate-left <k> <id or -> <why>` (fixed words) for `resume::orphans` or a person.
    ///
    /// A failed archive is, by `mode`: on an exit path (`Mode::Exit`: the run ends, is
    /// abandoned or goes stuck) recorded left at once and the run goes on. Otherwise a refusal
    /// is an error asked again next pass and counted: after `ARCHIVE_TRIES` of them the gate
    /// is recorded left while placing gates (`Mode::Place`), and before `pr-open`
    /// (`Mode::PrOpen`) the answer is [`Archive::Refused`]: the run is stuck, as the issue's
    /// acceptance criterion (no workspace of the run left at `pr-open`) requires, where the
    /// runner notes a leftover checkout it cannot remove and goes on. An "unreachable" answer
    /// is not an error and is not counted: it is [`Archive::Waiting`], asked again next pass,
    /// until it has been answered for `gate::MACHINE_GONE_AFTER` on the sleep-counting clock
    /// (`gate-archive-waiting <k> <generation> <ms>`, written at the first such answer), and
    /// then the gate is recorded left as a gone machine's is. A gate on a machine the view
    /// shows unreachable for `gate::MACHINE_GONE_AFTER` is recorded left without a call. A
    /// gate recorded left holds nothing; the spec has its machine archive it when heard from
    /// again.
    fn archive_gate(&self, req: &Req, mode: Mode) -> Result<Archive, RunError> {
        if req.archived {
            return Ok(Archive::Done);
        }
        // Only the `pr-open` sweep goes back to a gate that was left, and it decides from what
        // the view shows now, not from why the gate was left.
        if req.left.is_some() && mode != Mode::PrOpen {
            return Ok(Archive::Done);
        }
        let ctx = self.ctx;
        let live = ctx
            .view
            .workspaces_named(ctx.project.id, &gate::name(self.run, req.k));
        let recorded = req.created.as_deref().map(workspace_id).transpose()?;
        // What the view shows now, and the recorded id, whatever the gate was left for.
        let mut ids: Vec<WorkspaceId> = recorded.into_iter().collect();
        for record in &live {
            if !ids.contains(&record.body.id) {
                ids.push(record.body.id);
            }
        }
        let machine = live
            .first()
            .map(|record| record.owner)
            .or_else(|| uuid::Uuid::parse_str(&req.machine).ok().map(MachineId));
        let left = |why: &str| {
            if req.left.is_some() {
                return Ok(Archive::Done);
            }
            let named = ids.first().map_or("-".to_owned(), |id| id.0.to_string());
            self.step(
                &format!("{GATE_LEFT}{} {named} {why}", req.k),
                "gate-left",
                None,
            )
            .map(|()| Archive::Done)
        };
        if machine.is_some_and(|machine| {
            ctx.view.unreachable_for(Target::Machine(machine)) >= gate::MACHINE_GONE_AFTER
        }) {
            return left(LEFT_GONE);
        }
        if ids.is_empty() {
            // Nothing is shown: it may be made yet.
            if mode != Mode::Place || req.unseen + 1 >= UNSEEN_PASSES {
                return left(LEFT_UNSHOWN);
            }
            self.step(
                &format!("{GATE_UNSEEN}{}", req.k),
                "gate-unseen",
                Some(req.attempt),
            )?;
            return Ok(Archive::Done);
        }
        if !req.archiving {
            self.step(
                &format!("{GATE_ARCHIVING}{}", req.k),
                "gate-archiving",
                None,
            )?;
        }
        for id in ids.clone() {
            match archive_call(ctx, id) {
                Ok(()) => {}
                Err(error @ RunError::LeaseLost(_)) => return Err(error),
                Err(error) => {
                    let unreachable =
                        matches!(error, RunError::Worker(WorkerError::Unreachable(_)));
                    if mode == Mode::Exit {
                        return left(if unreachable {
                            LEFT_UNREACHABLE
                        } else {
                            LEFT_REFUSED
                        });
                    }
                    if unreachable {
                        let prefix = format!("{GATE_ARCHIVE_WAITING}{} ", req.k);
                        if self.waited(req.archive_waiting, &prefix, None)?
                            >= gate::MACHINE_GONE_AFTER
                        {
                            return left(LEFT_UNREACHABLE);
                        }
                        return Ok(Archive::Waiting);
                    }
                    self.step(
                        &format!("{GATE_ARCHIVE_FAILED}{}", req.k),
                        "gate-archive-failed",
                        None,
                    )?;
                    if req.archive_failed + 1 >= ARCHIVE_TRIES {
                        return match mode {
                            Mode::PrOpen => Ok(Archive::Refused(error.to_string())),
                            _ => left(LEFT_REFUSED),
                        };
                    }
                    return Err(error);
                }
            }
        }
        self.step(&format!("{GATE_ARCHIVED}{}", req.k), "gate-archived", None)?;
        Ok(Archive::Done)
    }

    /// Every gate workspace of the round that is not archived or left, on an exit path.
    fn archive_all(&self) -> Result<(), RunError> {
        let (_, log) = self.fresh()?;
        for req in log
            .reqs
            .iter()
            .filter(|req| !req.archived && req.left.is_none())
        {
            self.archive_gate(req, Mode::Exit)?;
        }
        Ok(())
    }

    /// The gates of the round archived before the run is `pr-open`: `Some` is the step the
    /// pass ends with instead, `NotReady` while an "unreachable" answer is waited out and
    /// stuck for a workspace that can never be archived.
    fn sweep_for_pr_open(&self) -> Result<Option<GateStep>, RunError> {
        let (_, log) = self.fresh()?;
        for req in log.reqs.iter().filter(|req| !req.archived) {
            match self.archive_gate(req, Mode::PrOpen)? {
                Archive::Done => {}
                Archive::Waiting => return Ok(Some(GateStep::NotReady)),
                Archive::Refused(error) => {
                    return Ok(Some(self.archive_stuck(
                        "gate-archive-failed",
                        "a gate workspace could not be archived",
                        &error,
                    )?));
                }
            }
        }
        Ok(None)
    }

    // ----- the pass -----

    /// The pass over `events`, the ledger `advance` read: nothing is written between the two.
    fn pass(&self, events: &[RunEvent], slots: &mut Slots) -> Result<GateStep, RunError> {
        let seen = read_progress(events);
        let log = Log::read(events);
        if seen.stuck.is_some() || seen.stuck_stop.is_some() {
            return self.resume_stuck(&seen);
        }
        if seen.stop_requested && seen.state == Some(State::Building) {
            return self.stuck("stop-requested", Stop::new(STOPPED_BY_HAND));
        }
        match seen.state {
            Some(State::PrOpen) => {
                // A pass that finished everything decides from the ledger it holds and reads
                // nothing more: a `pr-open` run is passed over on every pass.
                let finished = log.session_done()
                    && (log.build_archived || log.build_left)
                    && log
                        .reqs
                        .iter()
                        .all(|req| req.archived || req.left.is_some());
                if finished {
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
        let pass = seen
            .pass
            .clone()
            .filter(|pass| !log.moved.contains(&pass.attempt));
        let state = self.ctx.view.session_state(self.session);
        let shown = self.ctx.view.session_turn(self.session);
        let turn = shown.map(|t| t.turn);
        if let Some(owed) = seen
            .sending
            .filter(|sending| !seen.sent_back_attempts.contains(&sending.attempt))
        {
            let Some(state) = state else {
                return self.stuck("session-gone", Stop::new(SESSION_GONE));
            };
            if process_ended(state) {
                if turn.is_some_and(|turn| turn > u64::from(owed.run_ordinal)) {
                    return self.taken_before_the_end(owed.attempt, owed.run_ordinal);
                }
                return self.owed_after_a_send(owed.attempt, owed.run_ordinal);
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
            Some(pass) => self.after_pass(&seen, &log, &pass, state, turn),
            None => {
                let Some(state) = state else {
                    return self.stuck("session-gone", Stop::new(SESSION_GONE));
                };
                if busy(state, &seen, shown) || turn.is_none() || !seen.pr_reported {
                    return Ok(GateStep::NotReady);
                }
                self.attempt(&seen, &log, slots, turn)
            }
        }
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
        let closed = |attempt: u32| {
            seen.sent_back_attempts.contains(&attempt)
                || seen.passed_attempts.contains(&attempt)
                || log.moved.contains(&attempt)
        };
        match log.reqs.last() {
            Some(req) if !req.cnr && req.ended.is_none() => {
                return self.read_gate(req.clone(), slots, false);
            }
            Some(req) if req.ended.is_some() && !closed(req.attempt) => {
                return self.settle(req.clone(), turn);
            }
            _ => {}
        }
        // An attempt gated in CI waits for its checks until it is closed, while the project
        // still gates in CI: one whose config dropped the key gates the attempt locally.
        if self.gates_in_ci()
            && let Some(wait) = log.ci_wait().filter(|wait| !closed(wait.attempt))
        {
            return self.wait_ci(seen, log, &wait.clone(), None, turn);
        }
        let latest = log
            .max_attempt
            .max(seen.command_attempts.last().copied().unwrap_or(0))
            .max(seen.sent_back_attempts.last().copied().unwrap_or(0));
        let attempt = if latest == 0 {
            1
        } else if closed(latest) {
            latest + 1
        } else {
            latest
        };
        // A gate that could not run is archived before another is placed.
        for req in log
            .reqs
            .iter()
            .filter(|req| req.cnr && !req.archived && req.left.is_none())
        {
            self.archive_gate(req, Mode::Place)?;
        }
        // A gate that could not run waits its passes out.
        if let Some(cnr) = log.active_cnr() {
            match gate::backoff(cnr.failures) {
                None => return self.stuck("gate-could-not-run", could_not_run_stop(&cnr.reason)),
                Some(wait) if log.waited < wait => {
                    self.step(
                        &format!("{GATE_WAITING}{}", cnr.failures),
                        "gate-waiting",
                        Some(attempt),
                    )?;
                    return Ok(GateStep::BackingOff {
                        passes_left: wait - log.waited - 1,
                    });
                }
                Some(_) => {}
            }
        }
        // A gate that could not run and has no workspace shown to archive may have made one:
        // nothing is placed until it is archived or recorded left.
        let (_, now) = self.fresh()?;
        if now
            .reqs
            .iter()
            .any(|req| req.cnr && !req.archived && req.left.is_none())
        {
            let left = now
                .reqs
                .iter()
                .filter(|req| req.cnr && !req.archived && req.left.is_none())
                .map(|req| UNSEEN_PASSES.saturating_sub(req.unseen + 1))
                .max()
                .unwrap_or(0);
            return Ok(GateStep::BackingOff { passes_left: left });
        }
        let pull = self.ctx.tracker.pull_request(self.ctx.repo(), self.pr)?;
        if let Some(step) = self.unbound(seen, pull.as_ref())? {
            return Ok(step);
        }
        let pull = pull.ok_or_else(gone)?;
        if !pull.open {
            return self.pr_ended(seen, &pull);
        }
        if u64::from(attempt - log.base_attempt) > self.retries() + 1 {
            return self.stuck("head-kept-moving", Stop::new(HEAD_KEPT_MOVING));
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
        // GitHub already says the head conflicts: the attempt failed, with no gate or slot.
        if pull.mergeable == Mergeable::Conflicting {
            return self.conflicted(seen, attempt, pull, turn);
        }
        // With `gate_in_ci`, a pull request into the default branch that changes nothing under
        // `.github/` is gated on its checks, with no workspace and no slot.
        match self.choose(&pull)? {
            Choice::Local => {}
            Choice::Again => return Ok(GateStep::NotReady),
            Choice::Ci(again) => return self.begin_ci(attempt, again, turn),
        }
        if slots.gates_free == 0 {
            return Ok(GateStep::Queued);
        }
        let base_sha = self
            .ctx
            .tracker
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
            || placing::place_gate(self.ctx.view, self.shared, &self.ctx.project.login),
            Ok,
        ) {
            Ok(target) => target,
            Err(reasons) => {
                let reason = format!("no machine can take the gate: {}", reasons.join("; "));
                return self.could_not_run(log, attempt, k, &reason);
            }
        };
        slots.gates_free -= 1;
        self.step(
            &format!("{GATE_REQUESTED}{attempt} {k} {head} {base_sha} {target}"),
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

    // ----- an attempt gated in CI -----

    /// Whether the project gates in CI: `gate_in_ci` with required checks to gate on.
    fn gates_in_ci(&self) -> bool {
        self.ctx.config.gate_in_ci && !self.ctx.config.required_checks.is_empty()
    }

    /// The pull request was merged or closed before a pass: the run ends, with no pass.
    fn pr_ended(&self, seen: &Seen, pull: &PullRequest) -> Result<GateStep, RunError> {
        self.archive_all()?;
        let at = self.at(seen);
        end_run(self.ctx, &at, &self.url, Some(pull), CauseStep::Gate)?;
        Ok(GateStep::Ended)
    }

    /// GitHub says the head conflicts with its base: attempt `attempt` failed with the conflict,
    /// recorded once as the `merge` line, and goes back with the conflict message.
    fn conflicted(
        &self,
        seen: &Seen,
        attempt: u32,
        pull: PullRequest,
        turn: Option<u64>,
    ) -> Result<GateStep, RunError> {
        if !seen.command_attempts.contains(&attempt) {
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
        self.fail_attempt(attempt, Kind::Conflict, Some(pull), turn)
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
        let tracker = self.ctx.tracker;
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

    /// Attempt `attempt` is gated in CI on `pull`'s head: the wait is recorded, with its start on
    /// the sleep-counting clock, and its first look taken with the read the choice made.
    fn begin_ci(
        &self,
        attempt: u32,
        pull: PullRequest,
        turn: Option<u64>,
    ) -> Result<GateStep, RunError> {
        let head = pull.head_sha.to_lowercase();
        let generation = self.ctx.held()?;
        let now = u64::try_from(self.ctx.clock.now().as_millis()).unwrap_or(u64::MAX);
        self.step(
            &format!(
                "{CI_WAITING}{attempt} {head} {generation} {now} {}",
                pull.base_ref
            ),
            "ci-waiting",
            Some(attempt),
        )?;
        let (seen, log) = self.fresh()?;
        let wait = log
            .ci_wait()
            .cloned()
            .ok_or_else(|| RunError::Invalid("the CI wait is not on record".into()))?;
        self.wait_ci(&seen, &log, &wait, Some(pull), turn)
    }

    /// One look at the attempt `wait` gated in CI, in this order: a pull request merged or
    /// closed ends the run with no pass; a head or base that moved is recorded moved and the next
    /// attempt is chosen again (a base off the run's goes through the binding check first); a
    /// decision on record stands; GitHub's conflict fails the attempt; then the Actions checks on
    /// the recorded commit: one failed is sent back, all passed is the pass, and pending or
    /// missing waits up to `checks_minutes` from the wait's start. A read that fails decides
    /// nothing and the deadline keeps running (`ci_unread`). `pull` is a read this pass made.
    fn wait_ci(
        &self,
        seen: &Seen,
        log: &Log,
        wait: &CiWaiting,
        pull: Option<PullRequest>,
        turn: Option<u64>,
    ) -> Result<GateStep, RunError> {
        let attempt = wait.attempt;
        let pull = match pull {
            Some(pull) => Some(pull),
            None => match self.ctx.tracker.pull_request(self.ctx.repo(), self.pr) {
                Ok(pull) => pull,
                Err(error) => return self.ci_unread(log, attempt, CI_UNREAD_PULL, error),
            },
        };
        let Some(pull) = pull else {
            return match self.unbound(seen, None)? {
                Some(step) => Ok(step),
                None => Err(gone()),
            };
        };
        if !pull.open {
            return self.pr_ended(seen, &pull);
        }
        if let Some(step) = self.ci_moved(seen, log, wait, &pull)? {
            return Ok(step);
        }
        let state = self.ctx.view.session_state(self.session);
        // A decision on record for this attempt stands.
        if let Some(failed) = seen
            .checks_failed
            .as_ref()
            .filter(|failed| failed.attempt == Some(attempt))
        {
            let names: Vec<String> = failed
                .failed
                .iter()
                .map(|check| check.name.clone())
                .collect();
            return self.checks_failed(attempt, pull, state, turn, None, &names);
        }
        if let Some(timed) = seen
            .checks_timed_out
            .as_ref()
            .filter(|timed| timed.attempt == Some(attempt))
        {
            return self.checks_ran_out(timed.missing);
        }
        if pull.mergeable == Mergeable::Conflicting {
            return self.conflicted(seen, attempt, pull, turn);
        }
        let required = &self.ctx.config.required_checks;
        let checks = match self
            .ctx
            .tracker
            .actions_checks(self.ctx.repo(), &wait.sha, required)
        {
            Ok(checks) => checks,
            Err(error) => return self.ci_unread(log, attempt, CI_UNREAD_CHECKS, error),
        };
        let read = checks_read(&wait.sha, &checks, true);
        match checks_say(&checks) {
            ChecksSay::Failed => {
                // A push that landed after the pull request was read cancels the old head's
                // runs: the move wins, and a cancelled run spends no retry.
                if let Some(step) = self.ci_reread(seen, log, wait)? {
                    return Ok(step);
                }
                let names = failed_names(&checks);
                self.checks_failed(attempt, pull, state, turn, Some(read), &names)
            }
            ChecksSay::Passed => {
                if !pull.is_draft && !seen.ready_outside {
                    self.record(
                        Event::PrReadyOutside {
                            pr: self.pr,
                            by: None,
                        },
                        "pr-ready-outside",
                        attempt,
                    )?;
                }
                let lines: Vec<(String, i32)> =
                    checks.iter().map(|check| (check.name.clone(), 0)).collect();
                self.ci_lines(attempt, &lines)?;
                if !seen.passed_attempts.contains(&attempt) {
                    self.step(
                        &format!("{GATE_PASSED} {} {}", wait.sha, lines.len()),
                        GATE_PASSED,
                        Some(attempt),
                    )?;
                }
                // After the pass, which clears the reads before it: this one decided it.
                self.record(read, "required-checks-read", attempt)?;
                let (seen, log) = self.fresh()?;
                let pass = seen
                    .pass
                    .clone()
                    .ok_or_else(|| RunError::Invalid("the pass is not on record".into()))?;
                self.after_pass(&seen, &log, &pass, state, turn)
            }
            ChecksSay::Waiting => self.checks_pending(log, attempt, &checks, read),
        }
    }

    /// The head or the base of the pull request `pull` is not the one `wait` waits on: a base
    /// off the run's goes through the binding check, a ready pull request goes back to draft,
    /// and the move is recorded, so the next pass chooses the next attempt again. `None` when
    /// neither moved.
    fn ci_moved(
        &self,
        seen: &Seen,
        log: &Log,
        wait: &CiWaiting,
        pull: &PullRequest,
    ) -> Result<Option<GateStep>, RunError> {
        let head = pull.head_sha.to_lowercase();
        if head == wait.sha && pull.base_ref == wait.base {
            return Ok(None);
        }
        if pull.base_ref != wait.base
            && let Some(step) = self.unbound(seen, Some(pull))?
        {
            return Ok(Some(step));
        }
        Ok(Some(self.head_moved(wait.attempt, pull, log)?))
    }

    /// The head of `pull` is not the one attempt `attempt` gated: a ready pull request goes back
    /// to draft (nothing stays ready on a head that was not gated), the move is recorded, and
    /// the next attempt gates the new head, spending a retry.
    fn head_moved(
        &self,
        attempt: u32,
        pull: &PullRequest,
        log: &Log,
    ) -> Result<GateStep, RunError> {
        if !pull.is_draft
            && let Some(step) = self.back_to_draft(pull)?
        {
            return Ok(step);
        }
        self.moved(attempt, &pull.head_sha.to_lowercase(), log)?;
        self.after_moved(attempt, log)
    }

    /// After a failed check was read for the attempt `wait` gated in CI, the pull request is read
    /// again: a push that landed after the first read cancels the old head's runs, so a move wins
    /// and a cancelled run spends no retry. `None` when nothing moved. A read that fails is
    /// `ci_unread`'s.
    fn ci_reread(
        &self,
        seen: &Seen,
        log: &Log,
        wait: &CiWaiting,
    ) -> Result<Option<GateStep>, RunError> {
        let now = match self.ctx.tracker.pull_request(self.ctx.repo(), self.pr) {
            Ok(Some(now)) => now,
            Ok(None) => return Err(gone()),
            Err(error) => {
                return self
                    .ci_unread(log, wait.attempt, CI_UNREAD_PULL, error)
                    .map(Some);
            }
        };
        self.ci_moved(seen, log, wait, &now)
    }

    /// A read of `what` for the attempt gated in CI failed: it decides nothing, and the error is
    /// the pass's, until `checks_minutes` from the wait's start have passed. Then the run is
    /// stuck, the comment naming what could not be read.
    fn ci_unread(
        &self,
        log: &Log,
        attempt: u32,
        what: &str,
        error: TrackerError,
    ) -> Result<GateStep, RunError> {
        if !self.wait_ran_out(log, attempt)? {
            return Err(error.into());
        }
        let minutes = self.ctx.config.limits.checks_minutes;
        self.stuck(
            "checks-timed-out",
            Stop::new(format!("{what} could not be read within {minutes} minutes")),
        )
    }

    /// Whether `checks_minutes` have passed since the wait for attempt `attempt`'s checks began,
    /// on the sleep-counting clock (`waited`).
    fn wait_ran_out(&self, log: &Log, attempt: u32) -> Result<bool, RunError> {
        let minutes = self.ctx.config.limits.checks_minutes;
        let waited = self.waited(log.checks_wait, CHECKS_WAITING, Some(attempt))?;
        Ok(waited >= Duration::from_secs(minutes.saturating_mul(60)))
    }

    /// The required checks of attempt `attempt`, read as `read`, are neither all passed nor any
    /// failed: they are waited for up to `checks_minutes` from the wait's start, then the read
    /// is recorded and the run is stuck.
    fn checks_pending(
        &self,
        log: &Log,
        attempt: u32,
        checks: &[CheckStatus],
        read: Event,
    ) -> Result<GateStep, RunError> {
        if !self.wait_ran_out(log, attempt)? {
            return Ok(GateStep::ChecksPending);
        }
        let missing = checks
            .iter()
            .any(|check| check.state == CheckState::Missing);
        self.record(read, CHECKS_TIMED_OUT, attempt)?;
        self.checks_ran_out(missing)
    }

    /// The wait for the required checks ran out: stuck, `missing` when a check never had a
    /// result.
    fn checks_ran_out(&self, missing: bool) -> Result<GateStep, RunError> {
        let minutes = self.ctx.config.limits.checks_minutes;
        self.stuck(
            "checks-timed-out",
            Stop::new(checks_timed_out(minutes, missing)),
        )
    }

    /// The checks that decided attempt `attempt`, gated in CI, as its `gate_command` lines (exit
    /// code 0 for a check that passed, 1 for one that failed) and its `gate_finished`, so that
    /// the attempt counts as a gate pass or failure like any other. A line on record already, the
    /// same check with the same exit code, is not written again, so a pass cut short whose check
    /// then fails still gets its failing line.
    fn ci_lines(&self, attempt: u32, lines: &[(String, i32)]) -> Result<(), RunError> {
        let (_, log) = self.fresh()?;
        for (name, exit_code) in lines {
            let command = check_command(name);
            let written = log.lines.iter().any(|(line_attempt, line, code)| {
                *line_attempt == attempt && *line == command && *code == i64::from(*exit_code)
            });
            if written {
                continue;
            }
            self.record(
                Event::GateCommand {
                    attempt,
                    command,
                    exit_code: *exit_code,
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
        Ok(())
    }

    /// How each check in `names` stands on `sha`: by the Actions runs alone for an attempt gated
    /// in CI (`ci`), by any app's otherwise, as without `gate_in_ci`.
    fn read_checks(
        &self,
        ci: bool,
        sha: &str,
        names: &[String],
    ) -> Result<Vec<CheckStatus>, TrackerError> {
        let (tracker, repo) = (self.ctx.tracker, self.ctx.repo());
        if ci {
            tracker.actions_checks(repo, sha, names)
        } else {
            tracker.checks(repo, sha, names)
        }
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
        let reason = reason.replace('\n', " ");
        let failures = u32::try_from(log.cnrs.iter().filter(|c| c.attempt == attempt).count())
            .unwrap_or(u32::MAX)
            + 1;
        let wait = gate::backoff(failures);
        let shown = wait.map_or("-".to_owned(), |wait| wait.to_string());
        self.step(
            &format!("{GATE_COULD_NOT_RUN}{attempt} {k} {failures} {shown} {reason}"),
            "gate-could-not-run",
            Some(attempt),
        )?;
        if let Some(why) = left {
            self.step(&format!("{GATE_LEFT}{k} - {why}"), "gate-left", None)?;
        }
        match wait {
            Some(passes_left) => Ok(GateStep::BackingOff { passes_left }),
            None => self.stuck("gate-could-not-run", could_not_run_stop(&reason)),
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
        let bad_machine = || RunError::Invalid(format!("the gate's machine {:?}", req.machine));
        let target: Target = req.machine.parse().map_err(|_| bad_machine())?;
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
                let waits = |slots: &mut Slots, reason: String| {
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
                        Err(error) => return Err(error),
                    }
                }
                // A host with no room for the gate's machine keeps the gate where it is, and
                // keeps the wait as the run's.
                if host {
                    ctx.held()?;
                    if let Err(reason) = ctx.worker.gate_room(self.run, req.k) {
                        return waits(slots, reason);
                    }
                    if !placed_now {
                        if slots.gates_free == 0 {
                            return Ok(GateStep::Waiting {
                                reason: NO_GATE_SLOT.into(),
                            });
                        }
                        slots.gates_free -= 1;
                    }
                }
                return match ctx.create(target, request) {
                    Ok(id) => {
                        self.created(&req, id)?;
                        Ok(GateStep::Running)
                    }
                    Err(RunError::Worker(error)) => {
                        let reason = gate::could_not_run(Some(&error), Duration::ZERO, None)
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
                    Err(error) => Err(error),
                };
            }
            None => {
                // The workspace's record has not reached the view, or is gone from it.
                // The fleet shows only its machines: a host is refused as the fleet worker
                // refuses one.
                let machine = fleet_machine(target)?;
                let gone = gate::could_not_run(
                    None,
                    ctx.view.unreachable_for(Target::Machine(machine)),
                    None,
                );
                return self.unseen(&req, machine, gone);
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
            return self.unseen(&req, owner, None);
        }
        let Some((terminal, TerminalState::Exited, Some(code))) = terminal else {
            ctx.advance(gate_workspace)?;
            return Ok(GateStep::Running);
        };
        // The output first, then the verdict: the verdict is what settles the gate, and the
        // output is read from the worker once.
        let (_, before) = self.fresh()?;
        if before.tail_of(req.k).is_none() {
            let tail = ctx.tail(terminal)?;
            self.record(
                Event::GateCleanupFailed {
                    dir: name.clone(),
                    error: cut_output(&tail).to_owned(),
                },
                "gate-output",
                req.attempt,
            )?;
        }
        self.step(
            &format!("{GATE_ENDED}{} {code}", req.k),
            "gate-ended",
            Some(req.attempt),
        )?;
        let (_, log) = self.fresh()?;
        let Some(ended) = log.reqs.iter().find(|r| r.k == req.k).cloned() else {
            return Err(RunError::Invalid(
                "the gate's verdict is not on record".into(),
            ));
        };
        let turn = ctx.view.session_turn(self.session).map(|t| t.turn);
        self.settle(ended, turn)
    }

    /// A created gate whose workspace or setup terminal the fleet does not show. A machine
    /// that is gone is `gone`'s; one that is online is given `UNSEEN_PASSES` passes for the
    /// record to arrive, and then the gate could not run.
    fn unseen(
        &self,
        req: &Req,
        machine: MachineId,
        gone: Option<String>,
    ) -> Result<GateStep, RunError> {
        if gone.is_some()
            || req.created.is_none()
            || !self.ctx.view.online(Target::Machine(machine))
        {
            return self.running_or_gone(req, gone);
        }
        self.step(
            &format!("{GATE_UNSEEN}{}", req.k),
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

    fn created(&self, req: &Req, id: WorkspaceId) -> Result<(), RunError> {
        self.step(
            &format!("{GATE_CREATED}{} {}", req.k, id.0),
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
    fn settle(&self, req: Req, turn: Option<u64>) -> Result<GateStep, RunError> {
        let Some((code, tail)) = req.ended.clone() else {
            return Err(RunError::Invalid("the gate has no verdict".into()));
        };
        // The verdict waits for the gate's workspace to be archived or left.
        if self.archive_gate(&req, Mode::Place)? == Archive::Waiting {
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
        if code == 0 {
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
        } else if written == 0 {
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
        let pull = self.ctx.tracker.pull_request(self.ctx.repo(), self.pr)?;
        if let Some(step) = self.unbound(&seen, pull.as_ref())? {
            return Ok(step);
        }
        let pull = pull.ok_or_else(gone)?;
        let head = pull.head_sha.to_lowercase();
        if log.moved.contains(&attempt) {
            return self.after_moved(attempt, &log);
        }
        if !pull.open {
            if code == 0 && pull.merged && head == req.sha {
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
                self.moved(attempt, &head, &log)?;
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
            return self.head_moved(attempt, &pull, &log);
        }
        if code == 0 {
            if !pull.is_draft && !seen.ready_outside {
                self.record(
                    Event::PrReadyOutside {
                        pr: self.pr,
                        by: None,
                    },
                    "pr-ready-outside",
                    attempt,
                )?;
            }
            self.record_pass(&req, &commands)?;
            let (seen, log) = self.fresh()?;
            let pass = seen
                .pass
                .clone()
                .ok_or_else(|| RunError::Invalid("the pass is not on record".into()))?;
            let state = self.ctx.view.session_state(self.session);
            return self.after_pass(&seen, &log, &pass, state, turn);
        }
        self.fail_attempt(attempt, Kind::Command, Some(pull), turn)
    }

    fn record_pass(&self, req: &Req, commands: &[String]) -> Result<(), RunError> {
        let (seen, _) = self.fresh()?;
        if seen.passed_attempts.contains(&req.attempt) {
            return Ok(());
        }
        self.step(
            &format!("{GATE_PASSED} {} {}", req.sha, commands.len()),
            GATE_PASSED,
            Some(req.attempt),
        )
    }

    fn moved(&self, attempt: u32, head: &str, log: &Log) -> Result<(), RunError> {
        if log.moved.contains(&attempt) {
            return Ok(());
        }
        self.step(
            &format!("{GATE_HEAD_MOVED}{attempt} {head}"),
            "gate-head-moved",
            Some(attempt),
        )
    }

    /// A head that moved is gated again as the next attempt, which spends a retry: with none
    /// left the run is stuck.
    fn after_moved(&self, attempt: u32, log: &Log) -> Result<GateStep, RunError> {
        if u64::from(attempt - log.base_attempt) > self.retries() {
            return self.stuck("head-kept-moving", Stop::new(HEAD_KEPT_MOVING));
        }
        Ok(GateStep::NotReady)
    }

    /// The pull request is not the run's own, or is gone: the stuck step, or `None`.
    fn unbound(
        &self,
        seen: &Seen,
        pull: Option<&PullRequest>,
    ) -> Result<Option<GateStep>, RunError> {
        let branches: Vec<&str> = seen
            .last_branch
            .iter()
            .chain(&seen.resumed_from)
            .chain(&seen.launch_resumed_from)
            .chain(&seen.bound_branches)
            .map(String::as_str)
            .collect();
        let Some(unbound) = check_binding(pull, self.pr, self.base(seen), &branches) else {
            return Ok(None);
        };
        let stop = Stop {
            reason: unbound.public,
            detail: unbound.detail,
            ..Stop::default()
        };
        Ok(Some(self.stuck("pr-not-bound", stop)?))
    }

    // ----- a failed attempt -----

    /// A pull request someone took out of draft goes back to draft, by `building`'s rule for
    /// what GitHub's answer means. `Some` is the step the pass ends with instead: stuck when
    /// GitHub answered and the pull request is still not a draft, or gone, and ended when it
    /// was merged or closed meanwhile. A rate limit, a timeout, a refused login, `gh` not
    /// starting, an answer that cannot be read, a second look that fails, and a `gh` failure
    /// that got no answer from GitHub are an error with nothing more written, asked again
    /// next pass.
    fn back_to_draft(&self, pull: &PullRequest) -> Result<Option<GateStep>, RunError> {
        if !pull.open || pull.is_draft {
            return Ok(None);
        }
        let failed = match self.ctx.mark_pr_draft(self.pr) {
            Ok(()) => None,
            Err(
                error @ RunError::Tracker(
                    TrackerError::NotFound { .. }
                    | TrackerError::Other {
                        kind: OtherKind::Failed | OtherKind::NoAnswer,
                        ..
                    },
                ),
            ) => Some(error),
            Err(error) => return Err(error),
        };
        match self.ctx.tracker.pull_request(self.ctx.repo(), self.pr) {
            Err(read) => Err(failed.unwrap_or_else(|| read.into())),
            Ok(Some(now)) if !now.open => {
                self.archive_all()?;
                let (seen, _) = self.fresh()?;
                let mut at = self.at(&seen);
                at.worktree = None;
                self.end_session(true)?;
                end_run(self.ctx, &at, &self.url, Some(&now), CauseStep::Gate)?;
                Ok(Some(GateStep::Ended))
            }
            Ok(Some(now)) if failed.is_none() || now.is_draft => {
                self.ctx.record(
                    self.run,
                    Event::PrSetDraft { pr: self.pr },
                    &self.cause("pr-set-draft"),
                )?;
                Ok(None)
            }
            Ok(found) => {
                let no_answer = |error: &RunError| {
                    matches!(
                        error,
                        RunError::Tracker(TrackerError::Other {
                            kind: OtherKind::NoAnswer,
                            ..
                        })
                    )
                };
                if let Some(error) = failed.filter(no_answer) {
                    return Err(error);
                }
                let what = if found.is_some() {
                    "it is not a draft"
                } else {
                    "it does not exist"
                };
                let stop = Stop::new(reported_but(self.pr, what));
                Ok(Some(self.stuck("pr-not-bound", stop)?))
            }
        }
    }

    /// Attempt `attempt` failed with `kind`: back to draft, then sent back while a retry is
    /// left and stuck when none is.
    fn fail_attempt(
        &self,
        attempt: u32,
        kind: Kind,
        pull: Option<PullRequest>,
        turn: Option<u64>,
    ) -> Result<GateStep, RunError> {
        let (seen, log) = self.fresh()?;
        let pull = match pull {
            Some(pull) => pull,
            None => self
                .ctx
                .tracker
                .pull_request(self.ctx.repo(), self.pr)?
                .ok_or_else(gone)?,
        };
        if let Some(step) = self.back_to_draft(&pull)? {
            return Ok(step);
        }
        let since = attempt - log.base_attempt;
        if u64::from(since) > self.retries() {
            let note = self.config_note(&seen, &log, attempt, kind, &pull)?;
            let (code, mut stop) = self.used_up(&seen, &log, attempt, kind, since)?;
            if note {
                stop.reason = format!("{}. {CONFIG_DIFFERS}", stop.reason);
            }
            return self.stuck(code, stop);
        }
        self.send_back(attempt, kind, turn)
    }

    /// The stuck path of an attempt that failed with no retry left.
    fn used_up(
        &self,
        seen: &Seen,
        log: &Log,
        attempt: u32,
        kind: Kind,
        since: u32,
    ) -> Result<(&'static str, Stop), RunError> {
        let failed_after = format!("the gate failed after {}", attempts(since));
        match kind {
            Kind::Command => {
                let (failure, how) = self.command_failure(log, attempt)?;
                let text = messages::failure_text(&failure);
                Ok((
                    "gate-retries-used-up",
                    Stop {
                        reason: format!(
                            "{failed_after}: {} failed ({how})",
                            gate::command_code(&failure.command)
                        ),
                        detail: Some(format!("{failed_after}\n\n{}", prepare_output_tail(&text))),
                        ..Stop::default()
                    },
                ))
            }
            Kind::Conflict => {
                let base = self.base(seen).to_owned();
                let text = messages::merge_conflict_text(&base, &[]);
                Ok((
                    "gate-retries-used-up",
                    Stop {
                        reason: format!(
                            "{failed_after}: the branch conflicts with the base branch {}",
                            sanitize(&base, false)
                        ),
                        detail: Some(format!("{failed_after}\n\n{}", prepare_output_tail(&text))),
                        ..Stop::default()
                    },
                ))
            }
            Kind::Checks => {
                let failed = seen.checks_failed.clone().ok_or_else(|| {
                    RunError::Invalid("the failed checks are not on record".into())
                })?;
                let list = self.failed_checks(log.is_ci(attempt), &failed.sha, &failed.failed);
                let text = messages::checks_failure_text(&failed.sha, &list);
                let prepared = prepare_output_tail(&text);
                Ok((
                    "checks-retries-used-up",
                    Stop {
                        reason: format!("the required checks failed after {}", attempts(since)),
                        session_text: (!prepared.is_empty()).then_some(prepared),
                        ..Stop::default()
                    },
                ))
            }
        }
    }

    /// The failing command of `attempt`'s gate as the gate's tail names it. With the tail
    /// naming none, the failure is the gate's commands as a whole and the output the whole tail.
    /// Both are read as [`Self::read_tail`] hides them.
    fn command_failure(
        &self,
        log: &Log,
        attempt: u32,
    ) -> Result<(CommandFailure, String), RunError> {
        let req = log
            .reqs
            .iter()
            .rev()
            .find(|req| req.attempt == attempt && req.ended.is_some())
            .ok_or_else(|| RunError::Invalid("the gate's verdict is not on record".into()))?;
        let (code, tail) = req.ended.clone().unwrap_or_default();
        match self.read_tail(code, &tail)? {
            (
                GateResult::Failed {
                    command,
                    how,
                    output,
                },
                commands,
            ) => Ok((
                CommandFailure {
                    command: command.unwrap_or_else(|| commands.join(" && ")),
                    ended: gate::ended(code),
                    output,
                    truncated: false,
                },
                how,
            )),
            _ => Err(RunError::Invalid("the gate did not fail".into())),
        }
    }

    /// The verdict of a gate that ended with `code` and left `tail`, and the commands it was
    /// read against. The tail and each command are first hidden by the tracker's hider, with
    /// the secrets the machine holds now: the ledger hid the tail when it was written, maybe
    /// before a secret was held, and hiding a hidden text changes nothing. A command that holds
    /// a secret is then found in the tail as the `***` the tail has in its place, and no secret
    /// reaches the failure's command or its output.
    ///
    /// A store that cannot be read is an error, and nothing is read: the hider then gives its
    /// placeholder for every text, and a verdict read from that would be recorded and sent for
    /// good with no command and no output in it. The next pass reads the verdict again.
    fn read_tail(&self, code: i32, tail: &str) -> Result<(GateResult, Vec<String>), RunError> {
        let hide = |text: &str| {
            let hidden = self.ctx.tracker.hide(text);
            if hidden == crate::secrets::HIDDEN_UNREADABLE && text != hidden {
                return Err(RunError::Invalid(
                    "the gate's verdict waits: the secret store could not be read".into(),
                ));
            }
            Ok(hidden)
        };
        let commands = self
            .commands()
            .iter()
            .map(|command| hide(command))
            .collect::<Result<Vec<_>, _>>()?;
        let tail = hide(tail)?;
        let result = gate::result(TerminalState::Exited, Some(code), &tail, &commands);
        Ok((result, commands))
    }

    /// The failed checks as the message names them: what is on record, with the result and link
    /// of the ones GitHub still shows failed.
    /// Read as the attempt was: by the Actions runs alone when it was gated in CI (`ci`).
    fn failed_checks(&self, ci: bool, sha: &str, recorded: &[CheckStatus]) -> Vec<FailedCheck> {
        let names: Vec<String> = recorded.iter().map(|check| check.name.clone()).collect();
        let live = self.read_checks(ci, sha, &names).unwrap_or_default();
        recorded
            .iter()
            .map(|check| {
                let now = live
                    .iter()
                    .find(|live| live.name == check.name && live.state == CheckState::Failed);
                let shown = now.unwrap_or(check);
                FailedCheck {
                    name: shown.name.clone(),
                    conclusion: shown.conclusion.clone(),
                    url: shown.url.clone(),
                }
            })
            .collect()
    }

    /// Whether the `.dw/config.yml` at the commit the failure is about differs from the default
    /// branch's.
    fn config_note(
        &self,
        seen: &Seen,
        log: &Log,
        attempt: u32,
        kind: Kind,
        pull: &PullRequest,
    ) -> Result<bool, RunError> {
        let sha = match kind {
            Kind::Command => log
                .reqs
                .iter()
                .rev()
                .find(|req| req.attempt == attempt)
                .map(|req| req.sha.clone())
                .unwrap_or_else(|| pull.head_sha.to_lowercase()),
            Kind::Checks => seen
                .checks_failed
                .as_ref()
                .map_or_else(|| pull.head_sha.to_lowercase(), |failed| failed.sha.clone()),
            Kind::Conflict => pull.head_sha.to_lowercase(),
        };
        let tracker = self.ctx.tracker;
        let repo = self.ctx.repo();
        let default = tracker.default_branch(repo)?;
        let tip = tracker.branch_tip(repo, &default)?;
        let default_text = tracker.file_at(repo, config::PATH, &tip)?;
        let at_head = match tracker.file_at(repo, config::PATH, &sha) {
            Ok(text) => Some(text),
            Err(TrackerError::NotFound { .. }) => None,
            Err(error) => return Err(error.into()),
        };
        Ok(gate::config_differs(&default_text, at_head.as_deref()))
    }

    fn failure_message(
        &self,
        seen: &Seen,
        log: &Log,
        attempt: u32,
        kind: Kind,
        pull: &PullRequest,
        room: Option<usize>,
    ) -> Result<Message, RunError> {
        let note = self.config_note(seen, log, attempt, kind, pull)?;
        let room = match room {
            Some(room) if note => room.saturating_sub(CONFIG_DIFFERS.len() + 2),
            Some(room) => room,
            None => BODY_LIMIT,
        };
        let message = match kind {
            Kind::Command => {
                let (failure, _) = self.command_failure(log, attempt)?;
                messages::gate_failed_within(&GateFailure::Command(failure), BODY_PATH, room)
            }
            Kind::Conflict => messages::gate_failed_within(
                &GateFailure::Conflict {
                    base: self.base(seen).to_owned(),
                    paths: vec![],
                },
                BODY_PATH,
                room,
            ),
            Kind::Checks => {
                let failed = seen.checks_failed.clone().ok_or_else(|| {
                    RunError::Invalid("the failed checks are not on record".into())
                })?;
                let list = self.failed_checks(log.is_ci(attempt), &failed.sha, &failed.failed);
                messages::check_failed(&failed.sha, &list, BODY_PATH)
            }
        };
        if note {
            return Ok(Message::new(
                message.line,
                format!("{}\n\n{CONFIG_DIFFERS}", message.body.unwrap_or_default()),
            ));
        }
        Ok(message)
    }

    fn taken_before_the_end(&self, attempt: u32, turn: u32) -> Result<GateStep, RunError> {
        self.record(
            Event::GateSentBack {
                attempt,
                run_ordinal: turn,
            },
            "gate-failed",
            attempt,
        )?;
        Ok(GateStep::SentBack { attempt })
    }

    fn owed_to_ended(&self, attempt: u32, state: SessionState) -> Result<GateStep, RunError> {
        let events = self.ctx.ledger.read(self.run)?;
        if interrupted_since_failing(&events, attempt) {
            return Ok(GateStep::NotReady);
        }
        let what = if state == SessionState::Finished {
            "finished"
        } else {
            "failed"
        };
        let step = resume::gate_failure_owed(self.ctx, self.run, attempt, what)?;
        resumed(attempt, step)
    }

    fn owed_after_a_send(&self, attempt: u32, sent_under: u32) -> Result<GateStep, RunError> {
        let events = self.ctx.ledger.read(self.run)?;
        if interrupted_since_failing(&events, attempt) {
            return Ok(GateStep::NotReady);
        }
        match resume::gate_failure_owed_after_a_send(self.ctx, self.run, attempt)? {
            None => self.taken_before_the_end(attempt, sent_under),
            Some(step) => resumed(attempt, step),
        }
    }

    /// The failure sent into the session once, under the turn it was decided on.
    fn send_back(&self, attempt: u32, kind: Kind, turn: Option<u64>) -> Result<GateStep, RunError> {
        let (seen, log) = self.fresh()?;
        // A session this pass ended, or gave up on, has nothing to take the failure.
        if log.session_done() {
            return self.stuck("session-ended", Stop::new(SESSION_ENDED));
        }
        let state = self.ctx.view.session_state(self.session);
        if let Some(state) = state.filter(|state| process_ended(*state)) {
            if !log.failing.contains_key(&attempt) {
                self.step(
                    &format!("{GATE_FAILING}{attempt} {}", kind.name()),
                    "gate-failing",
                    Some(attempt),
                )?;
            }
            return self.owed_to_ended(attempt, state);
        }
        if !state.is_some_and(can_take_a_message) {
            return Ok(GateStep::NotReady);
        }
        let ordinal = match seen.sending {
            Some(sending) if sending.attempt == attempt => sending.run_ordinal,
            _ => {
                let turn = turn.ok_or_else(|| {
                    RunError::Invalid("the session has no turn to send under".into())
                })?;
                u32::try_from(turn).unwrap_or(u32::MAX)
            }
        };
        let pull = self
            .ctx
            .tracker
            .pull_request(self.ctx.repo(), self.pr)?
            .ok_or_else(gone)?;
        let message = self.failure_message(&seen, &log, attempt, kind, &pull, None)?;
        let sending = seen
            .sending
            .is_some_and(|sending| sending.attempt == attempt && sending.run_ordinal == ordinal);
        if !sending {
            self.step(
                &format!("{GATE_FAILING}{attempt} {}", kind.name()),
                "gate-failing",
                Some(attempt),
            )?;
            self.step(
                &format!("{} {attempt} {ordinal}", GATE_SENDING),
                "gate-sending",
                Some(attempt),
            )?;
        }
        let (seen, _) = self.fresh()?;
        let mut at = self.at(&seen);
        let (_, actions) = transition(
            State::Building,
            &LifecycleEvent::GateFailed {
                output: message.body.clone().unwrap_or_default(),
            },
        )?;
        apply_actions(
            self.ctx,
            self.issue,
            &mut at,
            &actions,
            &self.cause("gate-failed"),
            &ActionPayload {
                send: Some(SendPayload {
                    message,
                    attempt,
                    run_ordinal: ordinal,
                }),
                ..ActionPayload::default()
            },
        )?;
        Ok(GateStep::SentBack { attempt })
    }

    // ----- a pass on record -----

    /// The pass is recorded: the required checks are waited for, then the pull request is made
    /// ready.
    fn after_pass(
        &self,
        seen: &Seen,
        log: &Log,
        pass: &PassRecord,
        state: Option<SessionState>,
        turn: Option<u64>,
    ) -> Result<GateStep, RunError> {
        // A pass gated in CI is read as it was decided, by the Actions runs alone, and finished
        // on a recorded read: with the required checks since dropped from the config, the
        // checks its own lines name are read.
        let ci = log.is_ci(pass.attempt);
        let required = match &self.ctx.config.required_checks {
            names if names.is_empty() && ci => &log.ci_passed_checks(pass.attempt),
            names => names,
        };
        let wanted = !required.is_empty() && seen.checks_passed.as_deref() != Some(&pass.sha);
        let pull = self.ctx.tracker.pull_request(self.ctx.repo(), self.pr)?;
        // The binding is not looked at again after a recorded pass, as in the runner (gating.ts,
        // `gate`); only a moved head is gated again (the spec's one departure here).
        let Some(pull) = pull.filter(|pull| pull.open) else {
            return self.finish_pass(pass, false);
        };
        // Nothing is finished on a head that was not gated, whoever marked the pull request
        // ready: it goes back to draft, the move is recorded and the new head is gated.
        let head = pull.head_sha.to_lowercase();
        if head != pass.sha {
            return self.head_moved(pass.attempt, &pull, log);
        }
        if !wanted {
            return self.finish_pass(pass, true);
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
                    && let Some(step) = self.ci_reread(seen, log, wait)?
                {
                    return Ok(step);
                }
                let lines = lines_of(failed_names(&checks));
                self.checks_failed(attempt, pull, state, turn, Some(read), &lines)
            }
            ChecksSay::Passed => {
                self.record(read, "required-checks-read", attempt)?;
                self.finish_pass(pass, true)
            }
            ChecksSay::Waiting => self.checks_pending(log, attempt, &checks, read),
        }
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
            return self.stuck("session-gone", Stop::new(SESSION_GONE));
        };
        if !process_ended(state) && (!can_take_a_message(state) || turn.is_none()) {
            return Ok(GateStep::NotReady);
        }
        if let Some(read) = read {
            self.record(read, "required-checks-failed", attempt)?;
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
        let cause = self.cause(GATE_PASSED).attempt(pass.attempt);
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
            self.step(
                &format!("{GATE_READY_MARKED}{}", pass.attempt),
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
        let count = usize::try_from(pass.count).unwrap_or(0);
        let results: Vec<CommandResult> = pass
            .lines
            .iter()
            .skip(pass.lines.len().saturating_sub(count))
            .map(|line| CommandResult {
                command: line.command.clone(),
                exit_code: line.exit_code,
                duration_ms: line.duration_ms,
            })
            .collect();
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
mod tests;
