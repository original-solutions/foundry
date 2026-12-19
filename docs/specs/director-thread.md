# The Director thread

Product: Foundry. A person reads what the Director did, in order, sees the work behind each action, writes to the Director and gets an answer. It follows [one-director.md](one-director.md), which makes rulings a kind of Director work.

Status: draft, 2026-12-19, version 2. Not ready to cut. Drafted by Claude from Tom's brief in chat. A first form of it was Part 2 of `one-director.md`; the council (claude, gemini, grok, astra and glmu) read that on 2026-12-19, agreed its shape, found it could not be built as written, and asked for it to be its own spec. Tom then answered four of the questions the seats had split on: those are the rows under "Decided by Tom", and they are not the council's to reopen. The rows under "Settled" are what every seat agreed. "Proposed" is Claude's reading of how Tom's answers are built, which no seat has yet read. See [docs/specs/README.md](README.md) for build status.

## The brief

Tom, 2026-12-19:

- "We also need a Director thread showing all their actions across time, including their thinking (whatever is available), that can be read by user whenever they want and they can send messages to the Director and get replies."
- "The director needs a setting when they should compact and how it should work."

His reference was another product's agent thread: finished work, tool calls, a thinking line, and a message box.

## What was measured, 2026-12-19

| # | Finding | Source |
|---|---|---|
| E1 | Claude Code does not write the model's hidden reasoning to its transcript: a `thinking` block's text is empty and it carries only a signature. What is kept is the session's own messages and its tool calls | one transcript on a fleet Mac: 83 `text`, 96 `thinking`, 128 `tool_use` blocks |
| E2 | Each assistant message in the transcript carries `usage`, with input, cache-creation, cache-read and output token counts | the same transcript |
| E3 | The Stop hook Foundry reads has `last_assistant_message` and `transcript_path` and no token count. `PreCompact` is not handled | `docs/claude-code-contract.md`, `crates/foundryd/src/sessions/hooks.rs` |
| E4 | Sessions started as the arbiter's is get `--autocompact 150000`, Claude Code's own summarising | `arbiter_factory_args` in `crates/foundryd/src/sessions/claude.rs` |
| E5 | A director record holds one current state. A move to a new state replaces the state and reason, and the machine and workspace are named only while `Drafting`. Ruling steps in the run ledger are kept as written | `DirectorRecord` in `crates/foundry-proto/src/factory.rs`; `crates/foundryd/src/factory/ledger/steps.rs` |
| E6 | The arbiter workspace is archived when the ruling is recorded | [arbiter.md](arbiter.md), A13 |
| E7 | Lease generations are per project. Run ledgers, director records and any new record share no fleet-wide sequence, and nothing in Foundry is ordered by a clock | [P2-factory.md](P2-factory.md), F6 |

## Decided by Tom, 2026-12-19

| # | Question | Decision | His words |
|---|---|---|---|
| T1 | One thread or many | One thread for the fleet, over every project | "per fleet" |
| T2 | What the thread is read from | A full history: an event is kept for each thing the Director did. History is kept for a number of days, 7 unless changed. Past that it is taken as learnings, then discarded or summarised | "full history, past a certain point it can be discarded - maybe after 7 days - take the previous 7 days as learnings then discard or summarise" |
| T3 | The conversation's session | One session that lives across messages, with a view over all projects | "lives across messages I think - the director should have a large perspective over all projects" |
| T4 | Pause | Pause stops the Director's work. It still answers a person's question | "paused means it doesn't engage with the work, but it should still answer the user when asked a question" |

## Settled

