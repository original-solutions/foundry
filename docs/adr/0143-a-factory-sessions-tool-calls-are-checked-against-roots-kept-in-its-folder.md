# 143. A factory session's tool calls are checked against roots kept in its folder, and an unknown tool is refused

Status: accepted, 2026-12-23

## Context

`docs/specs/session-permissions.md` SP3 asks for one `PreToolUse` hook that the daemon answers from a closed list. Building it (#1953) left some choices open:

- where the daemon finds a session's roots when a hook comes in, since it may have restarted since the session began;
- which tools take no path and are allowed, beyond the few SP3 names;
- how a path is read when the daemon and Claude Code could read it differently;
- what becomes of the deny rules [ADR 0136](0136-a-factory-sessions-reads-names-and-temporary-folder.md) added "until SP3".

## Decision

- **Roots.** The daemon writes a session's roots to `reach.json` in the session's folder when it starts the session, from the same lists as the sandbox block, and reads the file for each call. A restart changes nothing. The session cannot edit the file. A file that is there and cannot be read refuses the call and says to try again.
- **No roots.** A session with no `reach.json` gets the daemon's older answer, which carries no decision. A session started before this change has settings without the new hook, so it goes on as before. A session with the new hook and no file is refused, because the hook's command prints a deny for any answer that is not a well-formed decision.
- **Tools with no path.** Allowed: `TodoWrite`, `WebSearch`, `Agent`, `Task`, `Skill`, `ToolSearch`, `TaskCreate`, `TaskGet`, `TaskList`, `TaskUpdate`, `TaskOutput`, `TaskStop` and `BashOutput`. Every other name is refused, MCP tools included. That covers tools Claude Code has today and a build does not need, such as `Monitor`, `EnterWorktree` and `AskUserQuestion`.
- **A Codex build's tools.** The same check answers a Codex build. Also allowed with no path: `update_plan`, `write_stdin`, and the tools of `CODEX_SUB_AGENTS`, which start and message its sub-agents, as `Agent` does for Claude Code. Codex gives a hook a tool's name with its namespace in front and nothing between them, so `spawn_agent` in the namespace `collaboration` arrives as `collaborationspawn_agent`. A sub-agent's own calls go through the same check. `view_image` is checked as a read. `apply_patch` is checked as a write to every file its headers name, read as Codex reads them: white space around a header counts for nothing, except that in an update a line that starts with a space is context.
- **What a Codex build's hook prints.** Codex takes no output as its go-ahead, so the hook prints nothing when the daemon's answer is exactly the allow, and a deny for anything else.
- **One time-limited look at the folders.** On Linux a Codex build's profile opens every folder beside a denied path by name, so the daemon lists folders from `/` down, and one on a dead mount can hang. The listing runs on a thread of its own, under `Walk`. The machine's check and every start share one `Walk`, so only one look runs at a time. A look waits up to 30 seconds for its turn and has 30 seconds to finish. A late one says so: the check then reports no build, and a start is held and tried again, as for a sandbox that does not start, with a reason of its own (`LISTING_REASON`). It is left running and keeps its turn until it ends, so a dead mount holds one thread and not one for each start.
- **Read-only sessions.** The review, arbiter and Director sessions have no write root and no sandbox, so `Bash` and the three write tools are refused there as well as left out of their tool lists.
- **Skill commands.** `PreSkillShellCommand` is allowed in a session with a sandbox, because the contract tests found such a command runs inside it (A18). It is refused in one without.
- **Paths.** The daemon follows links itself, one part at a time, and checks where the path ends. It refuses a path it could read differently from Claude Code: one that starts with `~`, starts or ends with white space, holds a NUL, or is not in Unicode's composed form. A path with `..` must be inside the roots both when `..` is followed through links and when it is removed from the text first. Closed and denied paths match in any letter case, as a macOS disk does.
- **Other names for a denied path.** On macOS `/System/Volumes/Data/Users/me` and `/Users/me` are the same folder, and following links does not turn one into the other. So closed and denied paths match with that prefix or without it. A read outside the session's read roots is also refused when the file, or a folder above it, is the same file on disk (device and inode) as an entry of the denied list. That catches a hard link to an entry that is itself a file, and a mount of an entry. It does not catch a hard link to a file inside a denied folder, and a hard link or a mount inside a read root is not compared at all.
- **Paths with no fixed target.** `/proc/self`, `/proc/thread-self`, `/proc/<pid>`, `/dev/fd`, `/dev/stdin`, `/dev/stdout` and `/dev/stderr` are refused, and so is everything below them. They mean one thing to the daemon and another to Claude Code, and `/proc/<pid>/root` and `/proc/<pid>/environ` lead to denied files and to tokens. `/.vol`, `/.nofollow` and `/.resolve` are refused as well: on macOS they open a file by number or change how the rest of the path is read.
- **Reads outside the roots.** Read may open a file outside Foundry's data folder unless SP4 denies it, as SP4 says. Grep and Glob search only inside the roots, since one search from a folder above them would return a denied file. A search that names no path is checked from the session's working directory, which is where Claude Code runs it. A pattern's fixed first part must lead inside the roots; the rest is not walked, because neither tool follows a link it meets, even one the pattern names (A13). The session's own saved tool output, which ADR 0136 opened, stays readable.
- **WebFetch.** The host is looked up before the fetch, for at most two seconds. A host that cannot be looked up is refused, with a reason that says the host itself was not refused and to try again. An IPv4 address written inside an IPv6 one, NAT64 included, is checked as the IPv4 address.
- **The deny rules of ADR 0136 stay.** They cost nothing, and Claude Code applies them without the daemon. This replaces that ADR's "SP3's check takes these over".
- **The protocol.** `not_held` refuses a machine below `SANDBOX_SINCE` for every need except `Need::Gate`, whose gate runs no Claude Code session.

## Consequences

- Until every machine is updated, the older ones take no build, gate, review, council, arbiter or Director session. They still run a gate that starts no Claude Code session.
- A tool added by a new Claude Code release is refused by name until it is added to the list.
- `SANDBOX_SINCE` is above every other protocol a need asks for, so a machine too old for both shows two reasons.
- The path is checked, then Claude Code opens it. A command the session runs in between could swap a link in the worktree and get past the check. The spec accepts that.
- A name can give WebFetch a different address from the one the daemon looked up.
- The council seat keeps its own, narrower check and its count of refusals. A Director session with no project uses the same check and count ([ADR 0146](0146-a-director-session-with-no-project-is-known-by-its-folder.md)). No other session's refusals are counted.

## Code

- `crates/foundryd/src/sessions/claude.rs`: `Reach`, `reach`, `write_reach`, `read_reach`, `check_command`, `codex_check_command`, `blocking_hook`, `is_own_saved_output`
- `crates/foundryd/src/sessions/hooks.rs`: `decided`, `tool_decision`, `PATH_FREE`, `CODEX_SUB_AGENTS`, `patched`, `Paths`, `in_any_case`, `is_same_file_as_any`, `follow`, `has_no_fixed_target`, `fetched_host`, `host_outside`
- `crates/foundryd/src/sessions/walk.rs`: `Walk`
- `crates/foundryd/src/sessions/opened.rs`: `around_the_denied`
- `crates/foundryd/src/sessions/mod.rs`: `start_kind_with_terminal`
- `crates/foundryd/src/factory/placing.rs`: `not_held`
- `crates/foundry-proto/src/messages.rs`: `SANDBOX_SINCE`
