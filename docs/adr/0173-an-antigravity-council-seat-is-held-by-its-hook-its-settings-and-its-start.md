# 173. An Antigravity council seat is held by its hook, its settings and its start

Status: accepted, 2026-12-29

## Context

A council seat reads a pull request that anyone may have written, and may read nothing outside its worktree and its own files ([council.md](../specs/council.md), CN2). A Claude seat starts with `--tools Read,Grep,Glob` and `--setting-sources ""`. Antigravity's `agy` 1.6.4 has neither: no switch is known that limits its tools to a list, and none that stops it loading what a workspace holds. It also lets a tool run when the `PreToolUse` hook that should judge it fails or times out ([antigravity-contract.md](../antigravity-contract.md)).

A Codex seat's failed turn is reported without the vendor's message, which [166](0166-a-failed-codex-request-is-read-as-a-stopfailure-of-a-seat-or-a-build.md) drops before anything records it.

## Decision

- The seat starts in plan mode, in `agy`'s sandbox, with settings of its own. The daemon's `PreToolUse` check is the first hold and the settings are the second, for when the hook gives no answer. G13 and G14 of the contract page test each.
- The check allows one tool, `read_file`, with an absolute path that resolves into the seat's worktree, its messages or its own saved tool output. Every other tool is refused by name. Such a refusal does not count as a refused read: the model tries tools that it cannot have, and a council must not end for that. A path that leaves the folders does count.
- The seat's hooks are in `.agents/hooks.json` of a folder that Foundry makes for it, not in the worktree. The folder is private to the seat.
- `agy` sends its events through separate short commands, so a late one can arrive after the next turn began. The prompt's hook and the status line carry the time their command started, which the hidden `agy-started` command of `foundryd` reads. An idle status from before the turn does not end it.
- A seat does not start in a worktree that holds a file `agy` would run or load as code: hooks, MCP servers or plugins in any of the four folders it searches, or `.gemini/config.json`. This is refused whether or not the pull request changed the file, because Foundry cannot turn it off.
- Rules, skills, `AGENTS.md` and `GEMINI.md` instruct the model and run nothing. A repository may hold them, as this one does. A council with an Antigravity seat does not start when the pull request adds, changes or removes one, or changes a file that one of them links to, since the author would then be instructing their own reviewer. A link inside a linked folder is followed as well, and one whose target is gone still counts by where it points. A council with no Antigravity seat is not affected.
- One walk follows links, for the check of a seat's read and for this look for changed instruction files. If each had its own, a file could be readable to the seat and unseen by the look. The walk stops at 40 links. A read past that is refused. An instruction link past that, or one that leads to itself, means the links were not read, and no Antigravity seat starts, whether or not the pull request changed the link. A changed link that is not an instruction one does not stop the council for passing 40 links: `agy` cannot follow it either, so it counts only when the path, or a link it passed, is where an instruction is read from. The look compares paths in any letter case, as a macOS disk does.
- The protected paths of the council stay as they are. They say what a council may not merge by itself, for every provider. This rule says which reviewer may read a change.
- A seat is not resumed on Antigravity. A seat whose process ended has lost its turn, and the council says so. A file in the session's own Antigravity folder (`agy/<session id>`) marks it as a seat and lasts as long as the session's record: the seat's session folder goes when its workspace is archived, and a resume after that would open an ordinary session with no sandbox.
- A seat does not start when `agy`'s version cannot be read, since what holds the seat was tested for a version. A person's session still starts.
- A failed turn ends the council with its cause. `agy` gives the cause in `Stop`, and a person needs it to tell a network fault from a used-up account. It is untrusted text, so it is redacted, put on one line and cut to 200 bytes before anything keeps it. It is written before the turn's own file, so a reader that sees the turn sees the cause.
- A seat that is asked for permission fails its turn at once, with a cause of Foundry's own: "Antigravity asked for permission, and nobody answers in a seat." `agy` asks when its settings neither allow nor refuse a tool and the hook gave no answer, and then it sends no `Stop`, so the council would wait for the turn's 20 minute limit. The question is read from the status line's `tool_confirmation_pending`. It counts only when that status started after the turn's latest model call, as an idle status does. A turn fails once: a `Stop` or an idle status of the same turn that comes later says nothing more. A person's own session that asks is still Waiting for you. The G14 read cases count the question as a refusal for the same reason.
- `ANTIGRAVITY_SEATS_OPEN` is `false` until every G13 and G14 line has passed on macOS and on Linux.

## Consequences

- A file that an unchanged instruction file imports with `@path` is not followed. A pull request that changes only such a file is reviewed, and the seat may read the change as an instruction. The seat's reach is the same as for any text it reads in the worktree: it can say something wrong, and it can read nothing more.
- A repository that commits Antigravity hooks, MCP servers or plugins gets no Antigravity seat. Its council needs another provider in that seat.
- A pull request to `AGENTS.md` needs a council with no Antigravity seat, or a person.
- A new version of `agy` may load a new file. The lists are in one place in `antigravity.rs`.

## Code

- `crates/foundry-proto/src/factory.rs`: `ANTIGRAVITY_SEATS_OPEN`
- `crates/foundryd/src/sessions/antigravity.rs`: `SeatParts`, `mark_seat`, `is_a_seats`, `WORKSPACE_FOLDERS`, `RUN_BY_AGY`, `INSTRUCTION_FILES`, `GEMINI_FOLDER`, `instructs`, `runs_nothing_of_its_own`, `stamped_post`
- `crates/foundryd/src/sessions/antigravity_events.rs`: `SeatEvents`, `ASKED_IN_A_SEAT`, `started_command`, `error_of`, `ERROR_AT_MOST`
- `crates/foundryd/src/sessions/factory.rs`: `SeatFiles`, `resumed_seat`
- `crates/foundryd/src/sessions/mod.rs`: `antigravity_seat_env`, `seat_files`
- `crates/foundryd/src/sessions/turns.rs`: `prepare`
- `crates/foundryd/src/api/council_review.rs`: `instructs_agy`, `linked`
- `crates/foundryd/src/seats.rs`: `FailedTurn`
- `crates/foundryd/src/link_walk.rs`: `walk`, `MOST_LINKS`
- `crates/foundryd/src/sessions/hooks.rs`: `follow`
- `crates/foundryd/src/main.rs`: `AgyStarted`
