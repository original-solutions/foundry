# Readable Steps

Product: Foundry. A person opens any session, running or ended, and reads what it did, what failed and what the agent said, without reading its terminal.

Status: version 5, 2027-01-02. Tom approves it by merging [#3027](https://github.com/original-solutions/foundry/pull/3027), so the copy on `main` is approved. The council reviewed version 4 in four rounds: four of five seats ready, one ready with a change that is under Risks, none blocking. Version 5 fixes what the pull request's review found. See [docs/specs/README.md](README.md) for build status.

## Why

The terminal is the right place to run a session and a poor place to read one. Claude Code folds its work into lines such as `Ran 11 shell commands`, and what scrolled by is hard to find again. Most builds run while nobody watches, so the usual question is "what happened", asked afterwards.

The Steps panel is where the answer belongs: it is fed by the agent's own hooks and sits beside the terminal. Today it falls short in three ways:

- **It does not say what the agent said.** The daemon is given the agent's last message at the end of each turn. The peek and the cards show it. Steps does not.
- **It does not know that a command failed.** When a tool fails, Claude Code sends `PostToolUseFailure` and not `PostToolUse`. Foundry does not register that event for Claude, so no failure arrives.
- **It forgets.** The trail is in memory, the newest 200 steps. It goes when the daemon restarts, which every update does.

The idea comes from a comparison with T3 Code, which draws a session from structured events. Its view is better to read. Foundry keeps the real terminal, because it is how a person takes a session over, and because a new agent works in it with nothing to build.

## Goal

- Each turn in Steps ends with what the agent said.
- A failed step is marked, a failed command shows the end of its error, and the turn says how many failed.
- Steps is the same after a daemon restart, and can be read after the session ended, as long as Foundry keeps its record.
- A finished build's steps can be found and opened, from any machine, for 7 days after it ended.

Exit criterion: pick five builds that ended in the last 7 days, one of them stuck. On the day after a Foundry update, with only the Steps panel, a person can say what each did last, what failed and what it said at the end.

## Out

- **Replacing the terminal, or a box to write in.** A person types in the terminal, as today.
- **The output of a step that worked.** Version 1 kept it, with files that rotate, a second route and pages of older steps. Most of the risk and most of the work came from that part. The terminal has the output, and #3024 shows more of it there. It can be added to this design later.
- **More than the newest 200 steps.** That is today's limit. 2,149 of 2,318 sessions measured fit in it.
- **What the agent said between steps, and its thinking.** No hook carries them.
- **Vims runs.** Their sessions are not on a fleet machine.
- **How a command sent to the background ended.** No hook says. Such a step looks as it does today.
- **Diffs inside Steps, and filters.** An edit opens the Changes sheet, as today.
- **Steps first on a phone.** That changes what a person sees by default, so it would start as a Labs experiment.
- **A Labs switch for this spec.** Steps is a panel a person opens, and this adds to it. With a switch, a build that ran while it was off would have no history to read.

## Decisions

| # | Question | Decision |
|---|---|---|
| RS1 | Where steps come from | What the trail is fed today: the events each agent's own code hands to `Brief::note`. Never the screen |
| RS2 | How Claude's failures arrive | `PostToolUseFailure` is registered for every Claude session, with the tool matcher `PostToolUse` has. While a turn runs, it counts as `PostToolUse` for the session's state and for everything else that reads hooks, and only the trail tells them apart. Two kinds only mark their step and do nothing else: one that comes after the turn ended, and one a person's interrupt caused (`is_interrupt: true`) |
| RS3 | How a failure finds its step | By `tool_use_id`. A step keeps a hash of it that is the same on every build, in memory and in its file, and the API never sends it |
| RS4 | What is kept of a failure | The exit code, and for a command (`Bash`, and Grok's `run_terminal_command`) the last 1,000 characters of its error. For any other tool only that it failed: an edit's error can quote the file |
| RS5 | Where history is kept | One small file for each session, on the machine that ran it, replaced whole. Not in the store, not in a record, and never synced |
| RS6 | Which sessions have one | A person's, a scheduled one and a factory build. Gates, reviews, seats, rulings and the Director's keep their steps in memory only, as today. A review's session that a person resumes is a person's from then on, and starts with only `Resumed` |
| RS7 | How long | As long as the session's record |
| RS8 | Resume | The new session starts with a copy of the old one's steps, on the same machine. On another machine it starts empty |
| RS9 | Where a finished build's steps are opened | In the Jump palette, on a search, from the moment the web lets its terminal page go. That is when its session has ended and its run is not stuck, so also while its pull request waits to merge |

## What a step gains

All are optional on the wire, so an older UI or machine reads and sends steps as today.

- On a tool step: **`outcome`**, `failed` or `stopped` (a person interrupted it); **`code`**, a number; **`error`**, text.
- On the end of a turn: **`said`**, the agent's last message, its lines kept, the first 4,000 characters, and then `…` when there was more; and `outcome: failed` when the daemon takes that end as a failed model request. The `text` of that step stays empty. The peek's own copy, cut to 600 and cleared by the next prompt, stays as it is.
- One new kind of step, **`resumed`**, with the text `Resumed`. An older UI shows it as another tool, in a turn that looks unfinished until the next prompt.

For Claude, `stopped` is `is_interrupt: true` in the failure, and wins over a code. The code is the number after `Exit code ` at the very start of the error as it arrived, read before the error is cut to its end, and kept for any tool. When there is none, there is no code. A stopped step has neither `code` nor `error`. Another agent's step is `stopped` only when its event says so.

Failed tools, by agent:

| Agent | Last message | Failures |
|---|---|---|
| Claude | yes | yes |
| Grok | yes | when Grok sends `PostToolUseFailure`. Its translation (`grok_events.rs`) has to keep the event's name, `tool_use_id` and error for the trail. A command that ends with another code than 0 is not marked |
| Codex, Antigravity | yes | none, until a contract test shows how one arrives |

A turn that ends with a failed model request is another matter: it is marked for every agent whose ends the daemon already reads that way, Codex among them.

A step that is not marked looks as it does today, and is never called a success.

**When events misbehave.** Changes to one session's trail are made one at a time, in the order they arrive.

- A failure whose step is not in the trail is dropped. So is one without an id.
- The first failure of a step counts. A second changes nothing.
- A failure that comes after its turn ended marks its step, and the turn's count follows. It starts no turn, and the session's state, its activity and what the factory decides stay as they are.
- A failure from an interrupt marks its step `stopped` and leaves the session's state as it was. Claude sends no `Stop` after Esc ([claude-code-contract.md](../claude-code-contract.md)), so a session read as working because of it would turn stuck after 10 minutes at an empty prompt.
- A second start with an id the trail already has adds no step.
- When a turn ends is not changed by this spec.

## What is hidden

One rule for every text of a step, its tool's name included: **nothing unchecked is kept, and nothing unchecked is answered.**

- **As a step arrives.** Control characters and colour codes are removed, line breaks stay. Then secrets are hidden, and only then is the text cut. Secrets are all the daemon hides (`Secrets::hider()`: the secrets it holds, and what live sessions were given), every live session's token, and what is hidden today by shape: words like a token, and passwords in URLs.
- **When the secret store cannot be read**, the step is kept with `[hidden: the secret store could not be read]` as its text and as its tool's name, and without `error` and `said`. The empty text of a turn's end stays empty. So neither the memory nor a file ever holds an unchecked text.
- **As steps are answered**, from memory or from a file, every text is hidden once more, since the daemon may know more secrets by then. When the store cannot be read, the answer is the `503` other routes give for it, and the panel shows its words.

The UI shows all of it as plain text.

## Keeping it

`<data>/steps/<session id>.json`, where `<data>` is Foundry's data folder (`FOUNDRY_HOME`). The folder has mode 0700 and the file 0600. It holds the newest 200 steps, as the trail does: each as the API gives it, and the hash of its `tool_use_id`.

- **Writing.** A change is in the file within 5 seconds: the whole file is written beside itself and renamed, at most once in that time. It is also written when the session ends, and when the daemon stops in an orderly way, as for an update. A hook never waits for it. So a crash can lose the last 5 seconds, and an update loses nothing. An older copy never replaces a newer one, and no write brings back a deleted file.
- **Failure.** When a write fails, one line is logged, without content. The steps stay in memory and are tried again, also after the session ended, until they are saved, the record is deleted or the daemon stops. Until then they are answered from memory. The session, its hooks and the daemon go on.
- **Start.** A session the daemon takes up again gets its trail from its file before its first hook is taken. Only the trail: its title and the rest of the peek come from where they come today. Only a missing file counts as none.
- **A file that is there and cannot be read**, or whose content does not parse, is never taken for an empty one, written over or deleted before its record is. One line is logged, without content, and the read is tried again before each write. Until it succeeds, the session's new steps stay in memory and Steps shows those. Then the file's steps go before them, the newest 200 are kept, and writing goes on. A Resume from such a file works the same way: the new session's file is not written until the old one is read, so its copy is not saved and the old file stays. A file from a later build still reads after a rollback: a field this build does not know is dropped, and a step of a kind it does not know keeps its kind, with its texts hidden as every step's are, when kept and when answered.
- **Antigravity.** The daemon reads such a session's journal from the beginning when it takes the session up. So the first complete read replaces everything after the file's last `Resumed`, or everything when there is none. A journal that is missing or empty, or a read that stopped part of the way, is not a complete read. Until there is one, the file's steps stand and the file is not written. The journal is Foundry's own, and a Resume gets a new one ([antigravity.md](antigravity.md), AG6), so it never holds the steps from before the last `Resumed`. Steps read again from a journal carry the time of that reading, as today.
- **Resume.** Before the new session's terminal opens, its trail is filled with the old one's steps and a `Resumed` step, and its file is written. The steps come from memory when they are there, else from the old file. Only the steps of a session that has a file by RS6 are copied: a review's stay out, and its Resume starts with `Resumed` alone. A write that fails does not stop the start, and a start that fails leaves the old file as it was. This is in the start itself, so a Resume by a person and by the factory both do it. A run resumed on another machine starts empty.
- **Until the copy is saved, the old file stays**, also when its record is deleted. That is as long as the new session's record names the old one (`resumed_from`) and the new one has no file. A daemon that starts in that time takes the steps from the old file again. So neither a crash in the middle of a Resume nor a disk that refuses a write loses what was saved before.
- **Deletion.** But for that case, the file goes wherever the session's record is deleted. At start the daemon deletes every file that belongs to no session of its own, half-written ones included, where a record marked deleted counts as none. It keeps the file of a record it cannot read, of a start under way and of a Resume whose copy is not saved. When it cannot read the store, it deletes nothing.
- **Other sessions.** The folder joins what the file tools of every agent kind are refused, for reading and for writing. The commands' sandbox already hides all of `<data>` but for a list this folder is not on.

**How long a build's file lasts.** 7 days after the build ended, for every agent. Foundry records the conversation of a factory build that got a prompt, whichever agent runs it, and a session with one keeps its record that long, also after its workspace is archived ([settled-sessions.md](settled-sessions.md), S4 and S6).

**How big.** The median session has 20 steps. Each is at most 120 characters, a failed command adds at most 1,000 and a turn's end at most 4,000. 2% of steps fail.

## Reading it

The trail's route stays one route, `GET` here and `POST` when carried, with the same answer. For a session of this machine that is not running, it answers from what is not saved yet, else from the file. No file is `404`, as today. A file that cannot be read is `500`, with words that say so and nothing of its content.

A page that shows steps reads the whole answer again every 2 seconds while the session works, as today. The worst case is 100 turns that each end with 4,000 characters, about 400 KB a read. That is accepted: the median session has 20 steps and its median message 1,272 characters, and only an open page reads.

## What a person sees

- **The end of a turn.** Under its steps, the agent's message as plain text, its lines kept, at most 12 lines high, then `Show all`. That opens what the page already has. Then `Finished in 4m`, or `The model request failed`.
- **A failed step.** Its mark and text are in the error colour, with `Exit 1` beside it, or `Failed` without a code. Under it is the end of the error, at most 6 lines high, then it scrolls. A stopped one reads `Stopped`, in the ordinary colour. The words carry the meaning, not the colour alone.
- **A turn's line.** `12 commands · 3 edits · 2 failed`. A stopped step is not counted as failed. The counts are of the steps the panel has.
- **The oldest steps are gone.** When the panel has 200 steps, its top reads `Only the newest 200 steps are kept.`
- **Resumed.** A line across the panel. It is no turn and is in no count.
- **Resumed, wherever else steps are read**: the Peek's last turn and what the board says changed while you were away. Both read turns from `web/src/trail.ts`, and one rule holds in each. The Flow card's peek is not one of them: #3018 removes its steps, and until that merges the same rule holds there. `Resumed` ends a turn that is still open, at that turn's last step, and the step before it gets no duration. It is never a step, a lane, a wait or a count, and what follows it is a new turn.
- **An ended session.** Its page has `Steps` too. Without a file, the panel reads `No steps were kept for this session.`, for every reason there can be. When the file is there and cannot be read, it shows the words of the `500`.
- **A finished build.** A search in the Jump palette finds them under `Finished builds`, by issue number, title and project. There is one entry for each build session that has ended, still has its record and has had its terminal page let go (`buildSessionLetGo` in `web/src/fleet.ts`). An entry goes 7 days after the build ended by the browser's clock too, so a machine that is offline or has left the fleet leaves none behind. So an ended build session of the last 7 days is under `Ended sessions` or under `Finished builds`, never both. Each machine's entries are ordered by that owner's record version, newest first, as under `Ended sessions`. An entry reads `<project> #<issue> <title>`, and how long ago it ended, without the title when the factory's status no longer lists the run. Choosing it opens the Steps panel over the page the person is on. The browser already has what this needs: each build session's record names its run. With an empty query nothing is added. No terminal page comes back for it and no Resume is offered. When its machine is unreachable, the entry says so, as an ended session's does. This amends settled-sessions.md, by which the palette lists a build only while its run is stuck. A stuck build keeps its card, its page and its place under `Ended sessions`, and its page has `Steps` as any ended session's.

A failure is not always a problem: a test that should fail first is one. So nothing alerts, and no state changes.

## Measured

On 2027-01-02:

- **The failure hook.** Claude Code 2.1.358 ran `echo fine` and `ls /nope-missing`. The first sent `PostToolUse`. The second sent only `PostToolUseFailure`, with `error` (`Exit code 1`, then the error output), `is_interrupt` and `duration_ms`. Both had the `tool_use_id` of their `PreToolUse`.
- **Esc during a command.** Claude Code 2.1.358 on macOS sends no `PostToolUseFailure`, and no other hook, in the 15 seconds after it. So such a step looks as it does today, and `Stopped` shows for Claude only if a version sends `is_interrupt: true`. Issue 1's contract test `esc_during_a_command_shows_which_hooks_arrive` looks.
- **One command that passes and one that fails, asked for in one message.** The same version marked only the one that failed, with exit code 3 and the last 1,000 characters of its error. It ran them one after the other, so two that overlap were seen only with the fake agent.
- **Failures.** 2,827 of 133,530 tool calls on foundry-w1, and 2,732 of 132,134 on foundry-w2.
- **Sessions on foundry-w1**, from the transcripts it holds:

| | Median | 95th percentile | Largest |
|---|---|---|---|
| Steps in a session | 20 | 274 | 1,442 |
| The last message, in characters | 1,272 | 3,251 | 6,440 |
| A failure's error, in characters | 541 | 10,040 | 11,012 |

Not measured: how much the new hook slows a session. It runs only after a failure, and is the command the other hooks run.

## Risks

- **Secrets by shape.** A short password the daemon does not know, printed by a command that then fails, would pass. So can one in an agent's message, which the daemon already keeps and shows. The file holds far less than the agent's own transcript in the same user's home.
- **The daemon's API.** A factory session that reaches it can read any session's trail, as it can today ([session-permissions.md](session-permissions.md), H8). With this spec that includes the ends of errors and messages. This spec does not close it. Nor does it hide the folder from the commands of a factory session that runs without the sandbox, which can read transcripts today.
- **Two Resumes on a disk that refuses writes.** When neither new session can save its file and the daemon then restarts, the steps from before the first Resume are lost. One Resume is covered. Covering a chain would need a second link between records for a case that needs three failures in a row.
- **A file that never reads again.** A damaged one stops its own session's history: new steps are in memory only, and a restart loses them. Files are replaced whole by a rename, so a half-written one should not occur. Losing the new steps of one session is better than writing over up to 200 old ones.
- **The exit code is read from text.** Claude Code has no field for it. When its wording changes, steps read `Failed` without a number.

## Acceptance

With the fake agent, unless it says otherwise:

1. Two commands run side by side. One passes and one exits 3 after 10,000 characters of output. Only the second is marked, with `Exit 3` and the end of its error, whichever result arrives first. An ignored contract test shows the same with Claude Code.
2. Each of the cases under "When events misbehave" gives what is written there. In particular, a failure after the end of the turn marks its step while the session stays idle. A failure from an interrupt, in a session that reads `waiting for you` during a command a person approved, marks the step `Stopped`, and the session still reads `waiting for you` and is not stuck 10 minutes later.
3. An update restarts the daemon between a command's start and its failure. Steps has every step from before, the failure marks the right one, and no step from the file has become the session's title. When the file cannot be read at that start, it is unchanged after the next steps arrive, and once it can be read Steps has the old ones and then the new ones. A file with a step of an unknown kind and an unknown field loads, and keeps that step when it is next written. A secret stored after that file was written, and held in the text of the unknown step, is not in the answer.
4. A build finishes and its pull request waits to merge. The Jump palette finds it by its issue number, on another machine too, and its steps and last message open. The same holds after the pull request merged and the workspace was archived. Its terminal page stays gone. With one machine's clock an hour fast, each machine's entries keep the order of their record versions. With the build's machine offline for more than 7 days after it ended, the entry is gone.
5. A session is resumed on its machine, and then again. Steps shows all its turns, within 200 steps, with two `Resumed` lines. When the first session stopped in the middle of a command and was resumed 6 hours later, the Peek and the Away card show no turn or step of 6 hours, and no count anywhere includes `Resumed`. While the Flow card's peek still shows steps, the same holds there. The same holds when the daemon is killed after the new session started and before the old record was deleted.
6. A failing command prints a stored secret with a colour code in the middle of it. It is not in the file, nor in any answer. With a secret store that cannot be read, a command that holds a stored secret is in neither, and the route answers `503`.
7. The steps folder cannot be written. The session works as before. Its steps show until the daemon stops, also after it ended, and a session resumed from it has them. When the daemon then restarts, the resumed session still has what was saved before the folder stopped taking writes.
8. A record is deleted by age, by Forget, and with the daemon killed in between. The file is gone after the next start at the latest. A store that cannot be read deletes no file.
9. A factory build's file tools and its sandboxed commands are refused another session's file, and its own.
10. A gate, a review and a council seat leave no file, and none of their steps is in the file of a session resumed from one.
11. An Antigravity session is taken up with a journal that cannot be read, then with one that is missing, then with one whose read stops half way. Its file keeps every step. Once the whole journal is read, no step is there twice.

## Cut

Two issues:

1. **What was said and what failed.** RS1 to RS4, "What a step gains" but for `resumed`, "What is hidden" and how the panel shows them, `Show all` included. In memory, so a restart still clears it. A session already running at the update sends no failures, since its hooks were registered when it started.
2. **History.** RS5 to RS9: the file, ended sessions, `Finished builds`, Resume and `resumed`, deletion and what other sessions are refused. It waits for the first, whose steps it keeps.

Each changes the documents it makes untrue: `docs/claude-code-contract.md`, the Steps and timeline parts of [P1-core.md](P1-core.md), the State table of [grok.md](grok.md) (a failure after the turn ended, or from an interrupt, changes no state), [settled-sessions.md](settled-sessions.md), [session-permissions.md](session-permissions.md) (today's trail, SP7, what "Detects" means, and H9), [flow-board.md](flow-board.md) (where the peek's steps come from, unless #3018 has removed that section), the guide and `docs/feature-map/`. The second adds an ADR: steps are kept in files beside the store, and not in it.
