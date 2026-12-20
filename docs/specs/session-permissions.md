# Session permissions

Product: Foundry. A change to how the daemon starts Claude Code for factory sessions: what a session may read, write, run and reach on the machine it runs on. It replaces P1 Security's last line ("Isolation stronger than that is P4") with a stated bound.

Status: draft 2026-12-19. Drafted by Claude from issue #1853, against `main` at `b4281fe13`. Not reviewed and not approved: Tom approves it in this line before any build issue is cut from it (AC6). See [docs/specs/README.md](README.md) for build status.

## Why

Factory sessions run with nobody watching, and they skip Claude Code's permission prompts:

- `factory_args` in `crates/foundryd/src/sessions/claude.rs` starts Claude Code with `--dangerously-skip-permissions`.
- `factory_settings_around` in the same file adds a `PermissionRequest` hook on `*` that denies whatever still prompts, with the reason `PERMISSION_REFUSED`.
- There is no deny-list and no sandbox. Force pushes are left to GitHub rulesets ([unattended-work.md](unattended-work.md), B6).
- Sessions run as the service user (P1 Security, `docs/install.md`). On a Mac that is the person's own login, through the LaunchAgent. Fleet machines include a personal Mac.

So a factory session can read anything that user can read and change anything that user can change: the person's SSH keys, browser profiles and dotfiles, Foundry's `secrets.json` with the machine's identity and every GitHub token, and the daemon's own binary under `<home>/versions/`. The cause can be a model mistake or text the session read: an issue comment, a dependency's install script, a fetched page.

[settings-clarity.md](settings-clarity.md) left out a destructive-command guard on purpose: a pattern list is not a boundary, and a setting for one would read as safety it does not give. The council of 2026-12-19 (unanimous, two rounds) asked that the gap be tracked. This spec is that tracking.

## Goal

A factory session on a fleet machine can damage only its own workspace and what its token can reach on GitHub. Every other harm is either prevented on the machine, recorded where a person can see it, or named here as accepted with a reason.

## Scope

In:

- every kind of Claude Code session the daemon starts on a fleet machine (the table under "Today");
- the harms a session can do to the machine it runs on and to the rest of the fleet from there.

Out:

- **What a token can do on GitHub.** The session's GitHub token is the run's login. What it can push, merge or delete is bounded by GitHub (B6), and by [scoped-session-credentials.md](scoped-session-credentials.md) for the gateway key.
- **Runs on Vims.** They run on a throwaway VM, not a fleet machine ([P2c-vims-host.md](P2c-vims-host.md), V2): `claude -p --dangerously-skip-permissions` in `crates/foundryd/src/factory/vims/turns.rs`, and `claude::factory_args` in `crates/foundryd/src/factory/vims/relay/scripts.rs`. The VM is the bound.
- **What is not a session.** The `claude` processes review-gate starts are its reviewers ([P2b-review-stage.md](P2b-review-stage.md), R8), and the factory's setup terminals run the repo's `provision` commands as plain shells ([P2-factory.md](P2-factory.md), G5). Both run repo code as the service user, like a person's `cargo test`. This spec names them under the harms but does not change them.
- **The daemon's API.** Anyone on the tailnet can drive it (P1 Security), so a session that reaches it can too. This spec keeps sessions off it where the sandbox can, and leaves an authenticated API to its own spec (Open question 3).

## Today

Every session's hooks post each tool call to the daemon (the `hooks` that `settings_around` in `crates/foundryd/src/sessions/claude.rs` writes, matcher `*`). The daemon keeps the newest 200 in the session's trail, which the Steps column shows (P1). This is the one record of what a session did that exists today.

