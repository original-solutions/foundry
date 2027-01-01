# Unattended work

Product: Foundry. A change to P4's scheduled tasks, and the rules for factory runs and scheduled sessions that run while nobody watches.

Status: approved by Tom 2026-12-20 (by merging #1977), version 5. Reviewed by council. Claude, Gemini, Grok, Astra and GLMu reviewed it over four rounds; all five said version 5 is ready to approve, with no blocker, and picked option A for each of the five open questions. Drafted by Claude from Tom's brief on 2026-12-05, against `main` at `6ebf287`; refreshed against `main` at `e6361f200`. See [docs/specs/README.md](README.md) for build status.

Version 2 changes (a refresh against `main` at `e6361f200`, before council review): every file, function, route and setting the spec names was checked and still exists. P4 schedules are now changeable (`ChangeSchedule`, from `SCHEDULE_CHANGES_SINCE`), so U3 lets the Change edit take the limit, on #1877's pattern for `effort` (Open question 1). An interrupted turn posts no hook (`docs/claude-code-contract.md`, gap 1), so Foundry could never see a parked session go idle: `park` is cut, `stop` is the default, and a stopped scheduled session comes back through Resume ([settled-sessions.md](settled-sessions.md), built) (Open question 2). B7 says that Foundry passes no `--permission-mode`, so the machine's own Claude Code mode decides which calls prompt (Open question 3). The session record's `transcript` already exists, set from `UserPromptSubmit` for every session a person or a schedule prompted, so U11 adds nothing to the record, and `cleanupPeriodDays` is dropped (Open question 4). The trail drops `tool_calls`, which P1 does not count, and names Claude Code's `idle` state as the code does, not "ready". [one-director.md](one-director.md) M6's `director_token_missing` is built (#1916). A schedule that fires while every machine is paused ([settings-clarity.md](settings-clarity.md), SC10) or full waits, and the digest says so. [session-permissions.md](session-permissions.md) (council-reviewed, issues #1951 to #1954) leaves scheduled sessions to B7 (SP10). [scoped-session-credentials.md](scoped-session-credentials.md) (pending, #1957) is named under Risks. `AWAY_SINCE` chains after the raisers that land before it.

Version 3 changes (council round 1, five seats): the limit applies while the session's `prompts` count is still Foundry's one, not until its first `idle`, which `SessionStart` sets before any prompt; it stops a session that is working, waiting at a prompt or stuck, with no "resumed" path (Open question 5); `started` records the limit, `over_limit` the limit applied, and `fired` the schedule's name, so History survives an edit or a removal; the item clears on Resume, a person's prompt or archive; a scheduled `Want` goes only to a machine that speaks `AWAY_SINCE` (since then `SCHEDULED_STARTS_SINCE`, U2). The webhook posts only kinds with a synced raise time, so `gate_infra` and `director_token_missing` leave U8's list. Factory sessions record no transcript, and the Goal, Scope and "What did it do" now say so. The digest lists slots by any trail event after `from`, calls a fired slot that has not started "not started" rather than waiting, and lists SR7 holds as they stand now, from the factory status. B7 and acceptance criterion 5 say what Foundry starts, not what a session can never do, and the note under the bounds says what binds a session holding `GH_TOKEN`. The attention states name a slot waiting for a machine, a failed placement and an offline machine. The clock paragraph says the age counts time asleep.

Version 4 changes (council round 2, five seats): P1 counts prompts and turns only for factory sessions (`sessions/turns.rs`), so the owner counts a scheduled session's prompts itself and writes `first_prompt` and then `prompted` in the trail, which is what lifts the limit, and the trail and digest drop turns; a person's prompt also ends any pending stop tries, before and after adoption; after three failed tries the owner writes `stop_failed`, so every machine shows "could not stop it"; the `Want` carries the limit at firing, so a schedule removed before placement still has one; a resumed session has no `origin` and no limit. The attention table says where a waiting slot, a failed placement and an offline machine show, and that `notify`'s item sits beside the session's state; the diagram gains the stop of a waiting session. The exit criterion's webhook line is scoped to the kinds U8 posts, items that stood 30 seconds, and a receiver that answers. `away_post` keeps `retry_at`, so a new coordinator honours `Retry-After`. U9 names the attention list and the factory status as inputs beside the synced records. B6 covers the default branch only and says so; B7 is titled by what Foundry starts; B8 names its exceptions; the bounds note says a ruleset does not stop a session merging its own gated pull request. The webhook digest is cut past 4 KB with a count, and nothing is posted before `away` is saved. AC1 allows the 30-second check. The guide says existing schedules read as 120 minutes and `stop`. C follows B, since both edit `raise.rs` and `attention.rs`.

Version 5 changes (council round 3, five seats): B6's ruleset requires every change to the default branch to come through a pull request with the gate's checks passed, so a direct push of a checked commit is blocked too. The webhook says delivery is best effort: a handover before records sync can repeat a post or a try, and an item the coordinator never saw is not posted; the exit criterion says the same. The digest lists runs a person merged after `from` under **Merged**. A scheduled session that ends on its own under `notify` is Done, with its item beside it. Needs you now reads the calling machine's attention list, as U9 says.

Changed 2026-12-28, after version 5 (Tom decided that every session on Foundry runs unattended; #2406): a scheduled session runs without asking for permission. B7 is replaced, Open question 3 is settled again, and the sentences that said a scheduled session's permission prompt waits for a person now say it is refused.

## Why

Two kinds of work in Foundry start with nobody at the keyboard:

- **Factory runs.** P2 builds every ready issue into a pull request on its own. That is what "dark factory" means.
- **Scheduled sessions.** P4's goal says "No browser needs to be open and nobody needs to be at the keyboard". A schedule fires at 02:00, and the placement queue starts an ordinary session on the schedule's prompt.

Foundry's own rule says otherwise. `AGENTS.md` says "A session on a fleet machine is a terminal a person can open, never a headless agent", and P1's D5 says "A session Tom cannot open and look at does not exist". Both are true of every session: each one can be opened. Neither says who answers for a session that nobody opens. (The brief puts this promise in `README.md`. It is in `AGENTS.md` and P1. `README.md` says only that a person "can then see what each agent is doing and what it is waiting for".)

For factory runs, much of that answer already exists:

- `limits.minutes` time-boxes a run, and a run that overruns ends `factory:stuck` with a reason posted;
- the attention list raises "Run stuck", "Run needs info" and "Gate could not run";
- every step is a `run_event` in the ledger;
- the factory never merges unasked and never closes an issue. A person may merge a gated run's pull request from the Flow board. There are two exceptions. [council.md](council.md) CN8 is one: a project with `review: council` and `autonomy: merge` on its default branch, after CN11's evidence. A project's merge queue is the other ([merge-queue.md](merge-queue.md)): on `auto` it merges a pull request whose own head passed the gate and the required checks and that nothing holds, and on `press` only one a person pressed for. It does not test how pull requests work together before it merges them.

For scheduled sessions, almost none of it exists:

- a scheduled session has no time box;
- nothing marks it as scheduled (P4 left that out);
- its questions wait for a person who may be asleep (so did its permission prompts, until B7 changed on 2026-12-28);
- when its terminal is closed, nothing says what it did;
- P4 also left notifications out.

The browser's "While you were away" card (`web/src/Away.tsx`) lists only sessions, and only for a browser that was open before.

So the question "who owns the run that wedged at 2am?" has an answer for the factory, spread across four specs, and none for schedules. This spec gives both one answer: the person who reads the morning digest owns what it lists. Foundry bounds what that work may do until then.

## Goal

Every piece of work that started while nobody watched is in exactly one attention state. Each state shows in a fixed place. Bounds stop the work from spending or changing anything a person would not approve. When the person comes back, one digest lists what needs them, most urgent first.

Exit criterion: over two weeks on Tom's fleet, with at least one nightly schedule and the factory on:

- each morning, the digest lists every scheduled slot with a trail event overnight, and every factory run that went stuck or ended overnight, or that reached `factory:pr-open` overnight and is still ready for review (see "The digest");
- no scheduled session runs past its limit without being stopped, unless its schedule says only to tell, a person prompted it, or its item says it could not be stopped;
- every item of a kind U8 posts that stood on the acting coordinator's attention list for at least 30 seconds reaches the webhook within 15 minutes of its raise, while the webhook answers `2xx` and the owning machine's records reach the coordinator;
- for each item in the digest, a person can answer "what did it do and why" from Foundry, and for a scheduled session from the transcript it points to, without asking anyone.

## Scope

In:

- The attention states, their transitions, and where each shows.
- A time limit for each schedule, and what happens when a session overruns it.
- A webhook, held as a secret, that the acting coordinator posts items and the digest to.
- The morning digest, in the browser and through the webhook.
- The bounds: what unattended work never does without a person.
- A lifecycle trail for each scheduled session, which keeps the pointer to its Claude Code transcript.
- The wording changes that make P4, `AGENTS.md` and `README.md` agree.

Out:

- Any change to how a factory run gates, gets stuck or retries. Those are P2's, `ci-gate.md`'s and `gate-session.md`'s.
- Merging, except under [council.md](council.md) CN8 and by a project's merge queue ([merge-queue.md](merge-queue.md)). Otherwise unattended work never merges at any size or confidence (B1). A size threshold alone was considered and rejected here; council.md's conditions, checked in code after shadow evidence (CN11), are what replace it for a project that turns them on.
- Storing message history. The trail holds lifecycle events and a path to Claude Code's transcript, never text from it.
- Mobile push, email, or a hosted relay. The webhook is the one outside channel. A person can point it at anything that takes a JSON post.
- Paging escalation, on-call rotation, or acknowledgement. The digest's reader owns it.

## Attention states

Each piece of unattended work is in one state at a time.

| State | Factory run, from today's states | Scheduled session | Where it shows |
|---|---|---|---|
| Progressing | `triage` or `building` with its session at work; a gate running | fired and not yet started (waiting for a machine), starting, or working | its card in its lane on the board. No item, apart from `placement_waiting` on the machine whose queue holds a slot for 5 minutes |
| Blocked on a person | the run asked questions: "Run needs info". A factory session cannot block on a permission prompt: its `PermissionRequest` hook refuses every call (P2 G12) | a question: "Session waiting for you". It cannot block on a permission prompt either: its own `PermissionRequest` hook refuses the call (B7) | **Need you**, and the webhook |
| Blocked on CI | the gate waits for `required_checks`, up to `checks_minutes` (`ci-gate.md`) | does not apply | its card in the gate lane, with what it waits for. No item until the wait ends stuck as `checks-timed-out` |
| Wedged | `factory:stuck`, any code (`time-limit`, `checks-timed-out`, `gate-could-not-run`, `review-rounds-spent`, `turn-unreadable` and the rest): "Run stuck" | P1's "Session stuck" (10 minutes with no hook and no output, `STUCK_AFTER`), "Session failed", its machine offline ("Machine offline"), its placement failed (`place_failed`), or stopped at its limit while its item stands | **Need you**, and the webhook for the kinds U8 posts. A failed placement shows in the digest and History only, and an offline machine only as "Machine offline" |
| Awaiting merge | `factory:pr-open`: the pull request is ready and gated | does not apply. A scheduled session that opened a pull request leaves it to the repo's own rules | the Flow board's **Ready for merge** column, and the digest. No item |
| Done | ended: merged, or closed by a person | ended on its own (a `notify` item may still stand beside it), ended with no item standing, or `idle` after its first turn with nothing waiting | the digest only |

Under `notify`, "Scheduled session over its limit" is an item beside the session's own state, not a state of its own.

```mermaid
stateDiagram-v2
  [*] --> Progressing: claim, or a schedule fires
  Progressing --> BlockedOnPerson: question
  BlockedOnPerson --> Progressing: a person answers
  BlockedOnPerson --> Wedged: stopped at its time limit
  Progressing --> BlockedOnCI: run reports its pull request
  BlockedOnCI --> Progressing: a check fails and is sent back
  BlockedOnCI --> AwaitingMerge: gated and marked ready
  BlockedOnCI --> Wedged: checks-timed-out
  Progressing --> Wedged: stuck, failed, or stopped at its time limit
  Wedged --> Progressing: a person retries or resumes
  AwaitingMerge --> Progressing: a feedback round
  AwaitingMerge --> Done: a person merges or closes, or the factory merges (council.md, CN8)
  Progressing --> Done: a scheduled session goes idle at the end
```

No state is new to the board. The states name what P1 and P2 already show. This spec adds the scheduled session's limit, the webhook and the digest.

## Decisions

| # | Question | Decision |
|---|---|---|
| U1 | Who owns unattended work | The reader of the digest. Foundry raises each item. Nobody is paged, and nothing is acknowledged. A person who opens Foundry after a night away sees the digest first |
| U2 | How a scheduled session is known | Its P1 session record gains `origin: Option<Origin>`, with `Origin::Scheduled { schedule: ScheduleId, slot: EpochMs }`, `#[serde(default)]`, set by the placement queue from the `Want` that `fire_due` (`schedule.rs`) hands it, which gains `origin` and the schedule's `limit_minutes` and `on_limit` when it fired. A session from New task has none, and neither does one a Resume starts, so a resumed session has no limit. A scheduled `Want` goes only to a machine whose link speaks `SCHEDULED_STARTS_SINCE`: a build that speaks only `AWAY_SINCE` has the settings, but its start route refuses an origin. So the session's owner knows its limit; while no such machine can take it, it waits as any placement does |
| U3 | A scheduled session's time limit | `Schedule.limit_minutes`, 1 to 1440, default 120, counted on the owning machine's sleep-counting clock from the session's start. Set when the schedule is made, and changed by P4's Change edit (`ChangeSchedule`), which takes optional `limit_minutes` and `on_limit` as #1877 has it take `effort`: a missing one keeps the stored value. A Change carrying either is refused below `AWAY_SINCE`, and an older sender's Change keeps both. The owner reads the limit from the schedule at each check, so a change also applies to a session already running; a schedule removed since gives the limit its `started` event recorded from the `Want` (see "The time limit") |
| U4 | What the limit does | `Schedule.on_limit`, `stop` or `notify`, default `stop`. `stop` ends the session, whether it is working, waiting for a person or stuck, and raises "Scheduled session over its limit". `notify` raises the same item and lets it run. A session a person has prompted is theirs, and the limit no longer applies |
| U5 | Who enforces it | The machine that owns the session, from its own record and its own clock. No other machine acts on it |
| U6 | What `stop` leaves | The owner closes the session's terminal with `Inner::close_on_purpose`, as a factory session's own end does: it closes the terminal and marks the end as on purpose, so the session ends `finished`. P1's close route (`POST /api/terminals/{id}/close`) and an archive end a session outside the factory the same way ([ADR 0169](../adr/0169-a-close-or-an-archive-ends-a-persons-session-as-finished.md)). `POST /api/sessions/{id}/stop` is not this stop: it stops only a Vims session. Its workspace stays until the tidy archives it. It got a prompt, so it settles ([settled-sessions.md](settled-sessions.md), built): for 7 days, **Resume** opens its conversation in a new terminal in the same folder, restoring an archived worktree from its branch (S8). That is how a person carries on a session the limit stopped. An interrupt by Escape was considered and cut: an interrupted turn posts none of the hooks Foundry reads (`docs/claude-code-contract.md`, "Gaps this leaves in `sessions`", 1), so Foundry could not see the session come to rest, and it would turn stuck after `STUCK_AFTER` |
| U7 | The outside channel | One webhook, the secret `notify-webhook`, stored on any machine through P3's secrets route. Only the acting coordinator posts, so the fleet posts each item once. A coordinator without the secret posts nothing, and Settings says which machines hold it |
| U8 | What goes to the webhook | Each item of the kinds named in the fleet's `away.notify`, posted once when it is raised. The kinds that can be named, all on by default: `session_waiting`, `session_stuck` and `session_failed` for scheduled sessions only, `run_stuck`, `run_needs_info`, and the new `scheduled_over_limit`. Each has a synced raise time (see "The webhook"). Other kinds, such as `gate_infra`, `director_token_missing` ([one-director.md](one-director.md), M6, built in #1916) and each machine's own `placement_waiting` and `gateway_unhealthy`, have none and are never posted; they stay in Need you and the digest. An item raised more than 89 days ago is not posted, even if it never was: the `away_post` record that remembers its delivery is kept 90 days (U13), so past that a delivered raise would look new and go out twice, and the day less covers a difference between two machines' clocks. It stays in Need you and the digest. Plus the digest, once a day at `away.digest_at` in `away.zone`. A merge the factory makes under [council.md](council.md) CN8 raises no item of its own. The digest lists it under **Merged by the factory** ("The digest", item 3). |
| U9 | Where the digest comes from | One function, `digest::since(store, attention, status, from)`, which reads synced records, the attention list of the machine that calls it, and the factory status that machine already holds. The browser asks `GET /api/digest?since=<ms>` of the machine it is connected to, whose Needs you now is its own Need you; the coordinator's daily post calls the same function with its own list |
| U10 | The trail of a scheduled session | `schedule_event` records: append-only, one writer each, keyed by schedule, slot, writer machine and that writer's sequence (ADR 0006's rule for factory records). Kept 90 days |
| U11 | The transcript | The P1 session record's `transcript`, which exists today: `sessions/hooks.rs` writes it from the `transcript_path` of each `UserPromptSubmit` in a session that is not a factory session, and Foundry's own first prompt to a scheduled session is one. It is a path on the owning machine, never its contents. Foundry does not change how long Claude Code keeps it (`cleanupPeriodDays`, 30 days by default, as [settled-sessions.md](settled-sessions.md) S2 says). The trail outlives it, and a transcript that is gone is shown as gone |
| U12 | The new settings | `Schedule.limit_minutes`, `Schedule.on_limit`, the two `ChangeSchedule` fields, and the fleet `away` key take a constant, `AWAY_SINCE`, `PROTOCOL + 1` on the day it is built. It chains after whichever raisers land before it, such as #1877's `SCHEDULE_EFFORT_SINCE`, council.md's, and session-permissions' `SANDBOX_SINCE` (#1953). `away` is its own shared-settings key with its own `seen`, as P4's schedules are. The new session record field, `origin`, needs no constant |
| U13 | What remembers a post | `away_post` records, synced like `schedule_event` and gated by `AWAY_SINCE`: append-only, written by the coordinator that posted, keyed by writer and sequence. One is `{ writer, seq, at, post, delivered, retry_at }`, where `post` is `Digest { slot }` or `Item { item, raised_at }`, `delivered` is whether that try got a `2xx`, and `retry_at` is when the next try may go, from the back-off or the receiver's `Retry-After`, so a coordinator that takes over honours it. Every try writes one. Kept 90 days. Nothing about what was posted lives only in a coordinator's memory |

## The bounds

What unattended work never does without a person. Each bound names what holds it, so none is a promise that nothing enforces.

| # | Never | Held by |
|---|---|---|
| B1 | Merges a pull request unasked | Foundry's code: `factory.autonomy` accepts `pr` and `merge` (`factory/config.rs`). `merge` without `review: council` loads as `pr` with a note, and the factory merges on its own on two paths only: [council.md](council.md) CN8, after CN11's evidence, and a project's merge queue ([merge-queue.md](merge-queue.md)), once a person has turned it on. The one merge call is `POST /api/factory/runs/{id}/merge`, pinned to the commit the gate passed on. No factory path sends it: the Flow board sends it when a person presses `Merge` on a Ready for merge card and confirms it (`flow-board.md`). The route checks the run, not who calls it, so any caller that reaches the daemon's API (its Tailscale address or localhost) can make the same merge; the confirm dialog guards only the board's press. `gate-session.md`: "A person merges it, on GitHub or from the Flow board, or closes the issue". No size or confidence threshold changes this. The merge under CN8 does not go through that route: the coordinator calls GitHub itself, `PUT /repos/{owner}/{repo}/pulls/{n}/merge`, pinned to the commit the council reviewed (CN9) |
| B2 | Closes an issue | Foundry's code: the factory moves labels and comments, and closes nothing. `gate-session.md`, as B1 |
| B3 | Marks a pull request ready, or moves it to `factory:pr-open`, before it is gated | `ci-gate.md` and `gate-session.md`: ready only once every gate has passed on one commit |
| B4 | Runs pull request code beside a GitHub token | P2 G5, P2c V6: the gate's terminal gets no token |
| B5 | Changes what gates it | `ci-gate.md` C2: a change under `.github/` is gated locally with the default branch's commands. The gate reads `provision` and `gate` from the default branch's `.dw/config.yml`, so a change to the file in the pull request has no effect (`gating.rs`, `CONFIG_DIFFERS`) |
| B6 | Force-pushes to, or pushes straight to, the default branch | The repo's own rules on GitHub. A build session holds `GH_TOKEN` for the project's login, and Foundry cannot stop a session from using it. So the requirement is put on the repo: [`docs/install.md`](../install.md), "Set up the factory", gains that the default branch must have a ruleset that blocks force pushes and requires every change to come through a pull request with the gate's checks passed, with no bypass for the factory's login, set before the project's factory is turned on. The ruleset can require the gate only where the gate runs as GitHub Actions checks, since a gate Foundry runs itself posts no check to GitHub; without them it blocks force pushes and direct pushes, not the merge of a pull request whose gate failed. Other branches are not held: a build session could push to another branch with the token. A check of the ruleset from Foundry is a later issue, not in this spec's Cut |
| B7 | Starts a scheduled session with factory options, or leaves one waiting at a permission prompt | Foundry's code. P4 places a scheduled session as an ordinary session with `origin` set, and `refuse_scheduled_factory` refuses a start that has both `origin` and factory options: no `--setting-sources`, no `--strict-mcp-config` and no sandbox. Tom decided on 2026-12-28 that a scheduled session runs without asking, as a session a person starts does ([session-permissions.md](session-permissions.md), SP10). It gets `--dangerously-skip-permissions`, and `skipDangerousModePermissionPrompt` in its settings file. Claude Code still asks about a few calls in that mode. A `PermissionRequest` hook that only a scheduled session has posts the event and refuses the call. Its message says that nobody is there to answer, and to do the step another way or say in the last message what could not be done. The hook leaves out `AskUserQuestion`, so a question the agent asks still waits as "Blocked on a person". A session a person starts, or resumes from a scheduled one, has no such hook. **The cost:** a scheduled session has no sandbox, and no person sees a call before it runs, so an instruction hidden in a repo can reach every file and token that the user Foundry runs as can. The limit (U3, U4) is the only bound |
| B8 | Runs past its limit while spending, unless told only to tell | `limits.minutes` for a factory run (P2). U3 and U4 for a scheduled session, where `stop` is the default; a stop that fails three times says so in its item |

B1 to B3 bind Foundry's own code paths. A build session holds `GH_TOKEN`, and could merge or close with it as it could force-push; for the default branch, B6's ruleset blocks a force-push and a direct push. It blocks an ungated merge only where the gate runs as GitHub Actions checks the ruleset requires, and never a session merging its own gated pull request. Nothing in Foundry stops a session closing an issue. B6 rests on GitHub. B7 keeps the factory's options off a scheduled session and does not limit what the session can reach. The spec says so here rather than claim more.

## How it works

### The time limit

The session's record carries the `origin`. The owner writes `started { session, limit_minutes, on_limit }` when the session starts, with the limit the `Want` carried. P1 counts prompts only for factory sessions (`sessions/turns.rs`), so the owner marks them in the trail itself: on the session's first `UserPromptSubmit`, Foundry's own prompt, it writes `first_prompt { transcript }`, with that hook's `transcript_path`; on any `UserPromptSubmit` when the trail already holds `first_prompt`, it writes `prompted`, because a person has prompted it. A `UserPromptSubmit` whose prompt starts with `<task-notification>` is Claude Code saying a background task ended, not a person, so it writes neither. Both are read from the trail, so a restart between them changes nothing.

Every 30 seconds, the owning machine checks each scheduled session it owns that is `working`, `waiting_for_you` or `stuck`, and whose trail holds no `prompted`. It reads the limit and the action from the schedule in the shared settings, by `origin.schedule`, or from `started` when the schedule has been removed. A session a person has prompted is theirs, and is never checked or acted on again, even with a stop pending. A session that is `idle` is not checked, since it spends nothing and waits for nobody; one that starts working again with no new prompt is checked again. The first time a checked session's age has passed its limit:

1. It writes a `schedule_event` `over_limit { action, limit_minutes }`.
2. It acts on it. `notify` writes `limit_done { notify }` at once, and the session runs on. `stop` closes the session's terminal with `Inner::close_on_purpose`, whatever its state of the three: the terminal closes as through `POST /api/terminals/{id}/close`, with the end marked on purpose, so the session ends `finished`.

Everything after the event is derived from the trail, not from memory, so a daemon that stops at any point does the rest once it is back:

- **The item.** "Scheduled session over its limit" stands from the session's `over_limit` event until a person resumes the session (a session whose `resumed_from` names it), prompts it (`prompted`), or its workspace is archived. It also clears once the session's record is deleted, as a resume, a forget or the record's expiry does, so it never asks to Resume a session that is gone. It names the schedule, the limit and the outcome: "stopped after 120 minutes; Resume it to carry on", with "while waiting for an answer to a question" when the agent had asked one, or "while waiting for permission to use <tool>" when a permission prompt was open, or "still running past 120 minutes" ("ran past 120 minutes and ended" once its trail holds `ended`), or "could not stop it: it is still running" once its trail holds `stop_failed`. A restart neither loses it nor raises it twice, and the webhook posts it once, keyed by the item and the event's time (U13).
- **A stop not yet done.** A `stop` is done when the session has ended. The owner sees the end live and writes `limit_done { stop }` at once. On each later check, while the session has not ended, it stops it again, at most three tries in one daemon run, counting the first. After the third it writes `stop_failed`, and tries again only after a restart. A daemon that adopts a session whose trail holds `over_limit { stop }` and no `limit_done` writes `limit_done { stop }` if the session has ended, and otherwise stops it again, unless the trail holds `prompted`.
- **Once only.** A session whose trail holds `over_limit` is never checked against its limit again, and one whose trail holds `limit_done` is never acted on again, before a restart or after one.

The age counts time asleep. While one daemon owns the session, it is read on the sleep-counting clock (`clock.rs`) from the session's start. A daemon that adopts the session has no such reading, since none is stored, so it takes the age from the wall clock, now less the `at` of the session's `started` event. A wall clock set forward or back moves an adopted session's limit by as much. The age never uses `origin.slot`, which a catch-up or a wait for a machine can put hours before the start.

### The webhook

`POST <notify-webhook>` with `Content-Type: application/json`:

```json
{
  "fleet": "<the acting coordinator's machine name>",
  "kind": "run_stuck",
  "title": "Run stuck",
  "what": "<the kind's fixed sentence, naming the project and issue, or the schedule and session>",
  "link": "http://<coordinator tailscale name>:<port>/<the item's route>",
  "at": "<RFC 3339>"
}
```

For the digest, `kind` is `digest`, and `what` is the digest as plain text, at most 4 KB, under the same rule: each entry is its kind's title, its name and its link. Past 4 KB, entries are cut from the last section back, and the text ends "and N more in Foundry". The rest is in Foundry. Until the fleet's `away` key is first saved, nothing is posted, even with the secret set.

- Nothing a session or a run wrote goes out. An item's own text can quote one (a `run_stuck` reason holds the session's question), so the post carries only the kind's fixed sentence, built from names Foundry already shows in its own lists, and the link. The full item is behind the link, on the tailnet.
- An item is posted once per raise. Its raise time is synced data, the same on every machine, never a time a coordinator first saw it: a session item's is the session record's `since`, the time it entered the state the item is about; `run_stuck`'s and `run_needs_info`'s is the time of the run event that put the run in that state; `scheduled_over_limit`'s is its `over_limit` event's. `raise::Item` gains `raised_at: Option<EpochMs>`, filled from those, and a kind with none is never posted. A session that waits a second time has a new `since`, so its second wait is posted too. Before posting, the coordinator looks for a delivered `away_post` naming the item's id and raise time, and after each try it writes one. The records sync, so a coordinator that takes over after a restart or a handover skips what any coordinator already posted and whose record has reached it. Delivery is best effort, not exactly once: a coordinator that stops between a post and its record, or one that takes over before the last records reach it, can post an item again; an item the coordinator never saw standing is not posted. A repeat is better than a miss, with one exception: an item raised more than 89 days ago is not posted, even if it never was (U8), because the record that would show its delivery is kept only 90 days.
- The digest is posted once per slot, the day's `digest_at` in `away.zone`. The coordinator checks once a minute: when the latest slot has passed and no delivered `away_post` names it, it posts it, with `from` the previous delivered slot, or 24 hours back if there is none. A slot missed while no coordinator was acting is posted as soon as one acts. Only the latest slot is posted, never a backlog of missed ones.
- A post has 10 seconds. A post that fails or times out writes an `away_post` with `delivered: false`, and a timed-out post may still have arrived. Each item raise or digest slot is tried at most five times, counted from those synced records, waiting 1, 2, 4 and then 8 minutes from the latest failed try, or the receiver's `Retry-After` when it gives a longer one; after the fifth it is dropped. A coordinator that takes over after a restart or a handover continues the same count from the records that have reached it, so a slow receiver sees one raise at most five times, plus any tries whose records had not synced at the handover. After three failures in a row, the coordinator raises "Webhook not delivering" (`webhook_failing`) on its own attention list, with the status or error and what to check, and clears it at the next `2xx`. That item is never posted to the webhook. The webhook's URL never reaches a log line, since a chat webhook's URL is its secret.
- The link uses the Tailscale address, so it opens only on the tailnet. The daemon still binds only to Tailscale and localhost. The post is outbound, as GitHub and gateway calls are.
- The coordinator looks at its attention list every 30 seconds. An item raised and cleared between two looks is not posted; the digest still lists what it left behind. A handover before the `away_post` records sync can post an item twice, as above.

