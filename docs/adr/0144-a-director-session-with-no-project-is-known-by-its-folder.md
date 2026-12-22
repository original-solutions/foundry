# 144. A Director session with no project is known by its folder, and its gate slot by the coordinator

Status: accepted, 2026-12-23

## Context

The Director thread runs sessions that belong to no project: one conversation, and one for each part of a hand-off (#1995). Every factory session before them stood in a worktree with a `Workspace` record, a factory tag and a GitHub login. The placement, the read check, the worker routes and the gate slots all lean on one of those. This record says what stands in for them.

## Decision

- **The folder is the session's place, and there is no `Workspace` record.** The conversation runs in `director/conversation/` under the data directory and each hand-off part in a new `director/hand-off/<workspace>/`. The conversation's workspace id is kept in its folder's `workspace` file, so a replacement session has the same id after a restart. A hand-off's id is new each time.
- **The conversation's folder is emptied at each start, and its other sessions are ended first.** A session that replaces another reads only the files of its own start.
- **The coordinator makes a hand-off's id, not the machine.** A start whose answer was lost can then still be ended by that id. When the machine cannot be reached for that end, the folder and the session stay on it.
- **Both kinds use the council's read check.** Read, Grep and Glob reach the session's own folder and its given files. They have no project, so they have no roots to keep in a `reach.json` ([ADR 0143](0143-a-factory-sessions-tool-calls-are-checked-against-roots-kept-in-its-folder.md)), and every other tool and every skill's inline command is refused. As for every factory session but a gate terminal, a machine below `SANDBOX_SINCE` takes neither kind. The data directory's `director/` is closed to every other factory session, for Read and Edit.
- **A hand-off holds a gate slot, and the conversation holds none.** The slot is taken by `place`, and given back by a start that fails, by any `end` whatever the machine answers, and by a read that finds the session ended or unknown. An answer that did not come leaves the slot held on a read, because the session may still run.
- **The slots are kept in the coordinator's memory.** A new coordinator starts with none held, so a part that was already running no longer counts against the gate limit.
- **A size is given only for the turn that was read.** The transcript is written after the hook that ends a turn. `transcript` is `None` until the file's last message has that turn's text, so a reader never takes the size from before a turn as the size after it.

## Code

- `crates/foundryd/src/factory/director_thread/sessions.rs`: `ThreadSessions`, `FakeThreads`
- `crates/foundryd/src/factory/fleet.rs`: `FleetThreads`
- `crates/foundryd/src/factory/placing.rs`: `place_thread`
- `crates/foundryd/src/factory/pass/book.rs`: `Book::place_thread`, `Book::thread_ended`
- `crates/foundryd/src/api/director_job.rs`: `conversation_workspace`, `transcript_at`
- `crates/foundryd/src/sessions/factory.rs`: `start_thread_session`, `end_threads_in`, `thread_look`