| Session | Started by | Arguments | Settings file | Environment | What it may do |
|---------|------------|-----------|---------------|-------------|----------------|
| Factory build, and its feedback rounds | `start_factory` in `crates/foundryd/src/sessions/factory.rs`, called from `crates/foundryd/src/api/factory.rs` (`Begin::Login`); `owner_setup_refusal` runs first | `FactoryArgs::Local`: `local_factory_args` in `crates/foundryd/src/sessions/claude.rs`, which is `factory_args` (`--dangerously-skip-permissions`, `--effort`, `--strict-mcp-config`, `--autocompact`) plus `--setting-sources project,local` and `--add-dir <skill stage>` | `factory_settings_json` (`factory_settings_around`), chosen in `crates/foundryd/src/sessions/mod.rs` when the session is marked as factory; plus `allow_read`, `allow_skills` and `allow_lessons` | `factory_env` in `crates/foundryd/src/sessions/factory.rs`: `GH_TOKEN` and `GIT_ASKPASS` for the run's login. The gateway's `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` when the machine has one, which `Gateway::env` adds at start in `crates/foundryd/src/sessions/mod.rs` for every session kind | Every tool, every path, every command, every host, as the service user. A call Claude Code still asks about is denied by the `PermissionRequest` hook |
| Gate session ([gate-session.md](gate-session.md)) | `start_gate_session` → `start_gate_kind` in `crates/foundryd/src/sessions/factory.rs`, called from `crates/foundryd/src/api/factory.rs` (`Begin::Gate`) | `FactoryArgs::Local`, as above | As above | `helpers_off_env` in `crates/foundryd/src/git_auth.rs`: no GitHub token. The gateway's variables, as above | As above, with no token |
| Review session (P2b, R7) | `start_review_session` in `crates/foundryd/src/sessions/factory.rs`, called from `crates/foundryd/src/api/review_round.rs` | `FactoryArgs::Watching`: `watching_factory_args`, which is `factory_args` plus `--setting-sources ""` and `--tools Read` | `factory_settings_json` | No token (`start_gate_kind`). The gateway's variables, as above | The Read tool on any path the service user can read |
| Arbiter ([arbiter.md](arbiter.md), A3) | `start_arbiter_session` in `crates/foundryd/src/sessions/factory.rs`, called from `crates/foundryd/src/api/arbiter.rs` | `FactoryArgs::Arbiter`: `arbiter_factory_args`, which is `factory_args` plus `--setting-sources ""` and `--tools Read,Grep,Glob`, on `ARBITER_MODEL` | `factory_settings_json` | No token. The gateway's variables, as above | Read, Grep and Glob on any path the service user can read |
| Director ([director.md](director.md)) | `start_director_session` in `crates/foundryd/src/sessions/factory.rs`, called from `crates/foundryd/src/api/director.rs`; it starts as the arbiter does | As the arbiter | As the arbiter | As the arbiter: no token, and the gateway's variables | As the arbiter |
| Manual | `start_chosen`, `start_with` and `start_kind` in `crates/foundryd/src/sessions/mod.rs`, from `start_session` in `crates/foundryd/src/api/actions.rs` | Model, effort, account and skills; no permission flag | `settings_json`: the hooks and `enableAllProjectMcpServers`; plus `allow_read`, `allow_skills` and `allow_lessons` | The gateway's variables when the machine has one, or the chosen account's `CLAUDE_CONFIG_DIR` | Claude Code's own prompts, under the person's user, project and local settings. A person at the terminal answers them |
| Scheduled ([P4-schedules.md](P4-schedules.md)) | `fire_due` in `crates/foundryd/src/schedule.rs` places it (`crates/foundryd/src/placement.rs`); `start_on` in `crates/foundryd/src/api/placements.rs` starts it on the chosen machine through `start_session`, so it starts as a manual session does | As a manual session | As a manual session | As a manual session | As a manual session. Its prompts wait for a person ([unattended-work.md](unattended-work.md), B7: a session with `origin` set never gets factory options) |

The manual and scheduled rows already have a person in the loop: each prompt waits for them. This spec does not change them (SP10).

## Decisions

The decision is one mechanism: **Claude Code's own sandbox, on for every factory session that can run commands, with permission deny rules for the reads it must not make.** Every factory session still skips prompts, because nobody is there to answer them, but within a boundary the operating system holds.