### The digest

`digest::since(store, attention, status, from)` returns five sections, in this order. Within a section, entries are ordered by project and then by issue number or schedule name, never by time:

1. **Needs you now.** Every item standing now on the calling machine's attention list (the acting coordinator's, for the webhook), with its kind's title, and for a waiting session the tool it waits for. Another machine's own `placement_waiting` and `gateway_unhealthy` are on that machine's list, not this one.
2. **Wedged since.** Factory runs that ended `stuck` with a run event after `from`, with their code, and in the browser the stuck comment's first line, which the webhook's digest leaves out. Scheduled sessions that went stuck, failed, or reached their limit after `from`.
3. **Ready for review.** Runs that reached `factory:pr-open` after `from` and are still there, each with its pull request. A run that has since finished, gone back to building or got stuck, or that a newer attempt of its issue has replaced, is not listed here. Runs a person merged after `from` are listed under **Merged**, each with its pull request. Once [council.md](council.md) CN8 is built, runs the factory merged after `from` are listed here too, under **Merged by the factory**, each with its squash commit. Issues that [stuck-rounds.md](stuck-rounds.md) SR7 holds now are listed under **Held**, from the wait reasons (`held: …`, with its `eligible from`) in the factory status the coordinator already publishes. A hold writes no record with a time, so this list is what stands now, not what changed after `from`.
4. **Ended without a merge.** Runs that ended after `from` with their pull request closed unmerged, or their issue closed (P2's `abandon_closed`). Foundry has no "reverted" state. This section is the closest thing it has, and says so in its heading's help text.
5. **Scheduled sessions.** Each slot with a trail event after `from`: the schedule's name, the machine, the end state, and the time from start to end. A slot whose trail holds `fired` and no `placed` or `place_failed` says "fired at <time>, not started": it may be waiting for a machine, because every machine that could take it is paused ([settings-clarity.md](settings-clarity.md), SC10) or full, or lost, since P4 places a slot at most once (`fire_due` drops a run whose slot record went unanswered).

`from` filters by the timestamps the events carry, as `limits.minutes` already reads them. Nothing is ordered by them.

In the browser, `Away.tsx` keeps its sessions card. It adds a **Fleet** section above it, from `GET /api/digest?since=<when it went away>`, under the same rule as the card: only while the browser's "Catch-up when you come back" (`notify.away`) is on, and after the same absence (`AWAY_MS`, two minutes). Turning catch-up off hides both. A browser that has never been open has no absence, so it shows neither, as the card does today; the digest's own 24-hour fallback is the webhook's. Each entry links to its run, session or pull request. An empty section is left out, and an empty digest shows nothing, as the card does today.

### The trail

`schedule_event` is a factory record kind: it is kept in the factory record table, synced on the factory records' own cursor, and sent on a link only when both ends speak `AWAY_SINCE`. One record is `{ schedule, slot, writer, seq, at, event }`, and `event` is one of:

- `fired { name }` (coordinator), with the schedule's name then
- `placed { machine, workspace }` (coordinator)
- `place_failed { reason }` (coordinator)
- `started { session, limit_minutes, on_limit }` (owner)
- `first_prompt { transcript: Option<String> }` (owner), on the session's first `UserPromptSubmit`
- `prompted` (owner), on a later `UserPromptSubmit` that is not a background task's notice
- `state { to: "working" | "idle" | "waiting_for_you" | "stuck" | "failed", waiting_for: Option<String> }` (owner). `waiting_for` is the name of the tool the session waits on, never its input.
- `over_limit { action, limit_minutes }` (owner)
- `limit_done { action }` (owner), `stop` or `notify`
- `stop_failed` (owner), after the third try in one daemon run
- `ended { code }` (owner)
- `archived` (owner), once per slot, when the session's workspace is archived, even if the session's own record was deleted first. When that record is deleted and the running daemon never saw the workspace standing, the event takes the time of the slot's newest event, so an old slot does not come back into the digest

Each event is written by the machine that saw it, so a machine writes only its own records. The trail counts no turns or tool calls: P1 keeps those counts only for factory sessions. No event holds a prompt, a message, a question's text or a tool's input. The question shows in the item while it stands, as today.

Records older than 90 days are dropped by each machine from its own store, as `usage.rs` drops its rows.

`GET /api/schedules/{id}/runs` returns a schedule's slots, newest slot first, each with its events. Ordering by slot is allowed: the slot is the schedule's own key, not a record's write time. Settings → Schedules gains a **History** link on each row, which shows them.

### What did it do, and why

For any item in the digest, a person can follow this chain without asking anyone:

- **A factory run:** the run's events (`GET /api/factory/runs/{id}`, already there) give each step and its cause, and its sessions' records give each machine. Its stuck comment on the issue gives the reason in words, and its pull request what it changed. A factory session records no transcript path (`prompted_of`), and this spec adds none.
- **A scheduled session:** its slot's trail gives when, where, each state, why it ended, and the transcript path, which outlives the session record.
- **The transcript itself** is Claude Code's own file on the owning machine. Foundry points to it and never copies it. Claude Code deletes it after `cleanupPeriodDays`, 30 days by default; the trail is kept 90. The terminal, while open, is still the source of truth (P1 D5). Once it is closed, the transcript is.

## Settings

- **When nobody is watching** is a page of its own at `/settings/watching`, opened from Settings → This browser, the page that holds this browser's catch-up toggle. It sets the fleet's `away` key, for every machine and browser:
  - "Morning digest", with "Send at", a time, and "Zone", default 07:30 in the browser's zone when first saved;
  - "Send to the webhook": a checkbox for each kind in U8;
  - "Webhook destinations": a row per machine that can act as coordinator, saying whether it holds `notify-webhook` (Set, Not set or Unknown), linking to its machine page. The coordinator comes first, then those with none. Above two machines, "Other machines" counts the rest and "Machines →" opens them.

  Beside the button that opens it, This browser shows "digest 07:30 · webhook on 2 of 3", or "digest 07:30 · no webhook". The menu gains no entry: This browser is marked open while the page shows.
- A machine's page, under "Kept on this machine", gains **Notification webhook**, Set or Not set, with Set or Replace, through P3's secrets route. `storable` and `is_hidden_name` (`secrets.rs`) gain the name.
- The New task dialog's Repeat block gains "Stop after", a number of minutes, default 120, and "Then", a select of "End it" (`stop`) and "Only tell me" (`notify`). While a repeat is chosen it also says "A run does not ask before it edits a file or runs a command, and it has no sandbox."
- Each Settings → Schedules row shows its limit and action, "120 min, then end". Above the schedules the page says the same sentence about runs, so the owner of a schedule made before B7 changed is told too.

## Changes to other documents

- `AGENTS.md`, Invariants, after "A session on a fleet machine is a terminal a person can open, never a headless agent.": "Open means anyone can open it at any time and take it over. It does not mean someone is watching. Work that starts while no one watches is bounded and reported as [unattended-work.md](docs/specs/unattended-work.md) says."
- `README.md`, at the end of "A control plane, not a harness": "When nobody is watching, Foundry bounds what that work may do, stops a scheduled session at its time limit, and lists everything that needs a person in a morning digest ([docs/specs/unattended-work.md](docs/specs/unattended-work.md))."
- `P4-schedules.md`:
  - Goal: "No browser needs to be open and nobody needs to be at the keyboard." becomes "No browser needs to be open and nobody needs to be at the keyboard when it runs. What it did is in the next morning's digest, and the digest's reader owns it ([unattended-work.md](unattended-work.md))."
  - Out: "Marking scheduled workspaces in the sidebar." and "Notifications." are each followed by "See [unattended-work.md](unattended-work.md), which marks a scheduled session's record and adds one webhook."
  - The `Schedule` struct gains `limit_minutes` and `on_limit`, and the Change edit takes them, with a pointer here.
- `P1-core.md`, D5: unchanged. It already says what this spec relies on.
- `docs/install.md`, "Set up the factory": B6's ruleset, as a step before the factory is turned on.
- `docs/guide/`: Settings → When nobody is watching, the digest, the limit in New task, and History in Schedules. It says that a schedule made before this lands reads as 120 minutes and `stop`, so a nightly job longer than two hours should have its limit changed after updating.
- `docs/code-map.md`: a row for `crates/foundryd/src/digest.rs`, "The morning digest and the webhook: what changed since a time, and posting it".
- `docs/specs/README.md`: a row for this spec.
- A new ADR, with the next free number on `main`, `unattended-work-is-owned-by-the-digest-reader`, records U1, U4, B1 and B6. B1's record names [council.md](council.md) CN8 as the one path on which the factory merges. Its `## Code` list names `crates/foundryd/src/digest.rs` and `crates/foundryd/src/schedule.rs`.

The `AGENTS.md` row:

| Area | Code | What to build | Area rules | Plan |
|------|------|---------------|------------|------|
| Unattended work | `crates/foundryd/src/digest.rs`, `crates/foundryd/src/schedule.rs`, `crates/foundryd/src/attention.rs`, `web/src/Away.tsx`, `web/src/SettingsAway.tsx` | `docs/specs/unattended-work.md` (its Cut section names each issue's files) | none | none |

## Testing

- **Contract:** none new. Escape is not used. That `UserPromptSubmit` carries `transcript_path` for a session that is not a factory session is already proven (`docs/claude-code-contract.md`).
- **Limit:** with a `FakeClock`, a scheduled session passes its limit once, and each action does what U4 says: `stop` ends a session that is working, one waiting for a person (whose item then names the tool) and one that is stuck, and the ended session settles and can be resumed; `notify` leaves it running. A session that went `idle` before its first prompt was taken (`SessionStart` moves `starting` to `idle`) is still checked once it works, and a session `idle` after its first turn is not. A session a person has prompted (`prompted` in its trail) is never checked, before or after a restart, and a person who prompts a session between two stop tries stops the tries, before and after adoption. A session adopted by a restarted daemon with `over_limit { stop }` and no `limit_done` gets `limit_done { stop }` if it has ended and is stopped again otherwise; the item stands throughout and is not raised twice. A stop that does not end the session is tried again on the next two checks, then `stop_failed` is written and the item says it could not stop it. The item clears when a person resumes or prompts the session, or its workspace is archived. An adopted session 90 minutes into a 120-minute limit is stopped 30 minutes later by the wall clock, and one whose slot was hours before its `started` event is aged from `started`. A session from New task is never checked. The limit is read from the schedule at each check: a Change that lowers it applies to a running session, and a removed schedule gives the limit in `started`. A `ChangeSchedule` with no limit fields keeps the stored ones, and one with them is refused below `AWAY_SINCE`. A scheduled `Want` is never given to a machine below `SCHEDULED_STARTS_SINCE`.
- **Bounds:** a session with `origin` set and factory options is refused at start (B7). One without them starts with `--dangerously-skip-permissions` once and a `PermissionRequest` hook that posts the event and refuses the call, and leaves out `AskUserQuestion`. A person's start, and a person's resume of a scheduled session, has no such hook. `factory.autonomy: merge` without `review: council` loads as `pr` with a note (council.md, CN8).
- **Webhook:** against a local stub, one post per item raise, whose `what` is the kind's fixed sentence and holds none of a `run_stuck` reason or a session's question, `session_failed` for a failed scheduled session posted under the default kinds, no post for a `gate_infra`, `director_token_missing` or `placement_waiting` item, and no `session_waiting`, `session_stuck` or `session_failed` posted under the default kinds for a session with no `origin`, none for a kind not chosen, none from a machine that is not acting. A new acting coordinator, with the first one's `away_post` records synced, posts neither the items nor the slot again. A scheduled session that waits, is answered and waits again with a new `since` is posted twice, and a coordinator that takes over with the first post's `away_post` synced posts only the second. A slot passed while no coordinator acted is posted when one does, and only the latest of several. A stub that fails three times raises `webhook_failing`, which clears at the next `2xx`; a stub that always fails or times out gets one raise five times, at 0, 1, 3, 7 and 15 minutes, and then none; a new acting coordinator, with three failed tries synced, makes only the last two, and none for a raise or slot already dropped; a `Retry-After` longer than the wait is honoured, also by a coordinator that takes over during it; nothing is posted before `away` is first saved; a digest over 4 KB ends "and N more in Foundry"; and no log line holds the URL. The digest posted once at `digest_at` across a DST change in its zone.
- **Digest:** each section from a store built by hand. Ordering by project and number, whatever the timestamps. A run that reached `factory:pr-open` before `from` and that a person merged after it is listed under Merged. A run that went stuck before `from` and is still stuck shows under "Needs you now" and not under "Wedged since".
- **Trail:** each event written by the machine named, and none by another. Records past 90 days dropped. No event holds prompt or message text, checked by writing a session whose prompt, question and tool input each hold a marker and finding the marker in no record.
- **Protocol:** `AWAY_SINCE` gates `away`, the new `Schedule` fields, `ChangeSchedule`'s limit fields, `schedule_event` and `away_post` on the link, as P4's family is gated. A copy merged from an older peer keeps them. `SCHEDULED_STARTS_SINCE` gates a scheduled `Want`'s placement.
- **Web:** the Fleet section in `Away.tsx` after `AWAY_MS` and not before it, and never with `notify.away` off; the Settings page **When nobody is watching**; the New task limit fields; History.

## Acceptance criteria

1. A schedule at 02:00 with a 10-minute limit and `stop`, whose prompt runs longer, is ended at the first check after 02:10, within 30 seconds of it. Resume brings its conversation back, and "Scheduled session over its limit" is raised and posted to the webhook.
2. A scheduled session that stops on a question at night is in **Need you** and is posted to the webhook. If its limit has not passed by morning, it is listed under "Needs you now" in the digest with the tool it waits for; if it has, under `stop`, it was ended and its "Scheduled session over its limit" item names the tool.
3. The morning digest lists the night's stuck runs with their codes, its `pr-open` runs with their pull requests, any run that ended without a merge, and every scheduled slot with its end state.
4. For a scheduled session that ended overnight and whose terminal was closed, Settings → Schedules → History shows when it ran, where, each state, and why it ended, and its session record names a transcript file that exists on that machine.
5. The factory's own code still never merges unasked, except under council.md CN8 and by a project's merge queue, and never closes an issue, and Foundry never starts a scheduled session with factory options.
6. `AGENTS.md`, `README.md` and P4 say the same thing about who owns work started while nobody watches.

## Open questions

The council (five seats, 2026-12-20) picked A for each, and the text above is written to A. Tom approved the spec as written, so each is settled as A, apart from question 3, which Tom settled again on 2026-12-28.

1. **Can a schedule's limit be changed?** A: yes, through P4's Change edit, as U3 says, on #1877's pattern for `effort`. B: no; it is set when the schedule is made, and changing it means removing the schedule and making it again.
2. **What the limit does, given that an interrupted turn posts no hook.** A: `stop` or `notify`, default `stop`, and Resume carries a stopped session on, as U4 and U6 say. B: keep `park`: Escape, after which the owner itself marks the session `idle` and writes `limit_done`, trusting the contract test that Escape interrupts. C: keep `park`, and register a further Claude Code hook that marks the interrupt, once a contract test finds one.
3. **The permission mode of a scheduled session.** A: as today, the machine's own Claude Code setting, as B7 says. B: a session with `origin` set starts with `--permission-mode default`, so its prompts always wait for a person. **Settled again by Tom on 2026-12-28, as neither:** a scheduled session starts with `--dangerously-skip-permissions`, and what Claude Code still asks is refused, as B7 now says.
4. **How long a transcript is kept.** A: as Claude Code keeps it, as U11 says. B: Foundry's settings file for each session sets `cleanupPeriodDays` to 90, the trail's span, with a contract test of whether that setting protects a transcript from a plain `claude` started elsewhere on the same machine, whose cleanup reads its own settings.
5. **What a stopped limit does to a session waiting at a prompt.** A: it is stopped like any other, as U4 says, and its item names the tool; Resume carries it on. B: it is left at its prompt, since it spends nothing, and an answer after the limit counts as a resume (version 2's rule).

## Cut

Four issues, in a line: A, B, C, D. A waits for #1877, which adds `effort` to the same `Schedule` and `ChangeSchedule`, so A follows its pattern and its `PROTOCOL` raise.

| # | Issue | Files | Blocked by |
|---|---|---|---|
| A | `AWAY_SINCE`, the `away` key, the `Schedule` fields and `ChangeSchedule`'s, `origin` on the session record, `schedule_event` and `away_post` as factory record kinds, with their sync | `foundry-proto/src/{factory,messages,record,settings}.rs`, `web/src/generated/wire.ts`, `foundryd/src/coordinator.rs`, `foundryd/src/coordinator/{edit_rules,merge}.rs`, `foundryd/src/store/factory.rs`, `foundryd/src/sync/factory.rs`, `foundryd/src/attention.rs` (its exhaustive matches) | #1877 |
| B | The limit and its actions, `origin` and the limit on `Want` and their placement rule, the trail's coordinator events (`fired`, `placed`, `place_failed`) and owner events, the B7 refusal, the limit fields on the create and change routes | `foundryd/src/schedule.rs`, `foundryd/src/placement.rs`, `foundryd/src/sessions/{mod,hooks,claude}.rs`, `foundryd/src/api/schedules.rs` (the create and change bodies), `foundryd/src/raise.rs` and `foundryd/src/attention.rs` (the `scheduled_over_limit` kind), `web/src/generated/wire.ts`, `web/src/flow/NeedYou.tsx` (its row) | A |
| C | `digest.rs`, `GET /api/digest`, the webhook, `notify-webhook` in `secrets.rs`, the coordinator's daily post, `GET /api/schedules/{id}/runs` | `foundryd/src/digest.rs` (new), `foundryd/src/lib.rs`, `foundryd/src/api/{mod,schedules}.rs`, `foundryd/src/secrets.rs`, `foundryd/src/daemon.rs`, `foundryd/src/raise.rs` and `foundryd/src/attention.rs` (`Item.raised_at` and the `webhook_failing` kind), `web/src/generated/wire.ts`, `web/src/flow/NeedYou.tsx` (its row), `docs/code-map.md` | A, B (both edit `raise.rs` and `attention.rs`) |
| D | The web: the Fleet section of the catch-up, the fleet section of Settings → Notifications, the machine page's webhook row, the New task limit, the limit in a schedule's change form, History. The document changes | `web/src/{Away,SettingsNotifications,MachineKept,SettingsSchedules,ScheduleFields,ScheduleEdit,composerPlan,settingsNav,SettingsPage,api,scheduleApi}.ts(x)` and tests, `AGENTS.md`, `README.md`, `docs/specs/P4-schedules.md`, `docs/specs/README.md` (the row to `built`), `docs/install.md`, `docs/guide/`, the ADR | B, C |

## Risks

- **The digest's reader may not read it.** Foundry cannot make anyone look. The webhook moves the digest to wherever the person does look, and the limit bounds what a scheduled session does meanwhile. The factory's own bounds stand whether or not anyone reads anything.
- **A scheduled session acts without asking.** It runs with `--dangerously-skip-permissions`, whatever mode the machine's own Claude Code is set to (B7). It has no sandbox, and no person sees a call before it runs, so an instruction hidden in a repo can reach every file and token that the user Foundry runs as can. The limit is the only bound: it ends the session, and undoes nothing the session did before. Under `notify`, the limit only tells.
- **Model keys.** Once [scoped-session-credentials.md](scoped-session-credentials.md) (pending, #1957) is built, a session's key is renewed while it runs, so a long night needs no restart, and a machine whose key issuer refuses starts no session. A scheduled session refused that way shows in the trail and the digest with the reason its start failed.
- **B6 rests on GitHub settings.** A repo without the ruleset lets a build session force-push with the login's token, and a repo whose gate does not run in GitHub Actions lets it merge a pull request whose gate failed, even with the ruleset. The install guide requires it, and nothing in Foundry checks it yet. Foundry cannot hold this from inside.
- **One coordinator posts.** A fleet whose acting coordinator lacks the webhook secret is silent outside Foundry, and Settings → This browser says so beside When nobody is watching →.
