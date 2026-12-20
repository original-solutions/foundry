# Unattended work

Product: Foundry. A change to P4's scheduled tasks, and the rules for factory runs and scheduled sessions that run while nobody watches.

Status: draft 2026-12-05. Drafted by Claude from Tom's brief, against `main` at `6ebf287`. Not reviewed. See [docs/specs/README.md](README.md) for build status.

## Why

Two kinds of work in Foundry start with nobody at the keyboard:

- **Factory runs.** P2 builds every ready issue into a pull request on its own. That is what "dark factory" means.
- **Scheduled sessions.** P4's goal says "No browser needs to be open and nobody needs to be at the keyboard". A schedule fires at 02:00, and the placement queue starts an ordinary session on the schedule's prompt.

Foundry's own rule says otherwise. `AGENTS.md` says "A session on a fleet machine is a terminal a person can open, never a headless agent", and P1's D5 says "A session Tom cannot open and look at does not exist". Both are true of every session: each one can be opened. Neither says who answers for a session that nobody opens. (The brief puts this promise in `README.md`. It is in `AGENTS.md` and P1. `README.md` says only that a person "can then see what each agent is doing and what it is waiting for".)

For factory runs, much of that answer already exists:

- `limits.minutes` time-boxes a run, and a run that overruns ends `factory:stuck` with a reason posted;
- the attention list raises "Run stuck", "Run needs info" and "Gate could not run";
- every step is a `run_event` in the ledger;
- the factory never merges unasked and never closes an issue. A person may merge a gated run's pull request from the Flow board. [council.md](council.md) (approved) CN8 adds the one exception: a project with `review: council` and `autonomy: merge` on its default branch, after CN11's evidence.

For scheduled sessions, almost none of it exists:

- a scheduled session has no time box;
- nothing marks it as scheduled (P4 left that out);
- its permission prompts wait for a person who may be asleep;
- when its terminal is closed, nothing says what it did;
- P4 also left notifications out.

The browser's "While you were away" card (`web/src/Away.tsx`) lists only sessions, and only for a browser that was open before.

So the question "who owns the run that wedged at 2am?" has an answer for the factory, spread across four specs, and none for schedules. This spec gives both one answer: the person who reads the morning digest owns what it lists. Foundry bounds what that work may do until then.

## Goal

Every piece of work that started while nobody watched is in exactly one attention state. Each state shows in a fixed place. Bounds stop the work from spending or changing anything a person would not approve. When the person comes back, one digest lists what needs them, most urgent first.

Exit criterion: over two weeks on Tom's fleet, with at least one nightly schedule and the factory on:

- each morning, the digest lists every scheduled session and factory run that changed overnight;
- no scheduled session runs past its limit without being parked;
- every run or session that wedged reaches the webhook within 15 minutes of wedging;
- for each item in the digest, a person can answer "what did it do and why" from Foundry and the transcript it points to, without asking anyone.

## Scope

In:

- The attention states, their transitions, and where each shows.
- A time limit for each schedule, and what happens when a session overruns it.
- A webhook, held as a secret, that the acting coordinator posts items and the digest to.
- The morning digest, in the browser and through the webhook.
- The bounds: what unattended work never does without a person.
- A lifecycle trail for each scheduled session, and a pointer from every session to its Claude Code transcript.
- The wording changes that make P4, `AGENTS.md` and `README.md` agree.

Out:

- Any change to how a factory run gates, gets stuck or retries. Those are P2's, `ci-gate.md`'s and `gate-session.md`'s.
- Merging, except under [council.md](council.md) (approved) CN8. Otherwise unattended work never merges at any size or confidence (B1). A size threshold alone was considered and rejected here; council.md's conditions, checked in code after shadow evidence (CN11), are what replace it for a project that turns them on.
- Storing message history. The trail holds lifecycle events and a path to Claude Code's transcript, never text from it.
- Mobile push, email, or a hosted relay. The webhook is the one outside channel. A person can point it at anything that takes a JSON post.
- Paging escalation, on-call rotation, or acknowledgement. The digest's reader owns it.

## Attention states

Each piece of unattended work is in one state at a time.

