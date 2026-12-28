# Settled sessions

Product: Foundry. A change to P1's sessions and terminals.

Status: approved 2026-12-12 after four council rounds (Claude, Gemini, Grok, Astra, GLMu). Every seat ended with no blocker. The final round's optional notes and Astra's last case are folded in below. See [docs/specs/README.md](README.md) for build status.

## Why

A session Tom is watching can end and then vanish, and he has no way back to it. He has seen this several times.

The daemon keeps the session record through every close. Nothing in the close or archive code deletes it. The vanish happens in `web/src/fleet.ts`, which stops listing any session whose terminal record is deleted. Of those, it keeps only the workspace's newest as `ended`, and that one goes too once the workspace record is deleted. `web/src/panes.ts` then navigates away from a terminal whose record is deleted. Each of these paths deletes a session's terminal record:

- **End** on a running session.
- **Clear**, **Clear N ended in <workspace>**, and the board's **Clear N ended** for as long as the board has it (Flow Board removes it).
- **Archive**, by hand or by the tidy. The tidy archives a merged workspace quiet for 1 hour, and an idle, at-rest session counts as quiet. Since #1283 it also archives an unshipped workspace quiet for 24 hours. The 1-hour archive is the likeliest path to Tom's vanish while he wasn't looking, but nobody has confirmed it.

Foundry also keeps nothing that could bring the conversation back. Claude Code writes each conversation to a transcript and reopens it with `claude --resume <id>`. Every hook carries `session_id` and `transcript_path` (`docs/claude-code-contract.md`), but Foundry reads neither for a session a person started.

## Goal

A session in which Claude got a prompt never vanishes when its terminal closes. It settles. For 7 days after it ended, the Jump palette lists it and its terminal page stays. **Resume** opens the last conversation that got a prompt in a new terminal, in the same folder. That works even after the workspace was archived, as long as its branch is still there. Resume also works on an ended session whose terminal hasn't been cleared.

Exit criterion: let a session exit and clear its terminal, or End it while it runs, and then archive its workspace. Then, within 7 days and from any machine's UI, Resume brings the conversation back in a terminal, with Claude's earlier turns in it.

## Scope

In:

- Four new fields on the session record, for sessions a person started: two captured from the prompt hook, one from the launch, and one naming the session a Resume replaced.
- A session is settled by a rule over records that already exist. No path writes a settle.
- The web lists settled sessions in the Jump palette, and a terminal page stays on a session that settles.
- `POST /api/sessions/{id}/unsettle`, carried to the machine that owns the session.
- `POST /api/sessions/{id}/forget`, carried to the machine that owns the session, which deletes a resumable session's record by hand.
- When Resume needs it, the archived workspace's worktree is restored from its kept branch, at the folder Claude ran in.
- The owner deletes a settled session's record 7 days after it ended.

Out:

