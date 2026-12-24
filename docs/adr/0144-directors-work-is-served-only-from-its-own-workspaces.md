# 144. The Director's work is served only from this machine's own Director workspaces

Status: accepted, 2026-12-23

## Context

`docs/specs/director-thread.md`, S7, has the machine that ran a Director session serve its work from the transcript the thread's entry names. The coordinator writes that entry, so the path in it can come from another machine. Claude Code keeps every session's transcript under one `projects` folder, a person's own sessions included. A path under that folder therefore does not show that the session was the Director's.

The own record of a session that drafts an answer or makes a ruling holds no transcript (S7, E9), and its mark goes with its session folder. A Director thread session's record names its newest transcript, so that the page can find its terminal ([ADR 0147](0147-the-acting-coordinator-drives-the-directors-conversation.md)).

## Decision

- **The machine's own workspace record is the proof.** Claude Code names a transcript's folder after the worktree the session ran in, and a Foundry worktree is `worktrees/<project id>/<workspace id>`. The work is served only when the folder's name ends with that path for a workspace this machine owns, and the workspace has a draft's or a ruling's name. A receiver takes a record only from its owner, so no other machine can write one.
- **An archived workspace counts.** The archive keeps the record and marks it deleted, so the work stays readable for as long as its file does (E6).
- **The folder check stays.** The transcript is also under the `projects` folder of one of this machine's Claude accounts, in that session folder, once links are followed.
- **The conversation's own folder counts too.** The Director's standing conversation has no workspace record. It runs in `director/conversation/` under this machine's data directory, so a transcript in the folder Claude Code names after that path is also served. This machine works the path out from its own data directory and reads none of it from the entry.
- **Anything else is `404`,** with the words used for an entry that has no work here.

## Consequences

- A hand-off runs in a folder of its own that is neither. Its summary carries no work, so nothing asks for it.
- Claude Code cuts a folder name at 200 characters and adds a hash. On a machine whose worktree paths are longer than that, the name no longer ends with the workspace's id, and the work is `404`.

## Code

- `crates/foundryd/src/api/director_thread.rs`: `director_folder`, `find`
- `crates/foundryd/src/factory/gate.rs`: `is_directors`