| State | Factory run, from today's states | Scheduled session | Where it shows |
|---|---|---|---|
| Progressing | `triage` or `building` with its session at work; a gate running | working | its card in its lane on the board. No item |
| Blocked on a person | the run asked questions: "Run needs info". A factory session cannot block on a permission prompt: its `PermissionRequest` hook refuses every call (P2 G12) | a permission prompt or a question: "Session waiting for you" | **Need you**, and the webhook |
| Blocked on CI | the gate waits for `required_checks`, up to `checks_minutes` (`ci-gate.md`) | does not apply | its card in the gate lane, with what it waits for. No item until the wait ends stuck as `checks-timed-out` |
| Wedged | `factory:stuck`, any code (`time-limit`, `checks-timed-out`, `gate-could-not-run`, `review-rounds-spent`, `turn-unreadable` and the rest): "Run stuck" | P1's "Session stuck" (10 minutes with no hook and no output), "Session failed", or parked at its limit | **Need you**, and the webhook |
| Awaiting merge | `factory:pr-open`: the pull request is ready and gated | does not apply. A scheduled session that opened a pull request leaves it to the repo's own rules | the Flow board's **Ready for merge** column, and the digest. No item |
| Done | ended: merged, or closed by a person | ended, or ready: idle at the end of its prompt with nothing waiting. A scheduled session has no turns of its own between them, so ready is always the end | the digest only |

```mermaid
stateDiagram-v2
  [*] --> Progressing: claim, or a schedule fires
  Progressing --> BlockedOnPerson: question, or permission prompt
  BlockedOnPerson --> Progressing: a person answers
  Progressing --> BlockedOnCI: run reports its pull request
  BlockedOnCI --> Progressing: a check fails and is sent back
  BlockedOnCI --> AwaitingMerge: gated and marked ready
  BlockedOnCI --> Wedged: checks-timed-out
  Progressing --> Wedged: stuck, failed, time limit, or parked
  Wedged --> Progressing: a person retries or resumes
  AwaitingMerge --> Progressing: a feedback round
  AwaitingMerge --> Done: a person merges or closes
  Progressing --> Done: a scheduled session goes idle at the end
```

No state is new to the board. The states name what P1 and P2 already show. This spec adds the scheduled session's limit, the webhook and the digest.

## Decisions

| # | Question | Decision |
|---|---|---|
| U1 | Who owns unattended work | The reader of the digest. Foundry raises each item. Nobody is paged, and nothing is acknowledged. A person who opens Foundry after a night away sees the digest first |
| U2 | How a scheduled session is known | Its P1 session record gains `origin: Option<Origin>`, with `Origin::Scheduled { schedule: ScheduleId, slot: EpochMs }`, `#[serde(default)]`, set by the placement queue from the `Want` that `schedule::run` hands it. A session from New task has none |
| U3 | A scheduled session's time limit | `Schedule.limit_minutes`, 1 to 1440, default 120, counted on the owning machine's sleep-counting clock from the session's start. Set when the schedule is made. P4's rule that a schedule is not edited holds: to change it, remove the schedule and make it again |
| U4 | What the limit does | `Schedule.on_limit`, one of `notify`, `park` and `stop`, default `park`. `notify` raises "Scheduled session over its limit" and lets it run. `park` interrupts the turn and leaves the session idle and open, with that item. `stop` ends the session as P1's Stop does, keeps the workspace, and raises the same item |
| U5 | Who enforces it | The machine that owns the session, from its own record and its own clock. No other machine types into it |
| U6 | How `park` interrupts | It sends Escape to the terminal, as a person would. Foundry already types into a session's terminal to send its first prompt. A contract test proves that Escape during a turn leaves Claude Code idle and taking input. If it does not, `park` behaves as `notify` and the item says so |
| U7 | The outside channel | One webhook, the secret `notify-webhook`, stored on any machine through P3's secrets route. Only the acting coordinator posts, so the fleet posts each item once. A coordinator without the secret posts nothing, and Settings says which machines hold it |
| U8 | What goes to the webhook | Each item of the kinds named in the fleet's `away.notify` (default: `session_waiting`, `session_stuck` and `session_failed` for scheduled sessions only, `run_stuck`, `run_needs_info`, `gate_infra`, `director_token_missing` ([one-director.md](one-director.md), M6), and the new `scheduled_over_limit`), posted once when it is raised. Plus the digest, once a day at `away.digest_at` in `away.zone` |
| U9 | Where the digest comes from | One function, `digest::since(store, from)`, which reads only synced records. The browser asks `GET /api/digest?since=<ms>`, and the coordinator's daily post calls the same function |
| U10 | The trail of a scheduled session | `schedule_event` records: append-only, one writer each, keyed by schedule, slot, writer machine and that writer's sequence (ADR 0006's rule for factory records). Kept 90 days |
| U11 | The transcript | The P1 session record gains `transcript: Option<String>`, the path Claude Code gives in its `SessionStart` hook input (`transcript_path`). It is a path on the owning machine, never its contents. Foundry's settings file for each session sets `cleanupPeriodDays` to 90, so Claude Code keeps the transcript as long as the trail |
| U12 | The new settings | `Schedule.limit_minutes`, `Schedule.on_limit`, and the fleet `away` key take a constant, `AWAY_SINCE`, `PROTOCOL + 1` on the day it is built. `away` is its own shared-settings key with its own `seen`, as P4's schedules are. The two new session record fields need no constant |
| U13 | What remembers a post | `away_post` records, synced like `schedule_event` and gated by `AWAY_SINCE`: append-only, written by the coordinator that posted, keyed by writer and sequence. One is `{ writer, seq, at, post, delivered }`, where `post` is `Digest { slot }` or `Item { item, raised_at }` and `delivered` is whether that try got a `2xx`. Every try writes one. Kept 90 days. Nothing about what was posted lives only in a coordinator's memory |

