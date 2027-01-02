# Readable Steps

Product: Foundry. A person opens any session, running or ended, and reads what it did, what failed and what the agent said, without reading its terminal.

Status: draft, version 1, 2027-01-02. Not reviewed by the council, and awaiting Tom's approval. See [docs/specs/README.md](README.md) for build status.

## Why

The terminal is the right place to run a session and a poor place to read one. Claude Code folds its work into lines such as `Ran 11 shell commands`, and what scrolled by is hard to find again. Most builds run while nobody watches, so the usual question is "what happened", asked afterwards.

The Steps panel is where the answer belongs: it is fed by the agent's own hooks and sits beside the terminal. Today it falls short in four ways:

- **It does not say what the agent said.** The daemon is given the agent's last message at the end of each turn. The peek and the cards show it. Steps does not.
- **It does not know that a command failed.** When a tool fails, Claude Code sends `PostToolUseFailure` and not `PostToolUse`. Foundry does not register that event for Claude, so no failure arrives.
- **It does not show output.** `PostToolUse` brings the result, and the daemon drops it.
- **It forgets.** The trail is in memory, the newest 200 steps. It goes when the daemon restarts, which every update does.

The idea comes from a comparison with T3 Code, which draws a session from structured events. Its view is better to read. Foundry keeps the real terminal, because it is how a person takes a session over, and because a new agent works in it with nothing to build.

## Goal

- Each turn in Steps ends with what the agent said.
- A failed step is marked, and the turn says how many failed.
- A person opens a step and reads its output.
- Steps is the same after a daemon restart, and for an ended session as long as Foundry lists that session.

Exit criterion: pick five builds that ended in the last 7 days, one of them stuck. With only the Steps panel, a person can say what each did last, what failed and how it ended, on the day after a Foundry update.

## Out

- **Replacing the terminal, or a box to write in.** A person types in the terminal, as today.
- **What the agent said between steps, and its thinking.** No hook carries them. They are in each agent's transcript, whose format can change with any release. [#3024](https://github.com/original-solutions/foundry/issues/3024) tries them in the terminal first.
- **Diffs inside Steps.** An edit opens the Changes sheet, as today.
- **Filters**, such as failures only.
- **Steps first on a phone.** That changes what a person sees by default, so it would start as a Labs experiment.
- **Runs on Vims.** They have no Steps panel.
- **A Labs switch for this spec.** Steps is a panel a person opens, and this adds to it. With a switch, a build that ran while it was off would have no history to read.

## Decisions

| # | Question | Decision |
|---|---|---|
| RS1 | Where steps come from | The hooks, as today. Never the screen, and not the transcript |
| RS2 | How failures arrive | `PostToolUseFailure` is registered for every Claude session. For the session's state it counts as `PostToolUse`, as it does for Grok |
| RS3 | How a result finds its step | By `tool_use_id`. Calls run side by side, so their results arrive in any order |
| RS4 | Which output is kept | That of commands, searches, web reads, agents and other tools, and the error of any step that failed. What a read returned and what an edit wrote are not kept: the file and the diff show them, and a file that was read can be full of secrets |
| RS5 | How much of it | The first 1,000 and the last 4,000 characters of each step. A failure is mostly explained at the end |
| RS6 | Where it is kept | In files on the machine that ran the session. Not in the store, not in a record, and never synced |
| RS7 | How long | As long as the session's record. Resume hands the history to the new session |
| RS8 | When it is sent | The list of steps carries no output. The UI asks for one step's output when a person opens it, so the Timeline and the catch-up card stay as light as they are |

## What a step holds

Each step gains, all optional:

- **`n`**, its number in the session, from 1, never used twice. It names the step when its output is asked for.
- **`outcome`**: `failed`, `stopped` (a person interrupted it) or `background` (the command was sent to the background, and only its start is known). Missing means nothing bad is known. The UI never calls such a step a success.
- **`ms`**, how long it took, when the hook says so.
- **`more`**: true when there is output to open.

The end of a turn gains the agent's last message as its text, cut as the brief cuts it (600 characters). When the message is longer, `more` is true, and opening it shows up to 8,000 characters.

A turn that ended because a model request failed has the outcome `failed`.

What the agents give:

| Agent | Last message | Output | Failures |
|---|---|---|---|
| Claude | yes | yes | yes, with the exit code |
| Codex | yes | what its hook carries, which can be empty | none are marked until a contract test shows how one arrives |
| Grok | yes | yes | when Grok could not start the tool. A command that ends with another code than 0 is not marked |
| Antigravity | yes | what its events carry | none are marked until a contract test shows how one arrives |

A step without an outcome looks as it does today, so an agent that gives less shows less and never something false.

## What is hidden

The rules for a step's text apply to output and messages: the secrets the daemon knows, words shaped like a token and passwords in URLs are hidden. This is done before the text is cut and before it is written, so no secret reaches the disk by this way. Long commit hashes are hidden with them.

Terminal colour and control characters are removed.

## Keeping it

`<home>/steps/<session id>/` is made with mode 0700 and its files with 0600. Each hook that changes the trail adds one line of JSON. A result is a line of its own that names its step, so nothing is rewritten.