| # | Question | Decision |
|---|---|---|
| S1 | What a message can do | Ask. The reply is text. It never posts, settles a finding, moves a label, sends a draft or retries a run, and the session holds no token and no tool that could. The page says so: "The Director answers here. To act, use the card." The conversation needs no token set and no kind switched on |
| S2 | Drafts and rulings | A `needs_info` draft and a ruling each still run in their own fresh session, which is given no message and no reply, so a conversation cannot steer a ruling. A `stuck_retry` draft starts no session, and reads no message either |
| S3 | How it compacts | The conversation is never summarised by the model while it runs. What the Director is given is built again from the records. The conversation session is started without `--autocompact` (E4) |
| S4 | How its size is known | While the session continues, from its transcript: the last assistant message's `usage`, input plus cache-creation plus cache-read plus output tokens (E2, E3). It is read after a reply, so the limit is soft, and the spec says so. A session just built has no usage of its own, and after a coordinator move the old transcript is on another machine, so the size of a built prompt is estimated at four characters a token. A contract test, run by hand, checks the field names |
| S5 | What `Keep` counts | The newest messages and replies. The Director's own actions reach it as a short fixed list beside the learnings, the open drafts and the rulings in flight, so a busy day of drafts cannot push out what the person last asked |
| S6 | "Thinking" | The thread calls it **Work**. It shows what the session wrote and one line for each tool call, `Read <path>`, `Grep <pattern>`, `Glob <pattern>`, and never a tool's result. It says that Claude Code does not record the model's hidden reasoning (E1), so nothing is shown as thinking. While a reply is being made the thread reads `The Director is replying`, from the session's hook state |
| S7 | Show work | Kept. The machine that ran a session keeps the transcript path its hook reports and serves the work from that file while it exists, whatever became of the workspace (E6). An entry says which of three things holds: the work, the machine is offline, or the work is no longer kept |
| S8 | Secrets | Every known secret is hidden in a message, a reply and any work shown, before it is written to a record or sent to a browser. Text from an issue, a session or a pull request is fenced and marked unverified, and so is an earlier message or reply when it is given back to the session |
| S9 | Saving a learning from a reply | Cut. A person adds a learning in Settings → Director, or after an edited send, as today. T2's weekly hand-off is a separate path (P2) |
| S10 | Limits | A reply has a time limit. A reply not yet made leaves its message waiting, and the entry says so. A reply that failed after its retries says that instead, and the message can be sent again. A failed turn never blocks the next message |
| S11 | The wire | The message record and its routes take a `*_SINCE` constant |
| S12 | A token wait | Shown as the run's live status, from what the card reads. It is live status, not a thread entry ([one-director.md](one-director.md), M6) |

## Proposed, from Tom's answers

Claude's reading, for the council to improve. None of it is agreed.

| # | Follows | Proposal |
|---|---|---|
| P1 | T1, T2 | **The order.** Each event gets a place from the acting coordinator when it is written: the fleet's coordinator generation, then a count within it. That is one new sequence (E7), and the thread is read in that order. An event also carries the time it was written, used to show a date and to expire it, never to order it |
| P2 | T2 | **The weekly hand-off.** Once a week the Director reads the events about to pass the days kept and writes two things. One is a **summary** entry, which stays in the thread after those events are discarded. The other is a list of **proposed learnings**, each naming its project and each with a Save button. Nothing becomes a learning without a person's press, so [director.md](director.md) D11 stands: a learning is a person's. A proposal not saved is discarded with its week |
| P3 | T2 | **Days kept** is a setting, default 7. Summaries are kept without limit. A day's events are discarded only after the hand-off that covers them is stored |
| P4 | T3 | **The standing session.** One conversation session for the fleet, on the acting coordinator, in a workspace that belongs to no run and holds no gate slot. It is ended when idle and built again from the records on the next message, at `Compact at`, on a coordinator move and on a restart, so a person cannot tell a rebuilt session from a kept one except by what S5 dropped. It reads every project the fleet has, read-only |
| P5 | T3 | **What it is given.** For every project: its open drafts, rulings in flight, runs waiting on the Director and learnings. Then the newest summaries, then the newest messages and replies up to `Keep` |
| P6 | T4 | **Pause.** A message sent while Pause is on is answered. The reply opens with a line saying the Director is paused and is doing no work. The weekly hand-off is the Director's own work and does not run while paused: events past the days kept are held until it has |

## Open

| # | Question | Choices | Where the seats stood |
|---|---|---|---|
| Q5 | The settings | `a` `Compact at` and **Days kept**, with `Keep` fixed in the spec · `b` `Keep` a setting as well | before T2: one setting, four seats; two, astra |

## Still to write

- The session's machine when the acting coordinator cannot run a session.
- What the session is given, as [director.md](director.md) D4 defines a body file.
- A message taken while no machine holds the lease, a coordinator move with a message waiting, a reply that lands twice, and the order waiting messages are answered in.
- How long Claude Code keeps a transcript file, which bounds S7. The fields that make S7 true: a director record and a ruling step keep the machine and the transcript path at every state, where today the machine is dropped after `Drafting` (E5).
- Three checks before the cut: are earlier versions of a director record kept; are director records per run or per attempt; is the order total across director records, ruling steps and the new events.
- A turn typed into the conversation session's own terminal is not a thread entry.
- Tests on recorded transcripts and fixtures with no model call, S4's contract test among them.
- The Cut.