## The bounds

What unattended work never does without a person. Each bound names what holds it, so none is a promise that nothing enforces.

| # | Never | Held by |
|---|---|---|
| B1 | Merges a pull request unasked | Foundry's code: `factory.autonomy` accepts only `pr` (`factory/config.rs`), and no factory path calls a merge on its own. Pending [council.md](council.md) (approved): `autonomy` also accepts `merge`, which loads only with `review: council` and merges only under CN8. The one merge call is `POST /api/factory/runs/{id}/merge`, pinned to the commit the gate passed on. No factory path sends it: the Flow board sends it when a person presses `Merge` on a Ready for merge card and confirms it (`flow-board.md`). The route checks the run, not who calls it, so any caller that reaches the daemon's API (its Tailscale address or localhost) can make the same merge; the confirm dialog guards only the board's press. `gate-session.md`: "A person merges it, on GitHub or from the Flow board, or closes the issue". No size or confidence threshold changes this |
| B2 | Closes an issue | Foundry's code: the factory moves labels and comments, and closes nothing. `gate-session.md`, as B1 |
| B3 | Marks a pull request ready, or moves it to `factory:pr-open`, before it is gated | `ci-gate.md` and `gate-session.md`: ready only once every gate has passed on one commit |
| B4 | Runs pull request code beside a GitHub token | P2 G5, P2c V6: the gate's terminal gets no token |
| B5 | Changes what gates it | `ci-gate.md` C2: a change under `.github/` is gated locally with the default branch's commands. The gate reads `provision` and `gate` from the default branch's `.dw/config.yml`, so a change to the file in the pull request has no effect (`gating.rs`, `CONFIG_DIFFERS`) |
| B6 | Force-pushes to, or pushes straight to, the default branch or any branch but its own | The repo's own rules on GitHub. A build session holds `GH_TOKEN` for the project's login, and Foundry cannot stop a session from using it. So the requirement is put on the repo: [`docs/install.md`](../install.md), "Set up the factory", gains that the default branch must have a ruleset blocking force pushes and requiring the gate's checks, with no bypass for the factory's login, set before the project's factory is turned on. A check of it from Foundry is a later issue, not in this spec's Cut |
| B7 | Runs a scheduled session with permissions skipped | Foundry's code: P4 places a scheduled session as an ordinary session, which never gets `--dangerously-skip-permissions`. This spec makes that a rule: a session with `origin` set is never started with factory options. Its permission prompts are how a person stays in the loop, which is why "Blocked on a person" is a state and not a fault |
| B8 | Runs past its limit while spending | `limits.minutes` for a factory run (P2). U3 and U4 for a scheduled session, where `park` is the default |