- **Size.** A file that reaches 4 MB becomes the older of two, and the older one before it is deleted. So a session keeps at most 8 MB, and its newest steps always. When older ones are gone, Steps says so at its top.
- **Damage.** A last line cut off by a crash is skipped. A file that cannot be read shows what can be, and never stops the session, its hooks or the daemon.
- **A full disk.** A write that fails is logged once for the session, without its content. The steps stay in memory, as today, and the hook is answered as if it had been written. A hook never waits for the disk to be flushed.
- **Deletion.** The folder goes when the session's record is deleted: 7 days after the end for a session that can be resumed, and by today's rules for the others. **Forget** deletes it at once. At start the daemon deletes each folder that has no session record.
- **Resume.** A resumed session has a new id, and the old record is deleted. The folder is moved to the new id before that, and its steps go on from the old ones, with the line `Resumed` between them. When the daemon stops in the middle, finishing the Resume finishes the move.
- **Other sessions.** Factory sessions may neither read nor change `<home>/steps`. It joins the paths their settings and sandboxes deny, for every agent kind.

Machine storage counts the folder with Foundry's own data.

## Reading it

- `GET /api/sessions/{id}/trail` answers the newest 200 steps, as today. `?before=<n>` answers the 200 before step `n`. It answers for an ended session too, while its record is there.
- `GET /api/sessions/{id}/trail/{n}/output` answers `{"text": "…", "left_out": 1234}`, where `left_out` is how many characters are missing from the middle. `404` when the step or its output is gone.
- Both are carried to the machine that owns the session, as the trail is today. A machine on an older build answers the second with `404` or `400`, and sends steps without the new fields.

## What a person sees

- **The end of a turn.** Under its steps, the agent's message, with its lines kept. `Show all` opens the rest. Then `Finished in 4m`, as today, or `The model request failed`.
- **A failed step.** Its text and mark are in the error colour, with `Exit 1` beside it, or `Failed` when there is no code. A stopped one reads `Stopped`, and one in the background `In background`. Each is a word and not a colour alone.
- **A turn's line.** `12 commands · 3 edits · 2 failed`. So a folded turn shows that something failed.
- **Output.** A step that has some is a button. It opens under the step, in the mono font, at most 18 lines high, then it scrolls. Long lines wrap. Where the middle is missing it reads `1,234 characters left out`. One that is gone reads `This output is no longer kept.`
- **Earlier steps.** With more than 200, a button `Earlier steps` at the top. Where the oldest were dropped: `The oldest steps are no longer kept.`
- **An ended session.** Its page has the `Steps` button too. The line that says steps are gone because the daemon restarted stays only for a session that started before this release.

A failure is not always a problem: a test that should fail first is one. So nothing alerts, and no state changes.

## Measured

On 2027-01-02:

- **The failure hook.** Claude Code 2.1.358 ran `echo fine` and `ls /nope-missing`. The first sent `PostToolUse` with `tool_response.stdout`. The second sent only `PostToolUseFailure`, with `error` (`Exit code 1`, then the error output), `is_interrupt` and `duration_ms`. Both had the `tool_use_id` of their `PreToolUse`.
- **Size.** Over every transcript of a session in a Foundry worktree on two workers, by RS4 and RS5 and with 200 bytes for each step:

| | foundry-w1 | foundry-w2 |
|---|---|---|
| Sessions | 2,312 | 2,117 |
| Tool calls | 133,530 | 132,134 |
| Of them failed | 2,827 | 2,732 |
| All together | 342 MB | 311 MB |
| Median session | 45 KB | 45 KB |
| 95th percentile | 635 KB | 607 KB |
| Largest | 5.8 MB | 9.0 MB |

Those transcripts go back further than 7 days, so what is kept at once is less. At least one session of the 4,429 passes 8 MB.

Not measured: how much the new hook slows a session. It runs only after a failure, and is the command the other hooks run.

## Risks

- **Output on disk.** Hiding secrets works by shape, and a short password in a command's output would pass. The agent's own transcript already holds the same text, unhidden, in the same user's home. This adds a second copy that is shorter, hidden where possible, and deleted sooner.
- **Output in the UI.** Anyone who can open Foundry can already open the terminal that showed it.
- **Background commands.** Builds start many long commands in the background, and no hook says how those ended. Steps says `In background` and nothing more. The agent's next steps usually read the result.

## Acceptance

1. A real Claude session runs a command that passes and one that exits 3, side by side. Steps marks only the second, with `Exit 3`, whichever result arrives first.
2. The daemon restarts in the middle of a turn. Steps shows every step from before, and the turn goes on.
3. A build session ends and its workspace is archived. Its page shows its steps and its last message, from another machine too.
4. A session is resumed. Steps shows the earlier turns, then `Resumed`, then the new ones.
5. A command prints a token and a secret the daemon knows. Neither is in the files, nor in any answer.
6. A session passes 8 MB. The newest steps are there, the files hold at most 8 MB, and Steps says the oldest are gone.
7. The steps folder cannot be written. The session works as before, and its hooks are answered.
8. A record is deleted by age, by Forget, and while the daemon is down. Each time the folder is gone after the next start at the latest.
9. A factory session that tries to read another session's steps is refused.

## Cut

Two issues:

1. **What was said and what failed.** RS1 to RS3, the last message, outcomes, durations and a turn's failed count. In memory, as today. It is useful alone.
2. **Output and history.** RS4 to RS8: the files, output on opening, earlier steps, Resume and deletion. It waits for the first, because it keeps the steps the first one shapes.

Each changes `docs/claude-code-contract.md`, the Steps part of [P1-core.md](P1-core.md), the guide and `docs/feature-map/terminal.md` where it makes them untrue. The second adds an ADR: steps are kept in files beside the store, and not in it.