- Vims runs, and every factory session other than a build session (the gate, review, arbiter and Director sessions). Foundry never captures a conversation for them, so they never settle, and their ending, sweep and archive stay as they are today. The records of those factory sessions still expire, as [Expiry](#expiry) says for a session without a conversation. What Foundry records of a Vims run is in factory records, which expiry doesn't touch.
- A factory build session's own Resume, which goes through the factory (#2057). A build session is the factory session whose start names its run (`run` on the session record). It records its conversation like any session a person started, but the web lists it only while its run is stuck, and nobody unsettles or forgets it by hand. Its ending, the factory's sweep and archive stay as they are today, and expiry still deletes it 7 days after it ended.
- Shells and sessions with no prompt. They have no conversation to resume, so they go as today. A session's record then expires as [Expiry](#expiry) says.
- A title taken from the brief. A brief stays out of records as P1 says. A settled entry shows its name if it was renamed, otherwise its workspace's name and its model.
- Copying the transcript or the scrollback anywhere.
- A setting for the 7 days.
- Running the project's setup when restoring a worktree.

## Decisions

| # | Question | Decision |
|---|---|---|
| S1 | What settling keeps | Only the session record, which survives every close today. The terminal record, the holder and its scrollback go as today, and archive still removes the worktree. Settling adds a few short strings to a record and creates no files |
| S2 | Where the conversation lives | In Claude Code's transcript, which Foundry never copies or deletes. Claude Code deletes transcripts after `cleanupPeriodDays`, 30 days by default, so the 7-day window ends well before that |
| S3 | Which conversation | The `session_id` of the newest `UserPromptSubmit`, not `SessionStart`. After a prompt in conversation A and then `/clear`, Resume opens A until a prompt goes into the new conversation. A session that never got a prompt has no transcript to resume. A session already running when this ships picks one up at its next prompt. A `session_id` that is empty or starts with `-` is ignored, so it can never reach the command line as a flag |
| S4 | Which sessions | Those `is_factory` does not mark, and factory build sessions: the factory sessions whose `run` names their run. Foundry captures nothing for the other factory sessions or for Vims runs, and settling needs a captured conversation. A build session settles like any other, but the web lists it only while its run is held up as stuck, reading `Stuck. Resume it, or retry for a fresh run.`, `Stuck. Resume it.` or `Stuck. Retry for a fresh run.` when the run offers only that one, or `Stuck. Set factory:ready to start a fresh run.` when it offers neither, and offers the factory's Resume for it where the run can take one (#2058), never this spec's, and no Forget. A session with `resumed_from` set whose `run` is the attempt after a stuck run counts as that stuck run's build session: a factory resume started it and its answer was lost, so the attempt it names was never written. Unsettle and forget answer `409` for it, whatever its state: it resumes only through the factory |
| S5 | What counts as settled | A session record that is not deleted, has `conversation` set, and whose terminal record is deleted. It is derived from those records, so End, Clear, both Clear-alls, Archive and the tidy need no change. No settle write exists, so the close, exit and hook writes have nothing to race. End deletes the terminal record before the follower writes the ended state, about 100 ms later. The web keeps the page from the terminal's deletion. Listing, the age, the deadline, Resume and expiry all wait for the ended state, because `since` is the old state's until then. A session is **resumable** when its record is not deleted, its state is ended, it has `conversation` and its `since` is less than 7 days in the past (S6), whether or not its terminal has been cleared |
| S6 | How long | 7 days from the session's `since`, which the owner sets with its wall clock in Unix milliseconds when the state becomes ended. That clock, not the tidy's sleep-counting clock, measures the 7 days, and nothing orders records by it. The window counts from the end, not from Clear, so a session that ended 8 days ago and is cleared today is gone at once |
| S7 | What Resume starts | A new session, with a new session id, in the same workspace, with the same model, started the way New session starts one (gateway, skills, hooks), running `claude --resume <conversation>` with no first prompt. Its record starts with the old session's `name`, `conversation`, `transcript` and `folder`. It also carries `resumed_from`, the old session's id. Only once that record is written is the old terminal closed, if it is still there, and the old record deleted. If `--resume` fails and Claude exits, the new session is resumable itself, and its page shows Resume. A crash between the two writes leaves the old record and its replacement. A retry finds the replacement by `resumed_from` and only finishes the old one (see Unsettling). A failed Resume never loses the conversation. The factory's resume of a stuck run ([P2-factory.md](P2-factory.md), step 4) is the one case that sends a first prompt: it starts the same way as a factory session, with the factory's flags, token and hub, as the run's next attempt, and its first prompt says a person resumed it |
| S8 | Restoring an archived workspace | From the workspace's deleted record, which the store keeps with its full body (name, project, branch, base). The worktree is recreated from the local branch at the session's `folder`, under the workspace's lifecycle lock and then `lock(project)`, the order archive and start use. The record is written again under the same id with a newer version and `setup` cleared, through the same project-in-settings check a new workspace passes. If that write fails, the restore removes the worktree it just added, as create does, and keeps the branch. Claude finds transcripts by the folder they ran in, so the folder has to match |
| S9 | Peers on an older release | The unsettle route is new. Its constant is `SETTLE_SINCE`, set to `PROTOCOL + 1` as `main` has it on the day it is built. The carry layer sends the route only on a link at that protocol or later, and any other link answers `503` naming the cause. The new record fields are `#[serde(default)]`, skipped when empty, and optional in TypeScript |
| S10 | A settled session whose transcript is gone | Unsettle answers `410` with `{"error": "The conversation is gone"}`. It deletes a settled record, or clears the new fields of a session whose terminal is still there. It never starts a `claude --resume` that cannot work |

## How it works

### The record

`Session` gains four fields, each `#[serde(default)]` and skipped when empty:

- `folder`: the folder Foundry launched Claude in, as Foundry computed it. Written in the session's first record. The hook's `cwd` is not used, because it can move after a `cd` and Claude Code reports it with symlinks resolved.
- `conversation`: the `session_id` of the newest `UserPromptSubmit` (S3).
- `transcript`: that hook's `transcript_path`.
- `resumed_from`: on a session Resume started, the id of the session it replaced (S7).

The owner sets `conversation` and `transcript` on the session's live body under its lock, and writes the record when `conversation` changes, even when the state does not. That write leaves `since` as it is. If `folder` is empty then, as on a session started before this release, the same write sets it to the workspace's folder as Foundry computes it, legacy folder included. Every later write of the body carries all four, the exit write included. None is set for a session `is_factory` marks, unless its factory start names its run (S4). These are paths on the owner's disk, synced to peers on the private tailnet like the rest of the record. They hold no secrets.

### Expiry

On each tidy pass, the owner's `sessions` deletes each of its own settled records whose `since` is 7 days or more in the past by wall clock. It never closes a terminal. An ended session whose terminal Tom kept stays, as today, and past 7 days its page no longer offers Resume. The deleted record is written without the new fields. The web also hides a settled session past 7 days by the browser's clock, so an owner that is offline, or has left the fleet, leaves no stale entry behind.

An ended session without a conversation can't be resumed, and the web shows it only on a live workspace. The same pass deletes each of the owner's own once its terminal and its workspace are both deleted or have no record. It doesn't wait 7 days, and `since` can be unset. While either record is live or can't be read, the session stays.

A pass deletes at most 50 sessions, settled or not, lowest record version first, and the next pass takes the rest. Each deletion is its own synced write, and the store is held for the whole pass, so the limit keeps a large backlog from holding up the daemon's other work for long.

### The tidy and the offline view

- The tidy's unattended check is unchanged. It already counts every session record that is not deleted, settled or not, so settling widens no archive. When expiry deletes a workspace's last session record, the workspace can then qualify for the 24-hour archive.
- When the owner is offline, `as_seen` in `sync/mod.rs` returns an ended session's record unchanged, `state` and `since` both, if it has `conversation`. A settled session then stays settled, with its age, and not live (`Record<Session>::is_live`). Any other session still becomes `Unreachable` as today. A build session with `conversation` is kept as it is too, like a person's, so the web and every other caller of `as_seen` show it ended. Only the factory reads an offline owner's build session as unreachable: `seen_session` in `factory/worker.rs` marks it `Unreachable` before `as_seen`, which the factory relies on. The UI tells that the owner is unreachable from the machine's status.

### Unsettling

`POST /api/sessions/{id}/unsettle`, with no body.

- The carry layer sends it to the session's owner. An unknown or offline peer, or one below `SETTLE_SINCE`, gets `503` with the cause, and nothing is sent.
- The owner holds a per-session unsettle lock in `sessions` from its first check to the old record's deletion. A settled session is no longer in `live`, so it has no other lock.
- It first looks for a replacement (the next bullet but one), so a retry finishes a half-done handoff even when the transcript has gone since.
- It answers `409` with `{"error": "This is a factory session. It resumes through its run."}` for a factory build session (S4), whatever its state, and changes nothing.
- It answers `404` when the session is not its own, not resumable, or past its 7 days. It answers `410` only when the file at `transcript` is confirmed missing (S10). If the terminal is still there, `410` clears the new fields and keeps the record and the terminal, which then show no Resume. Any other error reading it answers `500` and keeps the entry.
- If a session of this owner that is not deleted has `resumed_from` naming this one, a crash left the handoff half done. The owner closes the old terminal if it is still there, deletes the old record without its new fields, and answers `200` with that session's terminal. A forget (see Forgetting) of a session that is resumable and its own and finds such a handoff finishes it the same way, keeps the replacement, and answers `204`, since the old record is then deleted. A forget of a session that is not resumable answers `404` and changes nothing, even when such a handoff is half done. A stop after the replacement's terminal started but before its session record was written must also end, after a restart and a retry, with one replacement terminal and one session. The build plan picks how, and a restart test at that point proves it.
- If the workspace was archived, the owner restores it (S8) or answers `409` with the reason: the workspace was detached and has no branch, its branch is gone, its branch is checked out in another worktree, the folder is taken, the project was removed from settings, or `folder` is neither the workspace's id folder nor its old branch-named folder, compared as Foundry computes both. A folder that is already a git worktree of the project on the kept branch is a restore that stopped before its record write. The owner writes the record over it and goes on. A workspace that is live by the time the locks are held is not restored again, so two settled sessions in one archived workspace restore it once.
- It then starts the new session, after releasing the restore's locks, since starting a session takes the lifecycle lock itself. It then closes the old terminal if it is still there, deletes the old record without its new fields (S7), and answers `200` with `{"terminal": "<id>"}`. If the start fails after a restore, the restored workspace and the old record both stay, so a retry only has to start the session.
- A second call for the same session answers `404`. If a reply is lost (`504`), the new session still shows up in the lists.

### Forgetting

`POST /api/sessions/{id}/forget`, with no body, is carried to the session's owner like unsettle, under its own constant `FORGET_SINCE`. The owner takes the session's unsettle lock and answers `409` with `{"error": "This is a factory session."}` for a factory build session (S4), whatever its state, changing nothing. Otherwise it answers `404` unless the session is resumable (S5) and its own. Otherwise it closes the session's terminal if it is still there, deletes the record without its new fields as expiry does, and answers `204`. It never restores a workspace or starts a session. The conversation stays in Claude Code's transcript.

### The web

- `fleet.ts` lists each settled session as its own entry once its state is ended. That includes a settled session whose workspace record is deleted too. A settled session never fills the workspace's single `ended` slot, which stays only for sessions that did not settle. A factory build session (one with `run`) fills it as before, whatever its run's state, even with `conversation`. The workspace name comes from the workspace record, deleted or not. The browser's state already carries deleted workspace records (`state_snapshot_for` sends every stored record), and only `fleet.ts` skips them today.
- The Jump palette (`⌘K`), which Flow Board keeps, shows settled sessions with an empty query as well as on a search, under `Ended sessions` with how many there are; with an empty query it lists the first three and a `Show <n> more` row that lists the rest. Each entry reads its name, with `<workspace> · <model>` below it (only `<model>` when the name is the workspace's, and `· workspace archived` after it when its workspace record is deleted), and how long ago it ended in a column at the right. The name is the rename, or the workspace name when there isn't one. On a wide screen the preview beside the list says when it ended, until when it can be resumed (or that its machine is unreachable), that its workspace was archived or what is open in it now with what the workspace changed, and that opening it leads to Resume, then what Tab lists. An entry never reads `Failed`. Entries come after the live ones, and each machine's are ordered by that owner's record version, newest first. Choosing one opens its terminal page. It doesn't resume by itself, and settled entries aren't offered for `Open beside`. Tab on an entry, or its actions button, lists `Resume`, which resumes it as the page's button does and opens the new terminal, then `Open its page` and, while its workspace is live, that workspace's menu items from `Changes in` to `Archive`. The palette stays open while that Resume runs, back on the list with the entry reading `Resuming…` and a line at its foot reading `Resuming <name>…`, then closes on the new terminal. `Esc` closes it and the Resume carries on; opened again, the palette still shows the entry `Resuming…` and that line, and its list leaves `Resume` out until the call answers, so one press resumes once. When the call answers, that palette closes too, on the new terminal or so the refusal shows. `Resume` is left out while its owner is unreachable, and a refusal closes the palette and shows as `Could not resume <name>: <reason>.` On a narrow screen, which has no preview beside the list, the entry's preview sits above that list: when it ended, until when it can be resumed and what is open in its workspace. An entry whose owner is unreachable says so.
- `panes.ts` doesn't leave a terminal whose session has `conversation` once its terminal record is deleted, even before the ended state arrives, except for a factory build session's, which stays only as the next bullet says. That holds for a reload of its URL and for either side of a split. In place of the terminal the page shows the name and the workspace, then, once the state is ended, `Ended. You can resume it until <date>.` and **Resume**. Resume is disabled until the state is ended and while the owner is unreachable. It shows `Resuming…` while the call runs, and the reason of any `409`, `410`, `500` or `503` that comes back. After a `409`, a `Forget` button under the reason asks `Forget <name>?` (`Foundry stops listing it, and Resume can no longer open it. Claude Code keeps its transcript.`, `Cancel`, `Forget`) and then posts `/api/sessions/{id}/forget`; the page then leaves as it does on a `404`. A `404` leaves the page as a closed terminal does today. Resume opens the new terminal at its own URL. The page of a resumable session whose terminal is still there shows **Resume** beside `Clear`. A settled session that expires or is resumed in another tab leaves the page as a closed terminal does today.
- A factory build session (S4) is listed only while its run is held up as stuck: on that run's Flow card, among its sessions, where its row reads `Stuck. Resume it, or retry for a fresh run.`, `Stuck. Resume it.` or `Stuck. Retry for a fresh run.` when the run offers only that one, or `Stuck. Set factory:ready to start a fresh run.` when it offers neither, and in the Jump palette, whose preview of it says the same in place of until when it can be resumed. While its project's factory status is unknown, as before the first status arrives or after a full state, it stays listed too: `buildSessionLetGo` in `fleet.ts` is the one rule the listing and its page both read, so a build session is listed exactly while its page is kept. Only a build session whose run is held up as stuck reads either line. While its status is unknown, its palette preview reads `Ended. It resumes through its run.`, as its page does, and tells nobody to start a fresh run. Its terminal page shows the name and the workspace, then, once the state is ended, `Ended. It resumes through its run.` while that status is unknown. While its run is held up as stuck, the page shows the run's reason there instead, with **Retry** and the factory's **Resume** side by side, each where the run offers it, and it shows the same under a terminal that is still there once its state is ended. The page never offers Forget. `panes.ts` keeps that page, at its URL and on either side of a split, only while its run is held up as stuck or its project's factory status is unknown. Once that status is known and does not hold the run as stuck, the page leaves as a closed terminal does today, and so does either side of a split that shows it. A session with `resumed_from` set whose `run` is the attempt after the stuck run is listed, and its page kept, by the same rule, as that stuck run's build session (S4). The Resume that this page, the run's Flow card and its preview offer asks the factory ([P2-factory.md](P2-factory.md)) and never calls unsettle. No palette entry or dialog offers it Resume, and the End and Archive dialogs do not promise it can be resumed.
- The End dialog for a session with a conversation reads `End <name>? You can resume it for 7 days.` The Archive dialog adds one line when the workspace has such a session: `Its sessions can be resumed for 7 days. Uncommitted files are still lost.`

## Checked before the build

| Claim | How it is checked |
|---|---|
| `UserPromptSubmit` carries `session_id` and `transcript_path` | Already listed in `docs/claude-code-contract.md`. `claude_contract.rs` gains assertions for both fields, since the daemon now reads them |
| `claude --resume <id>`, with the flags Foundry passes, reopens the conversation and its earlier turns in a folder that was deleted and recreated at the same path | A new `#[ignore]` test in `claude_contract.rs`, run by hand before the unsettle issue's pull request, with the result pasted (two model calls: the turn and the resumed turn) |

## Testing

Tests come first, as for every change.

- `fleet.ts`: with End, Clear, Clear N ended and Archive as the record sequences they write, a session with a conversation is listed once as settled, including when both its terminal and workspace records are deleted. A session without one goes as today. A shell and a session cleared together: the session settles and the shell goes. Settled sessions never take the workspace's `ended` slot, but an ended build session does, for a building, pr-open or stuck run and with no factory status. An entry past 7 days by the browser's clock is hidden, including in a palette left open across the deadline.
- `panes.ts`, End's real order, for a session idle for more than 7 days: the terminal's deleted record arrives, navigation effects run, then the ended session arrives. The URL and both panes of a split stay throughout. No deadline or listing shows until the ended state, and then Resume turns on. A factory build session's page, and either side of a split, stays while its run is stuck or its project's factory status is unknown, and leaves once that status is known and does not hold the run as stuck.
- One end-to-end daemon test per path (End, Clear, Archive by hand, the tidy's 1-hour archive) leaves the session record undeleted, ended, and with its conversation.
- `sessions`: `folder` is in the first record, and a session started before this release gets it with its first capture. The capture write keeps `since`. `conversation` and `transcript` follow the newest `UserPromptSubmit`, including prompt A, `/clear`, End (still A), and then prompt B (B). All three survive the exit write and a daemon restart, and are written when the state does not change. A factory session gets none, unless its start names its run: a build session gets all three. An empty `session_id`, or one starting with `-`, is ignored.
- Expiry, with an injected wall clock: a settled record is deleted at 7 days and not before, without its new fields, and another machine's records are never touched. An ended session whose terminal was kept is not deleted, and its terminal stays. After a workspace's last session record expires, the workspace qualifies for the 24-hour archive. An ended session without a conversation, with or without a `since`, is kept while its terminal or its workspace is live or can't be read, and deleted on the first pass after both are deleted. A settled session in the same workspace still waits its 7 days. With 51 to delete, a pass takes 50 and the next takes the last, and sessions that are kept don't count towards the 50.
- `as_seen`: an offline owner's ended session with a conversation keeps its state and `since` and is not live. An offline owner's ended build session with a conversation is kept as it is by `as_seen` too, and only the factory's `seen_session` reads it as `Unreachable`.
- Unsettle, with a fake `claude` that records its arguments: each answer in its list. The new record carries the conversation before the old one is deleted. A stop between those two writes, then a retry, ends with the replacement found by `resumed_from` and no old record, also when the replacement has already exited and the old terminal was never cleared. A fake that exits at once leaves one resumable session whose page shows Resume. Unsettle on an exited session whose terminal is still there closes that terminal. An archived workspace comes back at `folder` under the same id, with a newer version and no `setup`. Two settled sessions in one archived workspace, resumed one after the other, restore it once and open their own conversations. A restore whose record write fails removes its worktree, and a restore stopped before that write is finished by the retry. Each `409` case changes nothing. A missing transcript answers `410` and deletes a settled record, or clears the fields of an uncleared one, and a read error answers `500` and keeps it. A second call answers `404`.
- Carry: the route runs on the owner. A peer below `SETTLE_SINCE` gets `503`, and other carried calls on that link still go.
- `record.rs`: a session with the new fields round-trips, and an older record still reads.
- Fleet, three daemons: a session on the second machine is ended, cleared and archived. The first machine's Jump palette lists it, and Resume starts the new session on the second machine.
- Web: the Jump palette's settled entries with an empty query, their order, the unreachable state, and no `Open beside`. The terminal page staying after a reload. Resume's pending and error states. The End and Archive copy.

## Acceptance criteria

1. Ending a session Tom is watching, one that got a prompt, leaves the page on it, showing Resume.
2. After End, Clear, Archive or the tidy's archive, a session that got a prompt is listed in the Jump palette on every machine.
3. Resume within 7 days opens the same conversation, with its earlier turns, in a terminal in the same folder. This works from any machine's UI, including after the workspace was archived.
4. Once a settled session is 7 days past its end, no UI lists it. Its owner deletes the record once it is online.
5. Settling creates no file on disk.

## Changes to other documents

- `P1-core.md`, the tidy paragraph: once expiry deletes a workspace's last session record, a dirty unshipped workspace can show the tidy's refusal where it showed nothing before.
- `P1-core.md`, `### Ending terminals`: ending or clearing a session's terminal settles the session when it has a conversation (this spec). A shell's terminal goes as today.
- `docs/claude-code-contract.md`: the daemon now reads `session_id` and `transcript_path` from `UserPromptSubmit`, and relies on `--resume`.
- `docs/specs/flow-board.md`: the Jump palette also lists settled sessions (this spec).
- `docs/feature-map/terminal.md`: the End, Clear and Cleanup steps, once built and driven.
- `docs/specs/README.md`: this spec's row.