B6 is the one bound this repo cannot hold by itself. The spec says so here rather than claim it.

## How it works

### The time limit

`schedule::run` passes `limit_minutes` and `on_limit` in the `Want` it hands the placement queue. The session's record carries the `origin`, and the owning machine's `sessions` module holds the limit in memory beside the session's live state. A daemon that adopts the session after a restart reads the limit back from the schedule in the shared settings, by `origin.schedule`. A schedule removed since then gives the default.

Every 30 seconds, for each scheduled session it owns that is working, the machine checks whether the session's age has passed the limit. A session that is ready, idle at the end of its prompt, is Done: it raises no item and is not parked or stopped, and once its trail holds a `state { to: "ready" }` it is never checked again, so a person who prompts it later works past the limit as in any resumed session. A session that is waiting on a permission prompt or a question spends nothing, and is left at its prompt so its "Session waiting for you" item and the tool it waits for reach the digest. A person who answers it has chosen to carry on, so an answer counts as a resume: when the limit has passed by the time a waiting session is answered, the owner writes `over_limit` and then `limit_done { resumed }`, and the item stands. The first time a working session has passed it:

1. It writes a `schedule_event` `over_limit { action }`, the action `on_limit` names.
2. It acts on it.

Everything after the event is derived from the trail, not from memory, so a daemon that stops at any point does the rest once it is back:

- **The item.** "Scheduled session over its limit" stands from the session's `over_limit` event until its trail holds `archived`, with the schedule's name, the limit, and the action ("parked: its turn was interrupted; open it to carry on or close it" / "stopped; its workspace is kept" / "still running" / "a person answered it after its limit; it carries on"). A restart neither loses it nor raises it twice, and the webhook posts it once, keyed by the item and the event's time (U13).
- **An action not yet done.** A `notify` needs nothing more. A `park` is done when the session reaches `ready`, idle and taking input, after `over_limit`; a `stop` is done when it has ended. A move into `waiting` does not count, and is handled under Retrying. The owner sees the change live, from the hook that reports it, and writes `limit_done` in the trail at once, so a person who resumes a parked session is never parked again. A daemon that adopts a session whose trail holds `over_limit` and no `limit_done` checks the condition then, since no one can act in the session while its daemon is down: met, it writes `limit_done`; not met, it acts again if the session is working, and writes `limit_done { resumed }` if it is waiting, as under Retrying.
- **Retrying.** On its 30-second check, the owning machine redoes an action whose `limit_done` has not come, while the session is working. A session that moved to `waiting` before the action landed is left at its prompt, and the owner writes `limit_done { resumed }`: whoever answers it has resumed it. It tries each action at most three times in one daemon run, counting the first. After the third try, the item's text says "could not park it: it is still working" or "could not stop it", rather than what was meant to happen.
- **Once only.** A session whose trail holds `over_limit` is never checked against its limit again, and one whose trail holds `limit_done` is never acted on again, before a restart or after one.

The age is counted on the sleep-counting clock from the session's start while one daemon owns it. A daemon that adopts the session has no such reading, since none is stored, so it takes the age from the wall clock, now less the `at` of the session's own `started` event in the trail, which the owner wrote when the session started. It never uses `origin.slot`, which a catch-up or a wait for a machine can put hours before the start. Time asleep before the restart then counts, so after a restart the limit can come early, never late.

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

For the digest, `kind` is `digest`, and `what` is the digest as plain text, at most 4 KB, under the same rule: each entry is its kind's title, its name and its link. The rest is in Foundry.

