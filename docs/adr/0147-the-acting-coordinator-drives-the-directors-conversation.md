# 147. The acting coordinator drives the Director's conversation, and a page reads one reply a message

Status: accepted, 2026-12-23

## Context

`docs/specs/director-thread.md` has a person write to the Director and a standing session answer (P3, P4). [ADR 0146](0146-a-director-session-with-no-project-is-known-by-its-folder.md) says where that session runs. This record says who gives it messages, when a message is settled, and what happens when machines disagree.

## Decision

- **The driver is a module the daemon starts, not a project pass.** It looks every two seconds and does nothing unless this machine is the acting coordinator. A brief change of coordinator does not start it: it waits out the same `Hold` a schedule does. When it stops acting it ends its session.
- **The conversation and the hand-off are two loops.** Each has its own lock and its own blocking calls, so a hand-off that waits on a machine does not hold up a reply, nor a reply a hand-off.
- **A message is written by the acting coordinator or by nobody.** Another machine carries the call there. When it cannot be reached, or its build does not know the route, the person is told the message was not sent, and nothing is stored or queued.
- **What waits is worked out from the thread, never kept.** The next message is the first in thread order with no reply. After a look that found none, the thread is not read again until a thread entry is written, by this machine or another. The store counts those writes apart from the rest, because every machine stores a sample of itself every few seconds. A new coordinator, or a restarted one, needs nothing from the old one.
- **Two replies to one message can exist, and every reader settles them the same way.** Two machines that both thought they were acting can each store one. An answer beats a failure, and otherwise the lower place in the thread wins. `settled` applies this to the page, the driver and the body file, and the hand-off uses the same rule.
- **A turn is known by its number, not its text.** The driver notes the last finished turn before it sends. The next one is the reply. A later one means a person typed over it in the terminal, and that attempt has failed. No typed turn is stored.
- **A failed turn is tried once more, in a rebuilt session. A turn past ten minutes is not.** A session that cannot be started is tried again every 30 seconds, and the message fails after ten minutes of that. While no machine can take the session, the message waits, and that wait is not part of the ten minutes.
- **A size that cannot be read has 30 seconds to appear.** The transcript is written after the hook that ends the turn, so for that long a missing size and a read that failed are the same. Past that the session counts as past Compact at and is ended.
- **Why a session was rebuilt is written only once its replacement has started.** A rebuild that never happened then leaves no entry. An entry that could not be stored is owed and written at the next look.
- **The record files are cut to 256 KB each, newest kept.** Director records keep the order the store returns them in: by the lease generation they were last written under, then by version. The generation rises each time another machine takes the lease, so the order holds across machines. A record's approval time plays no part: a run can stop long after its approval, or with none. Each project has a share of the records file, so a busy project does not push out another. A file that was cut says so on its first line, with how many lines were left out. The body file is what the session must read. The files are for looking things up.
- **What is open is judged against the last pass's issue snapshot.** A director record's state does not change when its issue moves on, so it cannot say alone that a draft still waits on a person. The conversation asks the project's lease for the snapshot its last pass read, and makes no GitHub call of its own to judge this. What it reads from GitHub to give the session the issues themselves is in [ADR 0195](0195-the-director-is-given-what-it-can-search-and-only-words-that-count.md). A pass that did not reach a good read hands over none. With none the lines are kept and marked as not checked, because a finished draft listed with a warning costs less than a waiting one left out. A project whose factory does not run has no pass, so having no read of it is not a failure. It is marked only when it has a line that could not be judged.
- **The page finds the terminal from the session records.** A Director thread session's record names its newest transcript for this. It names no conversation id and no folder, so nobody can resume the session from it. The thread route names the conversation that is working, else the one whose transcript the newest reply names, else the newest record. No wall clock is read.

## Consequences

- A person who types in the terminal while a reply is due can cost that reply one attempt.
- After a hand-over the old coordinator's session may still be finishing a turn. Its reply is not stored, because that machine's driver has stopped.
- Two behaviours of Claude Code are relied on: the four token counts in a transcript's `usage`, and `DISABLE_AUTO_COMPACT=1` stopping Claude Code's own summary but not a typed `/compact`. A contract test covers each. The driver does not depend on the second for safety: a `compact_boundary` in the transcript ends the session whatever wrote it.

## Code

- `crates/foundryd/src/factory/director_thread/conversation.rs`: `Conversation`, `Driver`, `run`, `while_acting`, `waiting`, `running`, `fit`, `followed`, `waits`, `last_attempts`
- `crates/foundryd/src/factory/director_thread.rs`: `settled`, `settles_before`
- `crates/foundryd/src/store/db.rs`: `Touched`, `thread_revision`
- `crates/foundryd/src/factory/director_thread/hand_off.rs`: `HandOff`
- `crates/foundryd/src/api/director_thread.rs`: `messages`
- `crates/foundryd/src/factory/pass.rs`: `Memo`, `IssuesRead`
- `crates/foundryd/src/factory/mod.rs`: `Leases`, `watched`
- `crates/foundryd/src/schedule.rs`: `Hold`
- `crates/foundryd/tests/claude_contract.rs`: `a_transcripts_usage_has_the_four_counts_a_directors_size_is_read_from`, `disable_auto_compact_stops_claude_codes_own_summary_and_not_a_typed_one`