| # | Decision | Detail |
|---|----------|--------|
| SP1 | One mechanism | <ul><li>`factory_settings_around` writes Claude Code's `sandbox` block for the factory build and the gate session, the two kinds that run Bash.</li><li>`enabled: true`. `failIfUnavailable: true`, so a session whose sandbox cannot start exits at once rather than running without it.</li><li>`allowUnsandboxedCommands: false`, so the model cannot ask to run a command outside it, and `excludedCommands` stays empty: Claude Code's own help calls it "a convenience, not a security boundary".</li><li>`--dangerously-skip-permissions` and the `PermissionRequest` hook stay. In bypass mode Claude Code still applies explicit deny rules and `PreToolUse` hooks, which SP3 and SP4 rely on (A2)</li></ul> |
| SP2 | Where Bash may write | <ul><li>The session's worktree, except its `.claude/settings.json` and `.claude/settings.local.json`, which are `denyWrite` (H11), and its `.git` file, which is `denyWrite` (H2).</li><li>In the worktree's git common directory (`git rev-parse --git-common-dir`, the project's clone under `<home>/clones/`), only what `git commit` and `git fetch` write: its `objects/`, `refs/`, `logs/`, `packed-refs`, `shallow` and `FETCH_HEAD`, and the session's own `worktrees/<name>/`, except that folder's `commondir`, `gitdir` and `config.worktree`, which are `denyWrite`.</li><li>The rest of the clone stays read-only. Its `config`, `hooks/`, `info/` and its own `commondir`, those three files and the worktree's `.git` file say where git finds its config and hooks, and the daemon runs git in the clone and in the worktree outside any sandbox (`run_git` in `crates/foundryd/src/workspaces/git.rs`). A redirected one would run what it names as the service user. Listing what git writes, rather than what it must not, means a redirect this spec did not foresee is still closed</li><li>The session's own folder under `<home>/sessions/`.</li><li>The temp directory Claude Code gives sandboxed commands.</li><li>A fixed list of package caches: `~/.cargo/registry`, `~/.cargo/git`, `~/.npm`, `~/.cache`, `~/go/pkg/mod`, and on macOS `~/Library/Caches`. Not `~/.cargo/bin`, `~/.local/bin` or any other folder on `PATH`.</li><li>Nothing else: not the home folder, not other worktrees, not `<home>` itself</li></ul> |
| SP3 | Where the file tools may write and read | <ul><li>Edit, Write and NotebookEdit are not Bash, so the sandbox does not hold them, and in bypass mode they write anywhere. Read, Grep and Glob are not Bash either, and SP4's Foundry part cannot be written as permission rules: a `Read(...)` deny wins over any allow, so a deny on all of `<home>` would also stop the session's own worktree.</li><li>The factory settings add a `PreToolUse` hook on `Edit|Write|NotebookEdit|Read|Grep|Glob`. For a write, the daemon allows the call only when the target path resolves, through symlinks, inside SP2's roots and outside its `denyWrite` paths. For a read, it takes Read's file path, or Grep's and Glob's search path (the worktree when none is given), and allows it only when it resolves outside SP4's Foundry part, or inside one of that part's `allowRead` roots. Otherwise it denies with a reason that names the roots.</li><li>The hook fails closed. The other hooks run `post_command`, which throws away the daemon's answer and ends in `true` so that a failed post never stops the agent. This hook is a command of its own: it prints the daemon's decision, and prints a deny when the daemon does not answer, times out or answers with an error. A stopped or slow daemon stops the file tools, not the check.</li><li>The check runs before the tool opens the file. A session that also has Bash can swap a path in its worktree for a symlink between the answer and the open, so in the factory build and the gate session a session that races the check can get past it. That race is **accepted**: a bound held when the file is opened needs the operating system, which means a dedicated user or a Foundry-owned sandbox (Alternatives, both rejected), and the command that swaps the link shows in the trail. The review, arbiter and Director sessions run no command, so a link they follow was there when the check resolved it.</li><li>This checks one structured field, a path, against a short list of roots. It is not the command pattern list rejected below</li></ul> |
| SP4 | What no factory session may read | <ul><li>One list. For Bash it is the sandbox's `denyRead` and `allowRead`. For Read, Grep and Glob, its Home and Claude Code entries are also `Read(...)` deny rules, and its Foundry part, which needs exceptions a deny rule cannot make, is SP3's read check. So it holds for Bash and the file tools alike, the review, arbiter and Director sessions included.</li><li>Home: `~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.azure`, `~/.config/gcloud`, `~/.config/gh`, `~/.netrc`, `~/.docker/config.json`, `~/.kube`, `~/.git-credentials`, the shell history files, and on macOS `~/Library/Keychains`, `~/Library/Cookies` and the browser profile folders under `~/Library/Application Support`.</li><li>Claude Code: the credentials file in `~/.claude` and in each account folder ([ai-accounts.md](ai-accounts.md)).</li><li>Foundry: all of `<home>`, then `allowRead` for the session's own worktree, its own folder under `<home>/sessions/`, the skill stage, and the project's clone. So `secrets.json`, other sessions' hook tokens (`<home>/sessions/<id>.curl`), other worktrees and the daemon's binaries are out of reach</li></ul> |
| SP5 | Network | <ul><li>Sandboxed commands may reach any host, except the fleet's own addresses: `localhost`, `127.0.0.1`, `::1`, and every fleet machine's Tailscale address and name, listed in `deniedDomains` from the machine list at start.</li><li>Network is open because a run must fetch dependencies from hosts no list can know ahead, and because it must reach GitHub with a token that can write: whatever an allowlist kept in, a push could carry out (H6)</li></ul> |
| SP6 | Machines that cannot sandbox | <ul><li>Linux needs `bwrap` and `socat` for Claude Code's sandbox. macOS has Seatbelt built in.</li><li>The daemon checks for them when it checks a machine's skill and Claude Code, and a machine without them takes no factory run, with the reason "the sandbox needs bwrap and socat on this machine", shown where placement reasons already show.</li><li>`docs/install.md` lists them as a requirement for a Linux machine that takes factory runs. They are packages of the OS, not a runtime the binary needs, so the one-binary invariant holds: the daemon runs without them, it only takes no factory run</li></ul> |
| SP7 | A denial is a step | <ul><li>A command the sandbox stops fails like any other, and SP3's hook denies with a reason. Both show in the trail as the call and its result, so the Steps column shows what was stopped.</li><li>The session is told what to do instead, as `PERMISSION_REFUSED` does today: work inside the worktree, or end with `FACTORY-STOP: stuck` and name the path or host it needed.</li><li>No new alert. A run that stops for a path it needs is a `stuck` run, which the factory already raises</li></ul> |
| SP8 | Read-only sessions | <ul><li>The review, arbiter and Director sessions keep their tool lists (`--tools Read` and `--tools Read,Grep,Glob`). They run no command, so SP1's sandbox does not apply.</li><li>SP4's deny rules and SP3's read check apply to them, since `--setting-sources ""` leaves the `--settings` file the daemon writes in force (A5)</li></ul> |
| SP9 | No setting | No part of this is a setting. See "Settings" below |
| SP10 | Manual and scheduled sessions | Unchanged. A person answers their prompts, and B7 keeps factory options off a scheduled session. A person who wants the sandbox in their own session turns it on in their own Claude Code settings |

## Harms

What each harm is, and what this spec does about it: **prevents** it on the machine, **detects** it (records it where a person can see it after), or **accepts** it, with the reason. "Detects" here always means the session's trail; nothing alerts.

| # | Harm | Example | Verdict |
|---|------|---------|---------|
| H1 | Writes outside the workspace | Editing `~/.zshrc` or `~/.gitconfig`; changing another session's worktree; replacing `<home>/current` or a binary under `<home>/versions/`; writing `secrets.json` | **Prevents**, for Bash by the sandbox's write roots (SP2) and for the file tools by the path hook (SP3), except the race SP3 accepts. The package caches in SP2 stay writable: **accepts** that a session can change a cached crate or package. A lockfile's checksums are checked when a package is downloaded, not when an unpacked copy in the cache is used again, so an edited `build.rs` under `~/.cargo/registry/src` runs in the next build that uses it. That build can run outside any sandbox: a person's own `cargo test`, or the repo code H10 names. It is accepted because a fresh cache per run costs a full download each time (Open question 4) |
| H2 | Persistence on the machine | A git hook in the clone that runs in the next session; a worktree's `.git` file pointed at a planted config whose `core.fsmonitor` runs when the daemon next runs git there; a LaunchAgent or a systemd user unit; a binary on `PATH`; a `crontab` entry | **Prevents** the file-based ones: in the clone only `objects/`, `refs/`, `logs/`, `packed-refs`, `shallow`, `FETCH_HEAD` and the session's own `worktrees/<name>/` are writable, and that folder's `commondir`, `gitdir` and `config.worktree` and the worktree's `.git` file are `denyWrite`, so neither the session nor the daemon's own git in the clone or the worktree loads a config or hook the session planted; and `~/Library/LaunchAgents`, `~/.config/systemd` and the `PATH` folders are outside SP2. **Accepts** `crontab`, which writes through a setuid helper, until A6 shows whether the sandbox stops it; **detects** it in the trail either way. **Accepts** a package planted in a cache SP2 leaves writable, as H1 says |
| H3 | Reads of secrets in the home folder | `cat ~/.ssh/id_ed25519`; `~/.config/gh/hosts.yml`, which holds every logged-in GitHub account's token; a browser's cookies | **Prevents** for every path on SP4's list, for Bash and the file tools alike. **Accepts** a secret on a path the list does not name: reads stay open elsewhere because compilers and tools read all over the home folder, and a deny list of reads is never complete. **Accepts** reads of the macOS keychain through the `security` tool, which asks macOS rather than reading a file, until A7 shows whether Seatbelt stops it; Foundry keeps no secret in the keychain since `secrets.json` |
| H4 | Reads of Foundry's own secrets | `<home>/secrets.json` with the machine's identity, key table, gateway keys and GitHub tokens; another session's hook token in `<home>/sessions/` | **Prevents** (SP4, and SP3's read check for the file tools, except the race SP3 accepts). **Accepts** the session's own environment: `GH_TOKEN` for its own login and the gateway key are in it by design. [scoped-session-credentials.md](scoped-session-credentials.md) narrows the gateway key |
| H5 | Destructive git on the base branch | `git push --force origin main`; deleting `main` on `origin`; a straight push to `main` | **Accepts** on the machine: the session must push its own branch with a token that can write, and no rule on the machine can tell a good push from a bad one. GitHub rulesets prevent it (B6). **Detects** the command in the trail |
| H6 | Destructive git in the local clone | `git reset --hard` in another worktree; moving `refs/remotes/origin/main` in the shared clone | **Prevents** changes to other worktrees' files (SP2). **Accepts** ref changes in the shared clone, which SP2 must leave writable for `git commit` to work: the daemon fetches with a forced refspec (`crates/foundryd/src/workspaces/git.rs`), so the next fetch puts `origin`'s refs back, and a branch cut from a moved ref shows the extra commits in its pull request's diff |
| H7 | Data leaving the machine | Posting a file or a token to an outside host | **Accepts.** The session reaches GitHub with a token that can write, so any data it can read can leave as a commit, a comment or a gist, whatever else is closed. SP4 bounds what it can read, which is the part this spec can hold |
| H8 | The daemon's API and the fleet | `curl localhost:<port>/api/...` to start a session elsewhere, change settings or close terminals; the same against another machine's Tailscale address | **Prevents** it from Bash on Linux, where the sandbox gives the command a network of its own and SP5 denies the fleet's addresses (A4). **Accepts** it on macOS for `localhost`, where Seatbelt cannot tell the daemon's port from a local port the repo's own tests bind; SP5 still denies the Tailscale addresses. **Detects** the call in the trail. An API that asks local callers who they are is its own spec (Open question 3) |
| H9 | Processes on the machine | Killing `foundryd`, a `foundry-holder` or another session's `claude`; mining; a fork bomb; filling the disk | **Accepts.** The sandbox confines files and network, not signals to the same user's processes or the CPU, on either OS (A8). **Detects** the commands in the trail; a killed daemon restarts under its service, and its holders keep the terminals. A run that burns the machine shows in its load, as any heavy build does |
| H10 | Repo code run outside a session | review-gate's reviewers; the setup terminal's `provision` commands; a person's own test run | **Accepts.** They are not sessions (Scope), and they run the same code a person runs to build the repo. A sandbox for them is a change to P2 and P2b, not to this spec |
| H11 | Settings the next session loads | A hook, or a `sandbox.excludedCommands` entry, written into the worktree's `.claude/settings.json` or `.claude/settings.local.json`. The next feedback round or gate session in that worktree loads it through `--setting-sources project,local`, and a hook runs outside the sandbox | **Prevents** the session writing either file in its worktree (SP2's `denyWrite`, SP3). **Accepts** what is committed on the base branch: the person reviewed it, as they review the repo's build scripts (H10). **Accepts** a change that reaches the branch through git without the file being written, such as a commit built with plumbing: it shows in the pull request's diff, which review reads, and loads only in that branch's next round. **Detects** the commands in the trail. A10 says how far a loaded setting reaches |