- Nothing a session or a run wrote goes out. An item's own text can quote one (a `run_stuck` reason holds the session's question), so the post carries only the kind's fixed sentence, built from names Foundry already shows in its own lists, and the link. The full item is behind the link, on the tailnet.
- An item is posted once per raise. Its raise time is synced data, the same on every machine, never a time a coordinator first saw it: a session item's is the session record's `since`, the time it entered the state the item is about; a run item's is the time of the run event that put the run in that state; `scheduled_over_limit`'s is its `over_limit` event's. `raise::Item` gains `raised_at: Option<EpochMs>`, filled from those, and a kind with none is never posted. A session that waits a second time has a new `since`, so its second wait is posted too. Before posting, the coordinator looks for a delivered `away_post` naming the item's id and raise time, and after each try it writes one. The records sync, so a coordinator that takes over after a restart or a handover skips what any coordinator already posted. A coordinator that stops between a post and its record posts that item once more. That is better than missing one.
- The digest is posted once per slot, the day's `digest_at` in `away.zone`. The coordinator checks once a minute: when the latest slot has passed and no delivered `away_post` names it, it posts it, with `from` the previous delivered slot, or 24 hours back if there is none. A slot missed while no coordinator was acting is posted as soon as one acts. Only the latest slot is posted, never a backlog of missed ones.
- A post has 10 seconds. A post that fails or times out writes an `away_post` with `delivered: false`, and a timed-out post may still have arrived. Each item raise or digest slot is tried at most five times, counted from those synced records, waiting 1, 2, 4 and then 8 minutes from the latest failed try, or the receiver's `Retry-After` when it gives a longer one; after the fifth it is dropped. A coordinator that takes over after a restart or a handover continues the same count, so a slow receiver sees one raise at most five times. After three failures in a row, the coordinator raises "Webhook not delivering" (`webhook_failing`) on its own attention list, with the status or error and what to check, and clears it at the next `2xx`. That item is never posted to the webhook. The webhook's URL never reaches a log line, since a chat webhook's URL is its secret.
- The link uses the Tailscale address, so it opens only on the tailnet. The daemon still binds only to Tailscale and localhost. The post is outbound, as GitHub and gateway calls are.
- `gateway_unhealthy` and `placement_waiting` are each machine's own (`attention.rs`). The coordinator posts only its own. This is noted on the setting.

### The digest

`digest::since(store, from)` returns five sections, in this order. Within a section, entries are ordered by project and then by issue number or schedule name, never by time:

