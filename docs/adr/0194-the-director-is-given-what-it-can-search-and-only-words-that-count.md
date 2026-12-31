# 194. The Director is given what it can search, and only words that count

Status: accepted, 2026-12-31

## Context

`docs/specs/director-acts.md` ("What the Director sees", DA14 to DA16) has the Director's conversation answer about any run, issue, session or merge queue. Its session holds no token and reads only its own folder ([ADR 0146](0146-a-director-session-with-no-project-is-known-by-its-folder.md)), so Foundry must write what it reads. This record says where each part comes from and what is done when a part cannot be read.

## Decision

- **Four files are written for each message, and the body holds their counts and names each held-up run.** `held-up.jsonl`, `issues.jsonl`, `sessions.jsonl` and `merge-queues.jsonl` are each cut to 256 KB. A cut file's first line says how many entries were left out and names them. One text in a line is cut at 64 KB and says how much was left out.
- **A held-up reason is read from the run's events.** The status record keeps the 300-character copy the board shows, because every machine stores it. The whole reason is already in the run's events on every machine.
- **A session's last message is asked for, not synced.** The coordinator asks each online machine once a message, by a carried call that needs `DIRECTOR_SIGHT_SINCE`. The machine hides its known secrets before it answers, and the coordinator hides its own again. The coordinator waits 10 seconds at most for a machine. A machine that is offline, too old or silent leaves a line that says so.
- **An issue's text comes from the last pass's snapshot, and its approval from GitHub.** The text is given only when the snapshot is no older than the approval. An issue approved since is `not_read`, with the reason. An issue with no approval that holds gives its number, its author and `not approved`, and a run on it has no title in `factory-status.jsonl` either. That file gives a run's title only when its issue is approved, or when a whole read of the project's open issues shows that the issue is closed. In every other case, such as a read that failed, the title is left out.
- **A comment is judged by its author where it is read.** `trusted_comments` is the one rule of #2567: the author is an instructor, or is the factory by [ADR 0101](0101-one-factory-identity-decides-who-is-the-factory.md)'s identity. No marker is looked at.
- **What was read of an issue is kept while the issue is unchanged, for five minutes at most.** An approval can be withdrawn and a list of instructors changed without the issue's own time moving, so nothing is kept for longer. A failed read is kept for 30 seconds. A message waits 20 seconds at most for these reads, and stuck runs' issues are read first. A read still going then finishes behind the message, is kept for the next one, and its entry says to ask again. At most 8 reads run at once.
- **A read that fails never holds up the answer.** The entry says what was not read and why, so the Director can say it does not know.

## Consequences

- The first message after a quiet spell costs GitHub reads for each open `factory:*` issue.
- A withdrawn approval can be honoured up to five minutes late in the Director's files. The Director's session has no action, so nothing is done on that text.

## Code

- `crates/foundryd/src/factory/director_thread/sight.rs`: `Eyes`, `GitHub`, `GitHubReads`, `Reader`, `Titles`, `Sight`, `Counts`
- `crates/foundryd/src/factory/director_thread/sessions.rs`: `LastMessages`
- `crates/foundryd/src/factory/github/read.rs`: `trusted_comments`
- `crates/foundryd/src/factory/ledger/list.rs`: `whole_reason`
- `crates/foundryd/src/api/director_job.rs`: `last_messages`
- `crates/foundry-proto/src/messages.rs`: `DIRECTOR_SIGHT_SINCE`
