# The Director thread

Product: Foundry. A person reads what the Director did, in order, sees the work behind each action, writes to the Director and gets an answer. It follows [one-director.md](one-director.md), which makes rulings a kind of Director work.

Status: draft, 2026-12-19, version 1. Not ready to cut. Drafted by Claude from Tom's brief in chat. A first form of it was Part 2 of `one-director.md`; the council (claude, gemini, grok, astra and glmu) read that on 2026-12-19, agreed its shape, found it could not be built as written, and asked for it to be its own spec. The rows under "Settled" are what every seat agreed. The rows under "Open" are where the seats differ or where Tom's word decides. See [docs/specs/README.md](README.md) for build status.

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

## Settled

| # | Question | Decision |
|---|---|---|
| S1 | What a message can do | Ask. The reply is text. It never posts, settles a finding, moves a label, sends a draft or retries a run, and the session holds no token and no tool that could. The page says so: "The Director answers here. To act, use the card." |
| S2 | Drafts and rulings | Each still runs in its own fresh session, which is given no message and no reply, so a conversation cannot steer a ruling |
| S3 | How it compacts | The conversation is never summarised by the model. What the Director is given is built again from the records. The conversation session is started without `--autocompact` (E4) |
| S4 | How its size is known | From the transcript: the last assistant message's `usage`, input plus cache-creation plus cache-read plus output tokens (E2, E3). It is read after a reply, so the limit is soft, and the spec says so. A contract test, run by hand, checks the field names |
| S5 | What `Keep` counts | The newest messages and replies. The Director's own actions reach it as a short fixed list beside the learnings, the open drafts and the rulings in flight, so a busy day of drafts cannot push out what the person last asked |
| S6 | "Thinking" | The thread calls it **Work**. It shows what the session wrote and one line for each tool call, `Read <path>`, `Grep <pattern>`, `Glob <pattern>`, and never a tool's result. It says that Claude Code does not record the model's hidden reasoning (E1), so nothing is shown as thinking. While a reply is being made the thread reads `The Director is replying`, from the session's hook state |
| S7 | Show work | Kept. The machine that ran a session keeps the transcript path its hook reports and serves the work from that file while it exists, whatever became of the workspace (E6). An entry says which of three things holds: the work, the machine is offline, or the work is no longer kept |
| S8 | Secrets | Every known secret is hidden in a message, a reply and any work shown, before it is written to a record or sent to a browser. Text from an issue, a session or a pull request is fenced and marked unverified |
| S9 | Saving a learning from a reply | Cut. A person adds a learning in Settings → Director, or after an edited send, as today |
| S10 | Limits | A reply has a time limit. A reply that is not made leaves its message waiting, and the entry says so. A failed turn never blocks the next message |
| S11 | The wire | The message record and its routes take a `*_SINCE` constant |
| S12 | A token wait | Shown as the run's live status, from what the card reads. It is not an entry: [one-director.md](one-director.md) M6 writes no step for it |

## Open

Each needs Tom's word or one more council round. The letters are the council's.

| # | Question | Choices | Where the seats stood after two rounds |
|---|---|---|---|
| Q1 | One thread or many | `a` one thread for the fleet · `b` one per project, on that project's Director page | `b` claude, glmu, gemini · `a` astra, grok |
| Q2 | What "all their actions across time" is read from | `a` each record's current state, an entry that changes in place, with no new store (E5) · `b` an event kept for each thing the Director did, a new record kind and a full history | `b` astra, gemini, grok · `a` claude, glmu |
| Q3 | The order | `a` per project, by that project's lease generation then version · `b` a place the acting coordinator gives each entry | follows Q1 and Q2 (E7) |
| Q4 | The conversation's session | `a` a fresh session for each message, ended when its reply is stored · `b` one session that lives across messages and is built again at the limit, on a coordinator move and on a restart | `a` claude, glmu, grok · `b` astra, gemini |
| Q5 | The settings | `a` one, `Compact at`, with `Keep` fixed in the spec · `b` two | `a` four seats · `b` astra |
| Q8 | Pause | `a` Pause holds replies · `b` the conversation still answers while paused, since it cannot act | `a` four seats · `b` gemini |

What the choices trade:

- Q1 and Q3 go together. One fleet thread reads as one Director, and needs a new sequence the coordinator assigns. A thread per project reuses the order run events already have, and matches the Director's login, learnings and drafts, which are per project.
- Q2: Tom's words are "all their actions across time". An entry that changes in place shows where each draft ended up and loses that it was drafted, then edited, then sent.
- Q4 decides what the compaction setting is. With a fresh session per message, `Compact at` is the size the rebuilt prompt may reach, and nothing lives long enough to compact. With one long session, it is the size at which that session is replaced.

## Still to write

- The session's worktree, slot and machine: no run lends it a branch, and an idle conversation must not hold a gate slot.
- What the session is given, as [director.md](director.md) D4 defines a body file.
- A message taken while no machine holds the lease, a coordinator move with a message waiting, and a reply that lands twice.
- How long Claude Code keeps a transcript file, which bounds S7.
- The Cut.