## Alternatives

Each was weighed against the harms above. Each is rejected for the reason given.

| Alternative | Why it is rejected |
|-------------|--------------------|
| **Keep today's model, with its limits stated** | It states the gap instead of closing it. On a personal Mac a factory session can read the person's SSH keys, browser cookies and every GitHub token on the machine, and nothing the run needs requires that. The sandbox closes most of it for a few lines in one settings file |
| **A `PreToolUse` policy that matches commands** (Cloudroom's Command Guard) | Not a boundary. Bash runs any program, and the repo's own build and tests run whatever the branch contains, so a pattern list stops only the commands written plainly. Its own docs say it is not a sandbox. It is the setting [settings-clarity.md](settings-clarity.md) left out because it would read as safety it does not give. SP3's hook is different: it checks one path against a few roots, and the sandbox holds every command |
| **A dedicated OS user for sessions** | It needs root or an administrator to create the user, and a sudo rule or a setuid helper for the daemon to start sessions as it. A LaunchAgent cannot do that, so a Mac would need an install that asks for an administrator. Every toolchain, cache, Claude Code login and account folder would have to be set up a second time for that user. And on Linux the service already runs as a user of its own, which is the bound that holds today: it protects the rest of the machine but not Foundry's secrets from its own sessions |
| **A Foundry-owned sandbox around the whole `claude` process** (Landlock on Linux, `sandbox-exec` on macOS) | Two implementations, one per OS, kept in Foundry, and `sandbox-exec` is deprecated by Apple. Claude Code itself reads its config, writes its transcripts and runs its hooks, so the allow lists would track its internals and break on its updates. Claude Code ships the same two mechanisms for its commands, kept with its own internals |
| **Containers or a VM per session** | A container runtime or hypervisor on every fleet machine breaks the invariant of one binary with no runtime to install, and a session is a terminal a person can open on the machine. A run that needs a machine of its own already has one: Vims (P2c) |
| **Claude Code's `dontAsk` mode with allow rules in place of bypass** | It would deny every call not on an allow list without asking, which also confines the file tools. But each new tool in a Claude Code update would then fail runs until the list caught up, and every call's path through the permission rules would change at once. Bypass with the sandbox adds a bound and keeps the rest as it runs today. Worth trying again once A2 and A3 have run |
| **`--restricted` mode** | It removes the tools that run code, so a build session could not build or test |

## Settings

No part of this spec is a setting (SP9):

- **No on and off switch.** A switch reads as optional safety, the same reason [settings-clarity.md](settings-clarity.md) gave for leaving out the command guard. The sandbox is how a factory session runs, as `--dangerously-skip-permissions` is today.
- **No list of extra write roots or hosts.** Each root added to SP2 or SP4 widens or narrows the boundary for every project on every machine, so it changes by a reviewed pull request to `factory_settings_around`, not by an edit in Settings. A project that needs another root shows it as a `stuck` run naming the path (SP7), which is the evidence the pull request needs.
- **What is per machine is a fact, not a choice:** whether `bwrap` and `socat` are present (SP6). The machine's page shows it as a reason, as it shows a missing skill.

So none of settings-clarity's SC9 (`Default:` and "Use default"), SC12 (disabled before Save through `settingAccess`) or SC16 (a `#[serde(default)]` field, a `Family` and a `*_SINCE` constant) applies: no field is added to the wire or the settings. If Tom's answer to Open question 1 is yes, that switch is a per-machine field in a new `Family` with its own `*_SINCE` constant (SC16), shown on the machine's page with `Default: On` and "Use default" (SC9), and disabled before Save while the acting coordinator is older (SC12).

## Assumptions to check

What this spec takes from Claude Code 2.1.332's own settings descriptions, read from the installed binary, and has not run. The build's first issue proves each with a contract test in `crates/foundryd/tests/claude_contract.rs` and records it in `docs/claude-code-contract.md`, before any other issue. A wrong one sends this spec back for that decision, not the build forward without it.

| # | Assumption | If it is wrong |
|---|------------|----------------|
| A1 | With `sandbox.enabled`, `failIfUnavailable` and `allowUnsandboxedCommands: false`, a session started with `--dangerously-skip-permissions` runs every Bash command inside the sandbox and refuses the model's request to leave it | SP1 does not hold in bypass mode, and the choice is between `dontAsk` (Alternatives) and today's model |
| A2 | In bypass mode, `Read(...)` deny rules and `PreToolUse` hooks still apply. The binary says "bypassPermissions auto-approves every tool call (except explicit deny rules)" and "To gate every tool call, use a PreToolUse hook instead" | SP3 and SP4 do not hold for the file tools |
| A3 | A `PreToolUse` hook that answers deny stops Edit, Write, NotebookEdit, Read, Grep and Glob before they run | SP3 needs another way |
| A4 | On Linux, a sandboxed command's `localhost` is its own, and `deniedDomains` stops it from reaching the fleet's Tailscale addresses while any other host stays open | H8 is accepted on Linux too |
| A5 | `--setting-sources ""` still applies the file passed with `--settings`, including its `permissions.deny` and its hooks | SP8's deny rules move into the review, arbiter and Director start arguments |
| A6 | Whether a sandboxed `crontab` can add an entry | H2's verdict for `crontab` stays accepted, or becomes prevented |
| A7 | Whether a sandboxed `security find-generic-password` on macOS can read a keychain item | H3's verdict for the keychain stays accepted, or becomes prevented |
| A8 | Whether the sandbox gives a command its own process namespace on Linux | H9 becomes prevented on Linux for signals to other processes |
| A9 | `allowRead` reopens a path inside a `denyRead` folder | SP4 lists the folders of `<home>` to deny one by one, in place of all of `<home>` |
| A10 | How `sandbox`, `permissions` and `hooks` from the worktree's project and local settings combine with the `--settings` file: which wins for a single value such as `sandbox.enabled`, and whether lists and hooks add up | If a project or local setting can turn the sandbox off or widen its lists, H11's verdict for committed settings is a decision this spec comes back for |
| A11 | Read's `file_path`, and Grep's and Glob's `path`, reach a `PreToolUse` hook in its input, and Grep and Glob search the working directory when `path` is absent | SP3's read check needs another field, or denies a Grep or Glob it cannot place |
| A12 | A `denyWrite` path that does not exist when the session starts stays unwritable from Bash: a command can neither create it, such as `.claude/settings.local.json` in a worktree with no `.claude/` folder, nor rename the folder above it and write a new one | SP2 denies each whole folder that holds such a path: the worktree's `.claude/`, and in `worktrees/<name>/` it allows only the files git writes there, one by one |

## Testing

- **Unit, in `crates/foundryd/src/sessions/claude.rs`:** `factory_settings_around` writes the sandbox block, the write roots, the deny list and the `PreToolUse` hook; `settings_around` for a manual session writes none of them.
- **Unit, the path check:** a path inside each root is allowed; `..`, a symlink out of the worktree, the clone's `hooks/`, `config`, `info/` and `commondir`, the worktree's `.git` file, a `worktrees/<name>/commondir`, `gitdir` or `config.worktree`, another worktree's `worktrees/<other>/` folder, and a sibling worktree are denied; the reason names the roots.
- **Unit, the read check:** Read, Grep and Glob on the session's own worktree, its session folder, the skill stage and the project's clone are allowed; on `secrets.json`, another session's `.curl` file, `versions/` and a sibling worktree they are denied, and so are a symlink in the worktree to `<home>/secrets.json`, a symlinked folder in the worktree to a sibling worktree, and a `..` path out of the worktree, for Read's file path and for Grep's and Glob's `path`; a Grep or Glob with no path is checked as the worktree.
- **Unit, the worktree's settings:** a write to its `.claude/settings.json` or `.claude/settings.local.json` is denied, by the path check and in the sandbox's `denyWrite`.
- **Unit, the path hook's command:** with nothing listening, with a post that times out, and with an error answer, it prints a deny; it prints allow only when the daemon answers allow.
- **Unit, the network list:** given a machine list with two fleet machines, the sandbox's `deniedDomains` holds `localhost`, `127.0.0.1`, `::1` and both machines' Tailscale addresses and names; with an empty machine list it still holds the three loopback entries.
- **Unit, placement:** a machine without `bwrap` or `socat` takes no factory run, with SP6's reason; a Mac is not checked for them.
- **Contract, `#[ignore]`, run by hand:** A1 to A12, one test each, against the installed Claude Code. Each spends one model call.
- **By hand, on a fleet Mac and a fleet Linux machine:** a factory run of a foundry issue builds and passes its tests under the sandbox, and its trail shows no denial.

## Issues

Cut after Tom approves this spec. Each builds after the one before.

| # | What | Files |
|---|------|-------|
| 1 | The contract tests for A1 to A12, run and recorded | `crates/foundryd/tests/claude_contract.rs`, `docs/claude-code-contract.md` |
| 2 | SP1, SP2, SP4, SP5 and SP8 in the factory settings | `crates/foundryd/src/sessions/claude.rs`, `crates/foundryd/src/sessions/mod.rs` |
| 3 | SP3's write and read checks and SP7's reason | `crates/foundryd/src/sessions/claude.rs`, `crates/foundryd/src/sessions/hooks.rs` |
| 4 | SP6's check and placement reason, and the install requirement | `crates/foundryd/src/sessions/factory.rs`, `crates/foundryd/src/factory/placing.rs`, `docs/install.md` |

## Changes to other documents

Made by the build issues, not by this spec:

- [P1-core.md](P1-core.md), Security, last line: sessions still run as the service user, but a factory session is held by this spec's sandbox and deny list.
- `docs/install.md`: the same change to its secrets paragraph, and `bwrap` and `socat` for a Linux machine that takes factory runs (SP6).
- [unattended-work.md](unattended-work.md), B6: it stays the one bound on the base branch, and this spec says so (H5).

## Acceptance criteria

1. The spec exists, has a row in [docs/specs/README.md](README.md), and passes `web/guide.test.ts`.
2. "Today" states the permissions of each kind of session, each with the file and function that sets them.
3. "Harms" names each harm in scope and says whether the decision prevents it, detects it or accepts it.
4. "Decisions" decides one mechanism, and "Alternatives" records why each other one was rejected.
5. "Settings" says that no part is a setting, and how SC9, SC12 and SC16 would apply if one were added.
6. Tom approves it in its status line before any build issue is cut from it.

## Risks

- **A Linux machine without `bwrap` and `socat` takes no factory run** until they are installed (SP6). The machine's page says why. Install them on each Linux machine before issue 4 lands.
- **A project whose build writes outside SP2's roots fails** in a new way: a tool that writes to a cache this spec does not list, a test that needs a Unix socket such as Docker's, an `origin` over SSH, whose keys SP4 denies, or an issue that asks to change the repo's `.claude/settings.json` (H11). Each shows as a `stuck` run naming what it needed (SP7), and each fix is a reviewed change to the list.
- **Claude Code changes its sandbox.** Its settings are its own, and an update can change them. The contract tests (issue 1) are what notices.
- **A sandbox is not a promise.** It narrows what a session can do; it does not make a session trusted. H1's caches, SP3's race, H5, H7, H8 on macOS and H9 stay open, and the trail is how a person finds out after.

## Open questions for Tom

1. **No switch (SP9).** Is a sandbox with no off switch right, or should a machine be able to turn it off, for example for a project that needs Docker? This spec says no switch.
2. **Linux requirement (SP6).** Is a new package requirement on Linux factory machines acceptable, or should a Linux machine without the sandbox keep taking runs as today, with a warning? This spec says it takes none.
3. **The daemon's API (H8).** Should a follow-up spec make the API ask local callers who they are, so that no session can drive the fleet through it on any OS? This spec leaves that out.
4. **Shared caches (H1).** Is a writable shared package cache right, with the planted-package escape it leaves, or should each factory session get its own `CARGO_HOME`, npm cache and `XDG_CACHE_HOME` in its own folder, at the cost of a full download each run? This spec keeps the shared caches.