1. **Needs you now.** Every item standing now, with its kind's title.
2. **Wedged since.** Factory runs that ended `stuck` with a run event after `from`, with their code, and in the browser the stuck comment's first line, which the webhook's digest leaves out. Scheduled sessions that went stuck, failed, or reached their limit after `from`.
3. **Ready for review.** Runs that reached `factory:pr-open` after `from`, each with its pull request. Runs the factory merged after `from` under [council.md](council.md) CN8 are listed here too, under **Merged by the factory**, each with its squash commit, and issues held after `from` by [stuck-rounds.md](stuck-rounds.md) SR7 under **Held**.
4. **Ended without a merge.** Runs that ended after `from` with their pull request closed unmerged, or their issue closed (P2's `abandon_closed`). Foundry has no "reverted" state. This section is the closest thing it has, and says so in its heading's help text.
5. **Scheduled sessions.** Each slot fired after `from`: the schedule's name, the machine, the end state, the turns taken, and the time from start to end.

`from` filters by the timestamps the events carry, as `limits.minutes` already reads them. Nothing is ordered by them.

In the browser, `Away.tsx` keeps its sessions card. It adds a **Fleet** section above it, from `GET /api/digest?since=<when it went away>`, under the same rule as the card: only while the browser's "Catch-up when you come back" (`notify.away`) is on, and after the same absence (`AWAY_MS`, two minutes). Turning catch-up off hides both. A browser that has never been open has no absence, so it shows neither, as the card does today; the digest's own 24-hour fallback is the webhook's. Each entry links to its run, session or pull request. An empty section is left out, and an empty digest shows nothing, as the card does today.

### The trail

`schedule_event` is a factory-style record: its own table, its own sync cursor, and sent on a link only when both ends speak `AWAY_SINCE`. One record is `{ schedule, slot, writer, seq, at, event }`, and `event` is one of:

- `fired` (coordinator)
- `placed { machine, workspace }` (coordinator)
- `place_failed { reason }` (coordinator)
- `started { session }` (owner)
- `state { to: "working" | "ready" | "waiting" | "stuck" | "failed", turns, tool_calls, waiting_for: Option<String> }` (owner). `waiting_for` is the tool name of a permission prompt, never its input.
- `over_limit { action }` (owner)
- `limit_done { action }` (owner), where `action` is the one done, or `resumed` when a person's answer carried the session past its limit
- `ended { code }` (owner)
- `archived` (owner)

Each event is written by the machine that saw it, so a machine writes only its own records. Turns and tool calls are the counts P1 already keeps. No event holds a prompt, a message, a question's text or a tool's input. The question shows in the item while it stands, as today.

Records older than 90 days are dropped by each machine from its own store, as `usage.rs` drops its rows.

`GET /api/schedules/{id}/runs` returns a schedule's slots, newest slot first, each with its events. Ordering by slot is allowed: the slot is the schedule's own key, not a record's write time. Settings → Schedules gains a **History** link on each row, which shows them.

### What did it do, and why

For any item in the digest, a person can follow this chain without asking anyone:

- **A factory run:** the run's events (`GET /api/factory/runs/{id}`, already there) give each step and its cause. Its sessions' records give each machine and transcript path. Its stuck comment on the issue gives the reason in words.
- **A scheduled session:** its slot's trail gives when, where, each state and why it ended. Its session record gives the transcript path.
- **The transcript itself** is Claude Code's own file on the owning machine. Foundry points to it and never copies it. The terminal, while open, is still the source of truth (P1 D5). Once it is closed, the transcript is.

## Settings

- Settings → Notifications, the page that already holds this browser's catch-up toggle, gains a fleet section, **When nobody is watching**, below its browser choices. It sets the fleet's `away` key, for every machine and browser:
  - "Morning digest at", with a time and a zone, default 07:30 in the browser's zone when first saved;
  - "Send to the webhook": a checkbox for each kind in U8;
  - a line per machine that can act as coordinator, saying whether it holds `notify-webhook`, linking to its machine page.

  The page's nav summary gains "digest 07:30 · webhook on 2 of 3", or "digest 07:30 · no webhook". No new Settings category is added: catch-up is set in one place.
- A machine's page, under "Kept on this machine", gains **Notification webhook**, Set or Not set, with Set or Replace, through P3's secrets route. `storable` and `is_hidden_name` (`secrets.rs`) gain the name.
- The New task dialog's Repeat block gains "Stop after", a number of minutes, default 120, and "Then", a select of "Interrupt it and leave it open" (`park`), "End it" (`stop`), and "Only tell me" (`notify`).
- Each Settings → Schedules row shows its limit and action, "120 min, then interrupt".

## Changes to other documents

- `AGENTS.md`, Invariants, after "A session on a fleet machine is a terminal a person can open, never a headless agent.": "Open means anyone can open it at any time and take it over. It does not mean someone is watching. Work that starts while no one watches is bounded and reported as [unattended-work.md](docs/specs/unattended-work.md) says."
- `README.md`, at the end of "A control plane, not a harness": "When nobody is watching, Foundry bounds what that work may do, stops a scheduled session at its time limit, and lists everything that needs a person in a morning digest ([docs/specs/unattended-work.md](docs/specs/unattended-work.md))."
- `P4-schedules.md`:
  - Goal: "No browser needs to be open and nobody needs to be at the keyboard." becomes "No browser needs to be open and nobody needs to be at the keyboard when it runs. What it did is in the next morning's digest, and the digest's reader owns it ([unattended-work.md](unattended-work.md))."
  - Out: "Marking scheduled workspaces in the sidebar." and "Notifications." are each followed by "See [unattended-work.md](unattended-work.md), which marks a scheduled session's record and adds one webhook."
  - The `Schedule` struct gains `limit_minutes` and `on_limit`, with a pointer here.
- `P1-core.md`, D5: unchanged. It already says what this spec relies on.
- `docs/install.md`, "Set up the factory": B6's ruleset, as a step before the factory is turned on.
- `docs/guide/`: the fleet section of Settings → Notifications, the digest, the limit in New task, and History in Schedules.
- `docs/code-map.md`: a row for `crates/foundryd/src/digest.rs`, "The morning digest and the webhook: what changed since a time, and posting it".
- `docs/specs/README.md`: a row for this spec.
- A new ADR, with the next free number on `main`, `unattended-work-is-owned-by-the-digest-reader`, records U1, U4, B1 and B6. B1's record names [council.md](council.md) CN8 as the one path on which the factory merges. Its `## Code` list names `crates/foundryd/src/digest.rs` and `crates/foundryd/src/schedule.rs`.

The `AGENTS.md` row:

| Area | Code | What to build | Area rules | Plan |
|------|------|---------------|------------|------|
| Unattended work | `crates/foundryd/src/digest.rs`, `crates/foundryd/src/schedule.rs`, `crates/foundryd/src/attention.rs`, `web/src/Away.tsx`, `web/src/SettingsNotifications.tsx` | `docs/specs/unattended-work.md` (its Cut section names each issue's files) | none | none |

## Testing

- **Contract** (`claude_contract.rs`, `#[ignore]`, `FOUNDRY_CONTRACT=1`), written and run first within issue B, before its limit code, as task 1 of [scoped-session-credentials-plan.md](scoped-session-credentials-plan.md) runs first: Escape typed into Claude Code during a long turn leaves it idle and taking input, and its next prompt is taken. A `SessionStart` hook input holds `transcript_path`, and the file exists.
- **Limit:** with a `FakeClock`, a scheduled session passes its limit once, and each action does what U4 says. A resumed session is not parked again, a session waiting on a prompt when its limit passes is left at it, with its waiting item standing, and once answered gets `over_limit` and `limit_done { resumed }` and keeps working; a session that goes `waiting` after `over_limit` is left at its prompt, gets `limit_done { resumed }`, and is not parked once answered, and a parked session resumed by a person after `limit_done` is not parked again. A session adopted by a restarted daemon with `over_limit` and no `limit_done` gets `limit_done` if it is `ready` (a park) or ended (a stop), is parked or stopped again if it is working, and gets `limit_done { resumed }` if it is waiting; the item stands throughout and is not raised twice. An Escape that does not interrupt is sent again on the next two checks, and then the item says it could not park the session. An adopted session 90 minutes into a 120-minute limit is parked 30 minutes later by the wall clock, and one whose slot was hours before its `started` event is aged from `started`. A session from New task is never checked, and neither is a scheduled session that is ready at the end of its prompt, nor one a person prompts again after it was ready, before or after a restart. An adopted session reads its limit from its schedule, and the default when the schedule was removed.
- **Bounds:** a session with `origin` set and factory options is refused at start (B7). `factory.autonomy: merge` is still refused (B1, today's test, named in the ADR) until council.md's config issue lands; after it, `merge` without `review: council` loads as `pr` with a note (council.md, CN8).
- **Webhook:** against a local stub, one post per item raise, whose `what` is the kind's fixed sentence and holds none of a `run_stuck` reason or a session's question, `session_failed` for a failed scheduled session posted under the default kinds, and no `session_waiting`, `session_stuck` or `session_failed` posted under the default kinds for a session with no `origin`, none for a kind not chosen, none from a machine that is not acting. A new acting coordinator, with the first one's `away_post` records synced, posts neither the items nor the slot again. A scheduled session that waits, is answered and waits again with a new `since` is posted twice, and a coordinator that takes over with the first post's `away_post` synced posts only the second. A slot passed while no coordinator acted is posted when one does, and only the latest of several. A stub that fails three times raises `webhook_failing`, which clears at the next `2xx`; a stub that always fails or times out gets one raise five times, at 0, 1, 3, 7 and 15 minutes, and then none; a new acting coordinator, with three failed tries synced, makes only the last two, and none for a raise or slot already dropped; a `Retry-After` longer than the wait is honoured; and no log line holds the URL. The digest posted once at `digest_at` across a DST change in its zone.
- **Digest:** each section from a store built by hand. Ordering by project and number, whatever the timestamps. A run that went stuck before `from` and is still stuck shows under "Needs you now" and not under "Wedged since".
- **Trail:** each event written by the machine named, and none by another. Records past 90 days dropped. No event holds prompt or message text, checked by writing a session whose prompt, question and tool input each hold a marker and finding the marker in no record.
- **Protocol:** `AWAY_SINCE` gates `away`, the new `Schedule` fields, `schedule_event` and `away_post` on the link, as P4's family is gated. A copy merged from an older peer keeps them.
- **Web:** the Fleet section in `Away.tsx` after `AWAY_MS` and not before it, and never with `notify.away` off; the **When nobody is watching** section of Settings → Notifications; the New task limit fields; History.

## Acceptance criteria

1. A schedule at 02:00 with a 10-minute limit and `park`, whose prompt runs longer, is interrupted at 02:10. It stays open and idle, and "Scheduled session over its limit" is raised and posted to the webhook.
2. A scheduled session that stops on a permission prompt at night is in **Need you**, is posted to the webhook, and is listed under "Needs you now" in the morning digest, with the tool it waits for.
3. The morning digest lists the night's stuck runs with their codes, its `pr-open` runs with their pull requests, any run that ended without a merge, and every scheduled slot with its end state.
4. For a scheduled session that ended overnight and whose terminal was closed, Settings → Schedules → History shows when it ran, where, each state, and why it ended, and its session record names a transcript file that exists on that machine.
5. The factory still never merges unasked, except under council.md CN8, and never closes an issue, and a scheduled session never runs with permissions skipped.
6. `AGENTS.md`, `README.md` and P4 say the same thing about who owns work started while nobody watches.

## Cut

Four issues, in a line from A, with B and C beside each other after it.

| # | Issue | Files | Blocked by |
|---|---|---|---|
| A | `AWAY_SINCE`, the `away` key, the `Schedule` fields, `origin` and `transcript` on the session record, `schedule_event` and `away_post` with their tables and sync | `foundry-proto/src/{factory,messages,record,settings}.rs`, `web/src/generated/wire.ts`, `foundryd/src/coordinator.rs`, `foundryd/src/coordinator/merge.rs`, `foundryd/src/store/mod.rs`, `foundryd/src/sync/mod.rs`, `foundryd/src/attention.rs` (its exhaustive matches) | none |
| B | The limit and its actions, `origin` set at placement, `transcript` from the hook, `cleanupPeriodDays`, the trail's owner events, the B7 refusal, and the contract tests, written and run first | `foundryd/src/schedule.rs`, `foundryd/src/placement.rs`, `foundryd/src/sessions/{mod,hooks,claude}.rs`, `foundryd/src/raise.rs` and `foundryd/src/attention.rs` (the `scheduled_over_limit` kind), `web/src/generated/wire.ts`, `web/src/attention/attention.ts` (its title), `foundryd/tests/claude_contract.rs`, `docs/claude-code-contract.md` | A |
| C | `digest.rs`, `GET /api/digest`, the webhook, `notify-webhook` in `secrets.rs`, the coordinator's daily post, `GET /api/schedules/{id}/runs` | `foundryd/src/digest.rs` (new), `foundryd/src/lib.rs`, `foundryd/src/api/{mod,schedules}.rs`, `foundryd/src/secrets.rs`, `foundryd/src/daemon.rs`, `foundryd/src/raise.rs` and `foundryd/src/attention.rs` (`Item.raised_at` and the `webhook_failing` kind), `web/src/generated/wire.ts`, `web/src/attention/attention.ts` (its title), `docs/code-map.md` | A |
| D | The web: the Fleet section of the catch-up, the fleet section of Settings → Notifications, the machine page's webhook row, the New task limit, History. The document changes | `web/src/{Away,SettingsNotifications,MachineKept,SettingsSchedules,NewTask,Composer,settingsNav,SettingsPage,api,scheduleApi}.ts(x)` and tests, `AGENTS.md`, `README.md`, `docs/specs/P4-schedules.md`, `docs/specs/README.md` (the row to `built`), `docs/install.md`, `docs/guide/`, the ADR | B, C |

## Risks

- **The digest's reader may not read it.** Foundry cannot make anyone look. The webhook moves the digest to wherever the person does look, and the limit bounds what a scheduled session does meanwhile. The factory's own bounds stand whether or not anyone reads anything.
- **Escape is a keystroke, not an API.** If a Claude Code release stops treating Escape as an interrupt, `park` falls back to `notify`, and the contract test that runs with each update catches it.
- **B6 rests on GitHub settings.** A repo without the ruleset lets a build session force-push with the login's token. The install guide requires it, and nothing in Foundry checks it yet. Foundry cannot hold this from inside.
- **One coordinator posts.** A fleet whose acting coordinator lacks the webhook secret is silent outside Foundry, and Settings → Notifications says so in its nav summary.
