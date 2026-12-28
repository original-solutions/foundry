# 146. A Director session with no project is known by its folder, and its gate slot by the coordinator

Status: accepted, 2026-12-23

## Context

The Director thread runs sessions that belong to no project: one conversation, and one for each part of a hand-off (#1995). Every factory session before them stood in a worktree with a `Workspace` record, a factory tag and a GitHub login. The placement, the read check, the worker routes and the gate slots all lean on one of those. This record says what stands in for them.

## Decision

- **The folder is the session's place, and there is no `Workspace` record.** The conversation runs in `director/conversation/` under the data directory and each hand-off part in a new `director/hand-off/<workspace>/`. The conversation's workspace id is kept in its folder's `workspace` file, so a replacement session has the same id after a restart. A hand-off's id is new each time.
- **The conversation's folder is emptied at each start, and its other sessions are ended first.** A session that replaces another reads only the files of its own start.
- **The coordinator makes a hand-off's id, not the machine.** A start whose answer was lost can then still be ended by that id. When the machine cannot be reached for that end, the folder and the session stay on it.
- **Both kinds use the council's read check, over a smaller place.** Read, Grep and Glob reach the session's own folder under `director/`, and beside it only a file of the session's own saved tool output, by a Read or a Grep ([council.md](../specs/council.md), CN2). A council seat also reads its messages in its folder under `sessions/`; a Director session with no project does not, so whatever it must read is written to its own folder. They have no project, so they have no roots to keep in a `reach.json` ([ADR 0143](0143-a-factory-sessions-tool-calls-are-checked-against-roots-kept-in-its-folder.md)), and every other tool and every skill's inline command is refused. A refusal is counted as a seat's is. The data directory's `director/` is closed to every other factory session, for Read and Edit.
- **The calls have a constant of their own, `DIRECTOR_CALLS_SINCE`.** `DIRECTOR_THREAD_SINCE` was in use for the thread's records before these routes existed, so a machine can hold the records and not know the calls. A start asks for both, and for `SANDBOX_SINCE`, as every factory session but a gate terminal does.
- **The session's record says whose it is.** `Session::director_thread` is set on a session with no project. No machine raises an attention item for it, its own or a peer: nobody is asked to answer it.
- **What the daemon must know after a restart is in the session's folder under `sessions/`.** `transcript` holds the path of the newest transcript, and `done` says the session was ended and its folder can go. Without them a restarted daemon would give a session no size, and would never remove the folder of a session that was ended. Neither file is written once the folder is gone, so an end that is repeated brings nothing back.
- **An end asks only whether the session is a Director thread's.** It reads neither the last turn nor the transcript, so a session whose files cannot be read can still be ended.
- **A hand-off holds a gate slot, and the conversation holds none.** The slot is taken by `place`, and given back by a start that fails, by any `end` whatever the machine answers, and by a read that finds the session ended or unknown. An answer that did not come leaves the slot held on a read, because the session may still run.
- **The slots are kept in the coordinator's memory.** A new coordinator starts with none held, so a part that was already running no longer counts against the gate limit.
- **A size is given only for the turn that was read.** The transcript is written after the hook that ends a turn. `transcript` is `None` until the file's last message has that turn's text, so a reader never takes the size from before a turn as the size after it.

## Code

- `crates/foundryd/src/factory/director_thread/sessions.rs`: `ThreadSessions`, `FakeThreads`
- `crates/foundryd/src/factory/fleet.rs`: `FleetThreads`
- `crates/foundryd/src/factory/placing.rs`: `place_thread`
- `crates/foundryd/src/factory/pass/book.rs`: `Book::place_thread`, `Book::thread_ended`
- `crates/foundryd/src/api/director_job.rs`: `conversation_workspace`, `transcript_at`
- `crates/foundryd/src/sessions/factory.rs`: `start_thread_session`, `end_threads_in`, `thread_look`, `holds_thread`, `keep_transcript`, `be_done_with`, `adopt_marks`, `seat_roots`
- `crates/foundryd/src/sync/call.rs`: `needs`
- `crates/foundryd/src/attention.rs`: `FactoryWork`
- `crates/foundry-proto/src/record.rs`: `Session::director_thread`
- `crates/foundry-proto/src/messages.rs`: `DIRECTOR_CALLS_SINCE`
