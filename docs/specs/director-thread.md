# The Director thread

Product: Foundry. A person reads what the Director did, in order, sees the work behind each action, writes to the Director and gets an answer. It follows [one-director.md](one-director.md), which makes rulings a kind of Director work.

Status: draft, 2026-12-19, version 5. Not ready to cut. Drafted by Claude from Tom's brief in chat. A first form of it was Part 2 of `one-director.md`; the council (claude, gemini, grok, astra and glmu) read that on 2026-12-19, agreed its shape, found it could not be built as written, and asked for it to be its own spec. Tom then answered four of the questions the seats had split on: those are the rows under "Decided by Tom", and they are not the council's to reopen. The rows under "Settled" are what every seat agreed. "Proposed" is how Tom's answers are built: Claude's reading, improved by the council in one round. Each row there is what the seats agreed. Where they differed Tom chose, and those are rows T5 to T8. Version 5 is aligned with the settings-clarity spec (PR #1851), point by point with its author. See [docs/specs/README.md](README.md) for build status.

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
| T5 | "Take as learnings" | The hand-off also proposes learnings, and a person saves each with a press. Nothing becomes a learning without it, so [director.md](director.md) D11 stands | chose it over the summary alone, and over learnings that save themselves |
| T6 | "Perspective over all projects" | The Director's records for every project: drafts, rulings, runs, learnings and summaries. Not each project's source code | chose the smaller build |
| T7 | An idle session | It lives until `Compact at`, a coordinator move or a restart. Being idle does not end it | chose it over an hour's idle limit |
| T8 | The hand-off while paused | Held. Events past the days kept stay in the thread until a hand-off after Pause is stored. When Pause lifts, one hand-off covers them all | chose it over running while paused |

## Settled

| # | Question | Decision |
|---|---|---|
| S1 | What a message can do | Ask. The reply is text. It never posts, settles a finding, moves a label, sends a draft or retries a run, and the session holds no token and no tool that could. The page says so: "The Director answers here. To act, use the card." The conversation needs no token set and no kind switched on |
| S2 | Drafts and rulings | A `needs_info` draft and a ruling each still run in their own fresh session, which is given no message and no reply, so a conversation cannot steer a ruling. A `stuck_retry` draft starts no session, and reads no message either |
| S3 | How it compacts | The conversation session is never summarised by the model. What the Director is given is built again from the records. The session is started without `--autocompact` (E4), and the contract test checks that leaving the flag out does stop Claude Code summarising on its own. The hand-off (P2) is a separate session, and its summary is a record |
| S4 | How its size is known | While the session continues, from its transcript: the last assistant message's `usage`, input plus cache-creation plus cache-read plus output tokens (E2, E3). It is read after a reply, once the transcript holds that turn (the file can trail the Stop hook by some seconds), so the limit is soft, and the spec says so. A session just built has no usage of its own, and after a coordinator move the old transcript is on another machine, so the size of a built prompt is estimated at four characters a token. A contract test, run by hand, checks the field names |
| S5 | What `Keep` counts | The newest messages and replies, a fixed number in the spec. What the Director did reaches it through P5's bounded view, not through `Keep`, so a busy day of drafts cannot push out what the person last asked |
| S6 | "Thinking" | The thread calls it **Work**. It shows what the session wrote and one line for each tool call, `Read <path>`, `Grep <pattern>`, `Glob <pattern>`, and never a tool's result. It says that Claude Code does not record the model's hidden reasoning (E1), so nothing is shown as thinking. While a reply is being made the thread reads `The Director is replying`, from the session's hook state |
| S7 | Show work | Kept. The machine that ran a session keeps the transcript path its hook reports and serves the work from that file while it exists, whatever became of the workspace (E6). An entry says which of three things holds: the work, the machine is offline, or the work is no longer kept. The conversation's transcript holds many turns, so an entry shows the work of its own turn only. The machine, the path and the turn are kept on the event. A discarded event's work is no longer served |
| S8 | Secrets | Every known secret is hidden in a message, a reply and any work shown, before it is written to a record or sent to a browser. Text from an issue, a session or a pull request is fenced and marked unverified, and so is an earlier message, reply or summary when it is given back to a session. Summaries and proposed learnings are covered as replies are |
| S9 | Saving a learning from a reply | Cut. A person adds a learning in Settings → Director, or after an edited send, as today. T2's hand-off is a separate path (P2, T5) |
| S10 | Limits | A reply has a time limit. A reply not yet made leaves its message waiting, and the entry says so. When every machine that could answer is paused, the entry says no machine is taking work. A reply that failed after its retries says that instead, and the message can be sent again. A failed turn never blocks the next message: a turn that timed out ends the conversation session, and the next message builds a new one |
| S11 | The wire | The message, event and summary records and their routes take a `*_SINCE` constant. A machine that comes back does not bring back discarded events |
| S12 | A token wait | Shown as the run's live status, from what the card reads. It is live status, not a thread entry ([one-director.md](one-director.md), M6) |

## Proposed, from Tom's answers

| # | Follows | Proposal |
|---|---|---|
| P1 | T1, T2 | **The order.** Every event is written by the acting coordinator, which gives it a place: a count one higher than any it has seen, with the writing machine's id, as shared settings are stamped today (`Stamp` in `crates/foundry-proto/src/settings.rs`). There is no fleet-wide coordinator generation to use: lease generations are per project (E7). The thread is read by count, then machine, so two coordinators in a network split each keep their events and none is renumbered. A message taken on another machine is handed to the acting coordinator to write. An event is written when the thing happens and copies the text it shows, with secrets hidden, because a director record is replaced in place (E5) and is keyed by run, attempt included. An event also carries the time it was written, used to show a date and to expire it, never to order it |
| P2 | T2 | **The hand-off.** It runs on a pass when events stand past the days kept and the newest summary is itself that old, or there is none. So there is one hand-off for each period of that length and no day of the week to pick, and it covers every event then past the days kept. It is its own fresh read-only session, with no token, never the conversation session. It runs on `fable` (`ARBITER_MODEL`) at Settings → Factory's effort, and is placed as a `needs_info` draft's session is ([director.md](director.md), D14): it takes a gate slot, never runs on a paused machine (settings-clarity, SC10), and with no free slot waits for a later pass. It is given the events it covers and each project's learnings, so it does not repeat one. It writes one **summary** entry, which stays in the thread and names the place it covers through. With it come **proposed learnings** (T5): three at most for a project, none when nothing warrants one, each naming its project and the events it rests on, each with a Save button that adds it to that project's numbered list (D11). An unsaved proposal stays on its summary until the next hand-off is stored, and is never given to a session as a learning. A period with no events starts no session and writes no entry. A hand-off that fails leaves its events in the thread and is tried again |
| P3 | T2 | **Days kept** is a setting, default 7. An event is discarded only after the summary that covers it is stored, so an event is in the thread for at least the days kept and for no more than twice that. Summaries are kept without limit, and P5 bounds how many a session is given |
| P4 | T3 | **The standing session.** One conversation session for the fleet: a session a person can open as a terminal, on `fable` (`ARBITER_MODEL`) at Settings → Factory's effort, with Read, Grep and Glob, no token, in a workspace that belongs to no run and holds no gate slot. It reads the Director's records, which Foundry writes into that workspace as files, and no project's source code (T6). It runs on the acting coordinator, or on another fleet machine when that one cannot run a session or is paused (settings-clarity, SC10). One message is answered at a time, in the thread's order, and a second waits. A reply is stored by the acting coordinator. The session is built again from the records at `Compact at`, on a coordinator move and on a restart, and not for being idle (T7). A rebuild loses what the session had read and had not said, so the thread shows a line, `Conversation rebuilt`, with the reason |
| P5 | T3 | **What it is given.** A bounded view. Every project gets one line. A project with something open gets one line for each open draft, ruling in flight and run waiting on the Director. Then the newest few summaries, then the newest messages and replies up to `Keep`. What changed since the last turn is given with each message, so a session a day old does not answer about yesterday. The built prompt is held under half of `Compact at`, trimming older summaries first, then older turns |
| P6 | T4 | **Pause.** While Pause is on, the only session the Director starts is a reply to a person's message. The hand-off waits (T8). The page shows that it is paused, and the session is told. [director.md](director.md) D15's "no session starts" becomes "no draft, ruling or hand-off session starts" |
| P7 | The brief, T2 | **Settings.** Two, both fields of `DirectorSettings`. `Compact at`: a whole number of tokens, default `150000`, the figure these sessions are given today (E4), lowest `50000`. **Days kept**: whole days, default `7`, lowest `1`. `Keep` is fixed at 20 messages and replies and is not a setting. Both settings follow `settings-clarity.md` (PR #1851): a shown default with "Use default" (SC9) and an entry in settings search (SC15). They travel as the Director's other fields do, kept unread by a build that cannot read them, with no new `*_SINCE` and no gate of their own; a test in `crates/foundry-proto/src/settings.rs` shows each survives an older machine saving the Director's settings again. The thread's records and routes keep S11's constant |

## Still to write

- What the session is given, as [director.md](director.md) D4 defines a body file, with P5's numbers: `Keep`, how many summaries, the cap on proposals.
- A message taken while no acting coordinator is reachable, a coordinator move with a message waiting, and a reply that lands twice.
- How long Claude Code keeps a transcript file, which bounds S7 and sets the highest **Days kept**.
- The highest `Compact at`, which follows the model's window.
- A turn typed into the conversation session's own terminal is not a thread entry.
- Whether a token wait ended by Pause is an event, and whether a ruling in flight ended by Pause or `off` is one ([one-director.md](one-director.md), M7). The lean is no for the wait, which is the run's stuck stop on the card, and yes for the ruling, since the Director had started work that was then ended.
- Tests on recorded transcripts and fixtures with no model call, S4's contract test among them.
- The Cut.
