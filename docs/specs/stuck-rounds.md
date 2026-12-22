# Stuck rounds

Product: Foundry. A change to P2's claim step: it counts an issue's recent stuck endings and skips the claim while they stand at a cap.

Status: approved by Tom on 2026-12-05, and being built (#1012). Drafted by GLM (a Hermes agent) from Tom's brief, against `main` at `d970650`. Revised over four council rounds the same day (Claude, Gemini, Grok, Sol, GLMu). The hold changed from converting the issue to `factory:needs-info` into a claim-time skip with the label untouched, the check became default-off, and the clock, config and notice rules were corrected against the code. All five seats ended with nothing blocking. After the merge in #1005, SR2, SR3 and SR6, the Goal's notice promise and the list of documents to change were corrected against the code at `95745db`. The claim-time skip, the default-off cap and the window and cap keys are unchanged; SR2's failed-read rule and SR6's memo refresh are new. See [docs/specs/README.md](README.md) for build status.

## Why

A run that ends `stuck` waits for a person while its issue keeps `factory:stuck` (P2). In practice the "person" is often a loop. Tom runs two outer loops as skills, "unblock factory issues" and "babysit PRs", which read wedged issues and set `factory:ready` again. The factory cannot tell a loop from a person, and this spec does not try to.

Nothing bounds the cycle the loops enable: a run wedges, the issue is set `factory:ready`, the factory claims it, and a new run wedges the same way. Each lap costs a run slot, a workspace, machine time and the loop's own tokens. The recent queue shows wedges repeating by class: a journal that carries a `StopFailure` into the next result (#1004), an API error parking a build session in the next pass (#979), a cut-short claimed run holding its slot (#950).

`gate_retries` bounds a gate's flakiness inside a run, and `interruption_resumes` bounds a fleet's flakiness around a run. Nothing bounds how many runs an issue may wedge across runs. This spec adds that bound at the one door every re-queue passes through: the claim step.

This is a rate limit per issue, not a latch. It bounds one issue's laps. It does not detect or group a fleet-wide wedge that strikes many issues; that is the digest's work (`unattended-work.md`).

## Goal

With `stuck_rounds` above 0, an issue that has ended stuck at least `stuck_rounds` times within `stuck_window_hours` is not claimed again until enough of those endings age out of the window. The factory says so on the issue at most once per hold, though a post whose response is lost can appear twice (SR9), and in its waiting list. Nothing anyone does to the labels starts a run while the count stands.

The rule the factory enforces: at each claim decision, it skips a ready issue that has `stuck_rounds` or more stuck endings inside the window. Endings already in the ledger can exceed that. Endings are counted together only when the newest is less than `stuck_window_hours` after the oldest, so a wedge every `L` hours reaches the cap when `(stuck_rounds - 1) * L < stuck_window_hours`. Choose the window so that `stuck_rounds - 1` of the loops' laps span less than it.

Exit criterion: on foundry, with the loops running and `stuck_rounds: 3` set for 7 days, with `stuck_window_hours` chosen from the loops' observed lap time:

- no issue is claimed while it has `stuck_rounds` or more stuck endings within `stuck_window_hours`;
- each hold is announced on the issue by a best-effort comment (SR9), keyed to its newest counted wedge, naming each counted wedge's attempt and time (each wedge's reason is in its own stuck comment); a failed notice never releases the hold;
- a held issue that still wears `factory:ready` becomes eligible for ordinary claiming, with no action by anyone, on the first pass that sees its count below the cap;
- on a project that does not set `stuck_rounds` above 0, nothing changes from today's behaviour;
- at least one hold formed during the trial, or no issue ended stuck 3 or more times across the 7 days. If neither, wedges repeat slower than the window catches: the trial is inconclusive, and the window is raised so that 2 observed laps span less than it. An issue at or above the cap that was claimed anyway fails the trial. Three endings with no re-ready after the third (the unblock loop's own guard parked it) is not a miss.

## Scope

In:

- Two `limits` keys in `.dw/config.yml`: `stuck_rounds` and `stuck_window_hours`.
- The count, derived from the finished-run memo, of an issue's runs that ended `stuck` within the window.
- The check in the claim step: at the cap the issue is skipped and waits with a reason. Its labels are not touched.
- The hold comment and its once-guard.

Out:

- Telling a person from a program. Both act through labels, so neither can release a hold. The levers a person has are listed under "Releasing a hold".
- A per-issue release or reset. It would need a signal only a person sends, which is new machinery. If one is wanted later, it is its own spec.
- A new label or lifecycle state. A held issue keeps `factory:ready`.
- Counting `needs-info` endings. A session's questions are already P2's polite form of stopping. Only `stuck` endings count.
- Exempting infra codes (`checks-timed-out`, `gate-could-not-run`, `turn-unreadable`). Each run's inner retries absorb transients before a run may end stuck, so a run that ends stuck anyway counts. Each run's stuck comment shows its reason, so a person can judge.
- Any change to how a run gates, gets stuck or retries. Those belong to P2, `ci-gate.md` and `gate-session.md`.
- Automatic recovery in `pass.rs` for the wedges themselves.
- The outer loops. They list `factory:stuck` and `factory:needs-info`, and a held issue wears neither, so they need no change.

## Decisions

| # | Question | Decision |
|---|---|---|
| SR1 | What counts as a wedge | A finished run of the issue whose outcome is `RunOutcome::Stuck`, from `memo.finished` in `crates/foundryd/src/factory/pass.rs`. `NeedsInfo` and `PrOpen` outcomes never count, and a `PrOpen` between wedges does not reset the count. A run the memo holds as unreadable (`None`) does not count |
| SR2 | A wedge's time | The `ms` of the run's newest `finished` event, the event `finishing()` already finds. `Done` gains that `ms` as an in-memory field. A store read that fails while `finishing()` looks for that event (`run_writers` or `run_events_by` returns an error, which `finishing()` today turns into `None` with `.ok()?`) leaves the wedge's time unread. `finishing()` tells a failed read apart from a read that succeeds. `see_finished` still keeps the run in `memo.finished` as it does today, so the finished and held-up lists are unchanged whatever `stuck_rounds` is, and it logs the failed read with the run's id, as `results_of` logs a held-up run's failed read. When `stuck_rounds` is above 0, a `Stuck` run whose time is unread counts as inside the window and does not age out, and each pass reads its time again until a read succeeds: `see_finished` skips a run already in the memo, so it re-reads a memo entry whose time is unread instead of skipping it. From then the run counts at its `ms` and ages out like any other. A read that fails on every pass keeps the wedge counted, visibly, in the log and as `time unknown` in the comment. With `stuck_rounds` 0 nothing is read again. (SR1's unreadable `None` entry is a different case and does not count.) `Done.at` stays the ordering it is today and is not a time. As with `limits.minutes`, timestamps measure durations and never order events; a machine with a wrong clock shifts a wedge's age |
| SR3 | The window | `stuck_window_hours`, default 24. A wedge is within the window when its `ms` is later than `now_ms`, or when `now_ms - wedge_ms < stuck_window_hours * 3_600_000`, where `now_ms` is the ledger's wall clock, `self.ledger.now_ms()`, as `Pass::results_of` already reads it (in tests, the wall clock injected with `Ledger::with_wall`). It is not the pass's `Clock`: `Clock::now` is the time since that clock's arbitrary start (`crates/foundryd/src/clock.rs`), so comparing it with a wedge's wall-clock `ms` would keep every wedge inside the window. The difference, the product and every time derived from them saturate, so no value the loader accepts can wrap. Nothing a person or loop does moves the window |
| SR4 | The cap | `stuck_rounds`, default `0`, which turns the whole check off. When it is above 0, an issue is held when its count is greater than or equal to `stuck_rounds`. The count can exceed the cap when the key is first set against a backlog or lowered; it is held just the same |
| SR5 | Which issues the check sees | The issues `Pass::claims` already lists, which are `factory:ready` only (`self.listing(State::Ready)`). An issue wearing `factory:stuck` or `factory:needs-info` is not listed. The check applies on the first pass after something sets `factory:ready` again, whoever set it |
| SR6 | Where the check sits | In `Pass::claims`, right after the `postponed` check and before [pool-pressure.md](pool-pressure.md)'s hold and any placement or `room` call. When `stuck_rounds` is above 0, `claims` first brings the finished-run memo up to date by calling `see_finished` with the runs it is given (`known`) as the unfinished set, once per pass, before the first stuck check. Today `see_finished` runs only inside `results_of`, after `claims`, so without that call a new lease holder's first pass, or a holder that regains the lease after another machine's runs finished, counts the wedges missing from its memo as 0 and claims an issue over the cap. After that call the count reads only the in-memory memo |
| SR7 | What the hold does | The issue is not claimed. It waits with the reason `held: N stuck endings in the last W hours (cap R); eligible from <UTC time>`, using the same `wait` as a postponed issue. It takes no run slot, the project is not marked waiting, and no machine is kept back. No label is written and no ledger event is appended. `eligible from` (`T`) is the time the count falls below `R` under the present keys: the time the `(N - R + 1)`th oldest counted wedge leaves the window. A wedge whose time is unread (SR2) does not leave while it stays unread, so `T` is taken over the counted wedges that have an `ms`: the exit of the `(N - R + 1)`th oldest of them. When fewer than `N - R + 1` counted wedges have an `ms`, or `T` cannot be rendered, the reason reads `does not age out under the present settings` instead. The hold is recomputed from the memo every pass, so a change to either key changes the waiting reason on the next pass |
| SR8 | The hold comment | Text under "The hold comment" below, then one line per counted wedge in attempt order: attempt number and UTC time from SR2's `ms`. A wedge whose time is unread shows `time unknown`. No reason is copied: the stuck event's reason can hold detail the stuck comment keeps off GitHub (a `pr-not-bound` stop's branch name), and each wedge's own stuck comment already gives its public reason. It ends with the hidden marker `<!-- foundry:held <newest counted attempt> -->`. It is a new comment, not an edit of the status comment (`upsert_status_comment`), because an edit notifies nobody. It is a snapshot: if the keys change while the hold stands, the waiting reason is the live one |
| SR9 | Posted once | Best effort, once per issue and newest counted attempt. Before posting, the coordinator reads the issue's comments and posts only when none of the factory's own comments (`is_own_comment`) carries that marker, matching the attempt as a whole token. The marker counts only as a line of its own in a comment that opens with the hold comment's first words, so a stuck or questions comment that quotes session text holding the marker does not count. The lease holder remembers in memory, per issue and attempt, a post that returned success or a read that found the marker; after that it reads no more comments for that key during its lease. A failed read or post stores nothing, leaves the issue held, lets the pass go on to other issues, and is tried again next pass, starting with a fresh read. A comment that hiding would leave without its marker (the secret store unreadable) is not posted and counts as a failed post. A post whose response is lost can still appear twice; that is accepted. A later hold whose newest counted attempt is different posts its own comment |
| SR10 | The config keys | `limits.stuck_rounds` (integer, at least 0) and `limits.stuck_window_hours` (integer, at least 1), read with the other `limits` keys from the default branch and re-read when its head moves. A missing key takes its default. A value that is not an integer or is below its minimum is a config error in the existing check order, and the project idles with an attention item, as for every other `limits` key. Older builds ignore both keys, as they ignore any unknown `limits` key (`project_ignores_the_needs_info_limits_an_older_version_read`) |
| SR11 | No new records, no wire change | The count comes from the memo the lease holder already builds from synced records. The only new data is in memory: `Done`'s `ms` and the lease holder's set of confirmed hold markers. The comment uses the write path the stuck and needs-info endings already use. No `*_SINCE` constant, no `PROTOCOL` bump, no new table, no new label |
| SR12 | Many issues, one cause | Each issue is counted alone. A fleet wedge that strikes ten issues holds ten issues and posts ten comments. Grouping by cause is the digest's work |

## The hold comment

> The factory is holding this issue: its runs have ended stuck `N` times in the last `W` hours, and this project's `stuck_rounds` is `R`. It will not be claimed until fewer than `R` of those endings are inside the window; under the present settings that happens at `T` (UTC). Setting `factory:ready` does not release it. If you fix the cause, it can be claimed again from `T`. To act sooner, close the issue, take the work over by hand, set `stuck_rounds` to 0, raise it past the count, or shorten `stuck_window_hours`.

`N`, `W`, `R` and `T` are as in SR7. `W` is always printed. When SR7 gives no `T`, the clause after the semicolon reads "under the present settings it does not age out", and the "If you fix the cause" sentence is left out.

## Releasing a hold

A held issue that still wears `factory:ready` becomes eligible for ordinary claiming on the first pass that sees its count below `stuck_rounds`, with nothing to unset. Pool pressure and placement then apply as to any ready issue. If the cause was fixed, that run goes ahead as usual. If not, it wedges again and the count climbs back to the cap. So an untended issue's next claim always waits until fewer than `stuck_rounds` of its stuck endings are inside the window, whatever pace the loops run at. Several wedges can leave the window together, so it is not one run per window. Runs that end `needs-info` or open a pull request are not bounded here.

A person's other levers are closing the issue, taking the work over outside the factory, or changing the project's keys: setting `stuck_rounds: 0`, raising `stuck_rounds` past the count, or shortening `stuck_window_hours`. Lowering `stuck_rounds` only holds more. After a fleet-wide wedge is fixed, the held issues wait out their windows unless the operator sets `stuck_rounds: 0` on the default branch and leaves it there until ordinary passes have claimed the held issues as capacity allows, then restores it. Restoring it earlier puts the ones still waiting back on hold. Runs already claimed are unaffected. This is the price of having no per-issue release.

## How it works

At its post-`postponed` checkpoint, the claim step takes the issue's finished runs from the memo, keeps the `Stuck` ones within the window, and compares the count with `stuck_rounds`. Under the cap, the claim proceeds as it does today. At or over the cap, the issue waits with SR7's reason and SR9 decides whether to post the comment.

Because the hold is a wait in the claim step and nothing else, everything around it keeps its shape:

- No run slot, workspace or machine is spent on a held issue, and no machine is kept back for it.
- No label is written. A loop that sets `factory:ready` on a held issue changes nothing: the label is already there or becomes so, and the next pass skips the issue again. The re-label costs the factory no write and no run.
- The count rises only when runs run, so re-labelling alone never makes a hold longer.
- The hold forms on the pass after something sets `factory:ready` again, so the loop still works the issue's last stuck ending once before the hold bites.
- A run claimed before its issue reached the cap finishes as P2 runs it. Feedback rounds, gates, resumes asked on the card and schedules do not consult the count.
- A stuck run resumed as attempt N+1 ([P2-factory.md](P2-factory.md), step 4) is a run of its own. A resume an instructor's comment asks for consults the count: while the issue is at its cap nothing starts, and the first comment after the stuck ending gets the hold's comment, once per stuck ending. The comment stays unused, so it can ask once the hold lifts. Resume on the card is a person's explicit act and does not consult the count. When the resumed attempt ends stuck, `session-failed-at-launch` included, that ending counts as one more.

## Changes to other documents

- `docs/specs/P2-factory.md`, the paragraph that names the limits: "`limits` with `minutes`, `gate_retries`, `checks_minutes` and `interruption_resumes`" becomes "`limits` with `minutes`, `gate_retries`, `checks_minutes`, `interruption_resumes`, `review_rounds`, and `stuck_rounds` with `stuck_window_hours` (`docs/specs/stuck-rounds.md`)". (`review_rounds` is already read by the code and missing from that sentence.)
- `docs/guide/`, the factory section, gains: "With `limits.stuck_rounds` set above 0, an issue whose runs have ended stuck that many times within `stuck_window_hours` (default 24) is not claimed. It keeps `factory:ready`, carries a comment listing the wedges, and becomes eligible for ordinary claiming once enough of them age out. Setting `factory:ready` does not release it."
- `docs/install.md`, the sentence that lists the optional `limits` keys: "`limits` may also set `minutes` (180 by default), `checks_minutes` (30) and `interruption_resumes` (2)" becomes "`limits` may also set `minutes` (180 by default), `checks_minutes` (30), `interruption_resumes` (2), and `stuck_rounds` (0, off) with `stuck_window_hours` (24) (`docs/specs/stuck-rounds.md`)".
- `docs/specs/README.md`: a row for this spec.

## Testing

- **Count:** with the ledger's injected wall clock (`Ledger::with_wall`), not `FakeClock`, stuck endings of one issue at growing times. The count keeps exactly the endings within the window, and an ending drops out once its age reaches the window. Endings of other issues never count. `NeedsInfo` and `PrOpen` endings never count, and a `PrOpen` between two wedges does not reset the count. A wedge with a future `ms` counts. An unreadable memo entry does not count. A `Stuck` run whose time is unread counts, does not age out, shows `time unknown`, and makes `T` read `does not age out under the present settings` when `T` depends on it. A store read that fails once while `finishing()` looks for a `Stuck` run's `finished` event keeps the run in the memo and the finished list, logs the failure, and counts the run with its time unread on that pass; on the next pass the read succeeds and the run counts at its `ms`, aging out like any other. A read that fails on every pass keeps the run counted and logged each pass. With `stuck_rounds` 0, a failed read leaves the finished and held-up lists as today, is logged, and is not read again.
- **The hold:** at the cap, the claim step claims nothing and the issue waits with SR7's reason and `eligible from` time. No run slot, workspace or machine is spent, no `room` or placement call is made, the project is not marked waiting, no machine is kept back, and no label is written. Below the cap, claiming is unchanged from today. Above the cap (the key first set against a backlog of 5 wedges with `R` 3), the issue is held just the same, the comment's `N` reads 5, and `eligible from` is the window exit of the 3rd oldest counted wedge.
- **Release:** when enough counted wedges age out that the count falls below the cap, the next pass treats the issue as an ordinary ready issue with no one re-labelling it: it is claimed when a slot and machine are free, and waits for capacity as usual when not. Raising `stuck_rounds` past the count, or setting it to 0, releases it on the next pass.
- **Re-label:** setting `factory:ready` on a held issue every pass starts no run and writes no label.
- **Once per wedge:** a second pass posts no second comment and reads no comments. A new lease holder reads the comments once and finds the marker. A marker in a comment by another login does not count, and `held 3` does not match `held 30`. A failed read stores nothing, leaves the issue held, and the next pass reads again. A post whose response is lost is followed by a fresh read next pass, which finds it. A new wedge after release makes a new newest attempt, and its hold posts one new comment.
- **Comment:** lines are in attempt order, each with attempt and UTC time, and no reason: a stuck reason that holds a `pr-not-bound` branch name does not reach the comment.
- **Window arithmetic:** on the ledger's injected wall clock, a future wedge counts; a very large `stuck_window_hours` saturates and does not panic, and the waiting reason still renders: a UTC `eligible from`, or SR7's fallback when the time is out of the formatter's range. With wedges `[t1, t2, unread, t4, t5]` and `R` 3, `T` is `t4`'s exit.
- **Config:** both keys take their defaults when absent. `stuck_rounds: -1`, `stuck_window_hours: 0` and non-integers are config errors in check order and leave the project idle. `stuck_rounds: 0` skips the check entirely, with no memo scan and no comment read.
- **Restart:** a coordinator that takes over mid-window derives the same count from synced records alone. Its first pass after the takeover, starting from an empty memo, derives in its claim step the same count as the holder before it and holds the issue, with no earlier pass having run `results_of`. A holder that regains the lease after another machine's runs ended stuck counts those runs on its first pass.

## Acceptance criteria

1. With `stuck_rounds` set to `R > 0`, an issue with `R` or more stuck endings within the window is never claimed, whatever its labels.
2. A held issue gets a best-effort hold comment for its newest counted wedge. A failed notice leaves the hold in force, and a confirmed marker stops further posts for that wedge. Re-labelling it adds no comment, no label write and no run.
3. A held issue still wearing `factory:ready` is eligible for ordinary claiming on the first pass that sees its count below `R`, with no action by anyone.
4. With `stuck_rounds` unset or 0, claiming, labels and comments are unchanged from today.

## Risks

- **Flaky infrastructure fills the cap.** A project whose gate or network wedges runs for real reasons will see holds that feel like false arrests. The mitigation is visibility, not exemption: each run's stuck comment shows its reason, the window is short by default, and the key is off unless a project sets it.
- **A fixed cause still waits.** After a fleet-wide wedge is fixed, every held issue waits until enough of its wedges age out to bring its count below `R`. With the default window that is at most about 24 hours (longer for wedges stamped in the future by a fast clock, and for as long as a wedge's time stays unread), unless the operator uses the project-wide release under "Releasing a hold".
- **Slow wedges never hold.** Wedges spaced `stuck_window_hours / (stuck_rounds - 1)` or further apart never reach the cap: 12 hours at 3 and 24. With `stuck_rounds: 1`, a single wedge inside the window holds. The trial's exit criterion checks for this.
- **An untended carousel posts a comment per hold.** Each new wedge after a release makes a new newest attempt, and its hold posts its own comment.
- **A held issue looks claimable on GitHub.** It wears `factory:ready`. The hold comment and the waiting reason in Foundry's status are the only markers.
- **A hard issue keeps a trickle of runs.** Once the check is on, an untended issue ends stuck at most `stuck_rounds` times in any window (a backlog can already exceed it). That is the bound this spec buys: a rate, not a stop.
- **Needs-info laps are not bounded here.** A session that asks, a loop that answers, and a session that asks again is outside this count. The unblock loop's own answered-again guard is today's only brake. Counting `NeedsInfo` endings would be a one-line change to SR1 if the trial shows it is needed.
- **`unattended-work.md` is not yet built.** Its digest would list holds. Until then, the comment and the waiting reason carry the whole notice.
