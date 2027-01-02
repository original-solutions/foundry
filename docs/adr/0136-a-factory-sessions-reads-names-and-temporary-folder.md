# 136. A factory session reads its own saved tool output, is denied the names Tailscale gives, and reaches its temporary folder by a short name on Linux

Status: accepted, 2026-12-22. Superseded in part by [143](0143-a-factory-sessions-tool-calls-are-checked-against-roots-kept-in-its-folder.md): SP3's check now holds the file tools, and the deny rules below stay beside it instead of being taken over. The rest stands.

## Context

`docs/specs/session-permissions.md` says what holds a factory session. Building its SP2, SP4 and SP5 (#1952) met three places where the text as written breaks a session or misses what it aims at.

- SP4 denies "the transcripts under `~/.claude/projects`". Claude Code also saves a tool result too long for the chat in the session's own folder there, and tells the session to read the file. A `Read(...)` deny rule wins over every allow rule, so a rule for the whole folder leaves the session unable to read its own output.
- SP5 lists each fleet machine's address and name "from the machine list at start". The name in that list is the one a person typed in Foundry. The name that resolves is the one Tailscale gives the machine, and the two can differ.
- SP2 makes the session folder's `tmp/` the `TMPDIR`. Claude Code's sandbox puts Unix sockets there, and Linux allows a socket path of 107 bytes. A session folder under an ordinary service home is already too long, so every sandboxed session would fail at start.

The file tools of a build or gate session also wait on SP3's read check, which is a later issue. Until then nothing kept them from the secrets file.

## Decision

- **Transcripts (amends SP4).** In each `projects` folder the file tools are denied every `*.jsonl`, the session's own included, and everything in every other project's folder. The other folders are listed when the session starts. Each gives a rule for the first character where its name leaves the session's own, so hundreds of folders make a few dozen rules. A folder that cannot be listed is denied whole. The sandbox's `denyRead`, which holds Bash, keeps the whole `projects` folder.
- **Names (amends SP5).** `deniedDomains` holds each listed machine's address, its name in the machine list, and the names `tailscale status` gives for that address. When Tailscale does not answer, the session starts with the addresses and the machine list's names, and the daemon logs it.
- **Temporary folder (how SP2 is met on Linux).** On Linux, where the session folder's `tmp/` is too long for the sandbox's sockets, `TMPDIR` spells it `/tmp/foundry-<session id>`, a link to that same `tmp/`. The files are in the session's folder and Bash gets no write root beyond SP2's. The link is relative because bubblewrap binds the sockets while the machine's root is mounted at `/newroot`, where an absolute link leads nowhere. Something else already at that path refuses the start. The link goes when the session's folder does.
- **Foundry's own files, until SP3.** Every factory session is denied, for Read and Edit, the secrets file, the store, each session's hook token and given files, each terminal's socket, lock and environment file, the folder a GitHub sign-in keeps its token in while it runs, and the credentials file of every account folder, one added later included. It is denied, for Edit, the session settings and marks, the installed versions, `update.json`, `git-askpass`, `git-askpass-service`, each worktree's `.git` file, and the files in a clone that say where git looks and what it runs: its config, hooks, `commondir`, `info`, `refs/replace`, and each worktree's `commondir`, `gitdir` and `config.worktree`. Eight folders no session needs to write are closed to Edit whole: `factory/leases` and `fetches`, whose repositories the daemon runs git in with a GitHub token; `reviews` and `councils`, whose copies of the repository it runs git and review-gate in; `director`, whose record files Foundry alone writes; `removing`, where an archived worktree waits and may be put back; `reads`, the index copies its git reads; and `relay`, which holds the settings and hooks a sandbox's session starts with. SP3's check takes these over.

## Consequences

- A project folder made after a session starts is denied only when a rule already covers its name. Its transcripts are denied either way; its saved tool output and memory are not.
- A session cannot read the memory folder Claude Code keeps for the project's clone, since that is another project's folder.
- Claude Code cuts a folder name at 200 characters and adds a hash. For a worktree path that long, every folder that starts with the same 200 characters counts as the session's own.
- A start does not wait on Tailscale being up, so a session started while it is down can reach a fleet machine by a Tailscale name the machine list lacks. Its address stays denied.
- A resumed session has its own id and so its own link, so a link made before the data folder was moved does not block it. That link stays in `/tmp`, because the cleanup no longer recognises it.
- After the data folder is moved, a build or gate session in an existing worktree is refused, a resumed one included, because the worktree's `.git` file still names the clone's old path. In the clone, run `git worktree repair <the worktree's new path>`, or keep the old path working.
- The rules for Foundry's files are a list of names. A new file that holds a secret needs a new entry until SP3 lands. Other worktrees, other sessions' messages and the files dropped on other terminals stay readable to the file tools.
- Until SP3 lands, Edit and Write still reach everything else the service user can write. That includes the session's own `.claude/` folder, other worktrees, other sessions' messages and skills, `hub-stage`, the rest of each clone, and the person's home folder outside the denied paths.

## Code

- `crates/foundryd/src/sessions/claude.rs`: `deny_read`, `other_projects`, `deny_foundry`, `short_tmp`, `make_short_tmp`, `remove_short_tmp`
- `crates/foundryd/src/sessions/mod.rs`: `fleet_names`
- `crates/foundryd/src/tailscale.rs`: `fleet_names`
- `crates/foundryd/src/sessions/factory.rs`: `remove_folder`, `local_env`
- `crates/foundryd/src/daemon.rs`: `node_config`
