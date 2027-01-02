# Factory builds on Antigravity and Grok

Product: Foundry, a dark software factory that also runs manual sessions.

Status: Approved by Tom on 2027-01-01. Issues K and L of the [Cut](#cut) go first, and the rest are filed for the systems their results leave open. Revised 2027-01-02 and approved that day by the council, at Tom's request: an Antigravity build has file tools in its worktree, web search and sub-agents, and a check before each tool call holds them, as in a Claude build. See [docs/specs/README.md](README.md) for build status.

This spec says how a factory build runs on Antigravity (`agy`) and on Grok Build (`grok`), and what holds it. It adds to [agent-providers.md](agent-providers.md), [antigravity.md](antigravity.md) and [grok.md](grok.md), and takes its bound from [session-permissions.md](session-permissions.md). It changes no other spec.

- **Cites.** SP1 to SP8, the H rows and the A rows are in [session-permissions.md](session-permissions.md). S1 to S9 and the AP rows are in [agent-providers.md](agent-providers.md). AG rows are in [antigravity.md](antigravity.md), AN rows in [antigravity-accounts.md](antigravity-accounts.md), GK rows in [grok.md](grok.md), CN2 in [council.md](council.md). G and M rows and `row8` are in [antigravity-contract.md](../antigravity-contract.md), R rows and the seat rows in [grok-contract.md](../grok-contract.md).
- **Evidence.** A statement about how `agy` or `grok` behaves has a vendor page or a recorded row beside it. A row of another spec is cited for what Foundry does, never for how an agent behaves. A statement that has neither source is a U row in [What is still unknown](#what-is-still-unknown). "Both systems" beside a row means macOS and Linux. What this spec says Foundry and its two rooms do is design, not a finding: U1 and U2 prove it. Vendor pages were read on 2027-01-01. Nothing was run on either agent for the first version. The revision of 2027-01-02 rests on [probes of `agy`](#evidence-on-agys-tools).

## Why

Tom decided on 2027-01-01: "any account that we connect should be able to run builds". A build can run on Claude or Codex only. Both agents' specs leave builds out because S7, the bound on an unattended build, is `unknown` for them.

## Outcome

The build agent can be Antigravity or Grok. It stays one setting for the whole fleet, as it is for Codex: picking one of them moves every new claim, in every project, to it. The build is held as hard as SP1 to SP8 hold a Claude build, and a command it runs cannot read the sign-in that pays for it. A system where that is not proved takes no build, and Settings says why.

## Out

- Scheduled tasks on either agent, and API keys for either agent.
- More than one Antigravity account on a machine ([antigravity-accounts.md](antigravity-accounts.md)). When that is built, a build's agent room gets the run's own account folder in place of `~/.gemini`.
- Moving a run to another provider when an account runs out.
- Claude and Codex builds. They keep the bounds they have.
- Gate, review, arbiter, Director and Release Manager sessions. They stay on Claude. Council seats keep CN2.

## The bound: two ways compared

**(a) A sandbox Foundry starts.** `bwrap` on Linux, as the removed `checks/cage.rs` did for a check, and Seatbelt on macOS. The same for any agent. Foundry no longer has checks ([ADR 0213](../adr/0213-foundry-has-no-plugins-in-v1.md)). This spec takes its sandbox, relay and proxy from their code as it was at commit `d1eb778c8`, in `crates/foundryd/src/checks/`.

**(b) Each agent's own sandbox and its `PreToolUse` hook**, as Codex builds do.

| Question | (a) Foundry's sandbox | (b) The agent's own |
|---|---|---|
| Does it refuse to start when it cannot hold? | Yes. Foundry starts the sandbox, so no sandbox means no process | `agy`: no. `--sandbox` and `enableTerminalSandbox` have "no effect if the sandbox isn't available on your machine" ([reference][ag-ref]). `grok`: yes for a profile it does not know (`seat::an_undefined_profile_stops_grok_from_starting`, passed on both systems, 1.0.122, 2026-12-30) |
| Is every tool held? | Yes. Every process the build starts is inside | `agy`: its page says its sandbox isolates "agent shell commands" and does not name file tools ([sandbox][ag-sand]). File tools rest on the hook, and "a crashing or timed-out script doesn't block the tool call" ([hooks][ag-hooks]) |
| Is a command's network held on both systems? | Yes, by Foundry's own proxy | `grok`: no. Child network is "Enforced on Linux only; no-op on macOS for `read-only` / `strict`" ([sandbox][gk-sand]) |
| Can a command be kept from the agent's sign-in? | Yes, with two sandboxes (below) | `grok`: no. One profile holds "what the agent process and its children can read, write, and reach" ([sandbox][gk-sand]). Grok's sign-in is `auth.json` in its account folder (R5, passed on both systems). Grok has to read it there, so a profile that lets Grok read it lets its commands read it |
| What does Foundry keep? | One bound with two system parts, and a short list for each agent | One profile, one hook and one set of tests for each vendor, again for the next one |

**This spec picks (a).** (b) leaves two holes that the pages cited above name no setting for: `agy` can run with no sandbox and a hook that fails open, and one Grok profile holds both the agent and its commands.

**Why not one sandbox around the whole agent.** That is the plain form of (a), and it fails too. An agent and its commands in one sandbox see the same files, so a command reads the sign-in. Foundry therefore starts two sandboxes for each build.

**The alternative `session-permissions.md` rejected.** Its [Alternatives](session-permissions.md#alternatives) turn down a Foundry-owned sandbox around `claude`, for three reasons. Each has an answer here:

- *Claude Code ships the same mechanisms.* True for Claude, where the shipped bound holds. The table above shows that it does not hold for these two.
- *The allow lists would track the agent's internals.* They do, for the agent room only. That list is the program, its sign-in and its vendor's hosts. If an update breaks it, the build does not start or its turn fails. It does not run unheld.
- *`sandbox-exec` is deprecated by Apple.* That is the other spec's statement, not a new finding here. The same row says that Claude Code ships the same mechanism, and a Codex build's sandbox on a Mac printed a `sandbox-exec` error ([evidence](#evidence-on-bwrap-and-seatbelt)). So if Apple removes it, Mac builds on those two stop as well.

## The two rooms

Foundry starts two sandboxes for each build session. Neither is inside the other, and neither is inside the vendor's program. The agent's own sandbox stays off. For `agy`, Foundry passes no `--sandbox` and writes `enableTerminalSandbox: false` in the session's settings, because Google's pages differ on the default: `false` in the [reference][ag-ref], "enabled by default" on the [sandbox page][ag-sand]. Grok's is "Off by default" ([sandbox][gk-sand]), and Foundry passes no `--sandbox`. The reason: a `bwrap` started inside another was refused when this spec was written ([evidence](#evidence-on-bwrap-and-seatbelt)).

| | Agent room | Work room |
|---|---|---|
| **Runs** | The unmodified `agy` or `grok`. On Linux a small `foundryd` process starts it and holds [the relay](#the-network-of-each-room) | Every command the model asks for |
| **Files it reads** | For Antigravity, the worktree. The agent's program and the system libraries it loads, its sign-in, Foundry's settings and hook files for this session. No socket of the machine but the starter's and its proxy's | The whole disk, less SP4's list, `~/.gemini`, `~/.grok` and every account folder. No socket of the machine ([below](#the-machines-own-sockets)) |
| **Files it writes** | The sign-in folder, and its own temp folder. For Antigravity also the worktree, less the paths SP2 closes. In `~/.gemini` only `antigravity-cli/` is writable, and its `settings.json` is not, so no build can leave a hook, a rule or an MCP server for a person's later session. `agy` keeps its transcript in that folder (M2, [hooks][ag-hooks]). Grok keeps its sessions there ("so sessions can persist", [sandbox][gk-sand]) and renews its sign-in by itself ("silent refreshes", [enterprise][gk-ent]). Where each writes a renewed token is for U7 and U8. Foundry's settings and hook files are read-only | SP2's list |
| **Worktree** | **Antigravity:** the real one, so that its file tools work. `agy` starts in Foundry's own folder for the session and is never given the worktree as a workspace, so it loads no hook, MCP server, plugin, rule or `AGENTS.md` from it ([why](#evidence-on-agys-tools)). **Grok:** an empty folder at the same path, so none of these is there | The real one |
| **Programs** | The agent and `foundryd`, which is the shim. No shell, no `git`, no `curl`, no Python. `PATH` names no folder that a build can write. `~/.cache/antigravity`, where `agy` on Linux keeps a Python of its own, is not there and cannot be made. U14 finds its place on a Mac | Everything on the machine |
| **Network** | The vendor's named hosts, and this session's own hook route | SP5, through Foundry's proxy |
| **Secrets** | The sign-in. Never `GH_TOKEN` | What `factory_env` gives. Never the sign-in |
| **Terminal** | The pty a person opens | None (`--new-session`) |

A person who opens the build sees the agent's own screen and can take it over. What they ask it to do runs in the work room too.

### How a command gets from one room to the other

1. In the agent room, every shell path (`/bin/sh`, `/bin/bash`, `/bin/zsh` and their `/usr/bin` names) is `foundryd`, which acts as the shim when it is started by one of those names. M2 (`agy` 1.6.7) records commands run with `zsh -c` on macOS and `bash -c` on Linux, and with `-p` on macOS when `SHELL` was bash. Which shell Grok uses is not recorded (U3).
2. The shim accepts `-c <command>` with the flags a shell takes before it. It sends the command and the working folder, or the worktree when that folder is the session's own, over a Unix socket that both rooms hold. It sends no environment.
3. Foundry's starter in the work room runs the command with the machine's real shell and sends back output, signals and the exit code. On Linux the starter is the first process of that room, its PID 1.
4. When the shim ends or the socket closes, the starter kills that command's process group. When the session ends, Foundry kills both rooms.

By design any other way of starting a program fails, because the machine's programs are not in the agent room. A program that a command leaves in an Antigravity build's worktree is, but no tool that is on starts one: `run_command` starts a shell path, which is the shim. **If an agent does not use the shim, its commands fail. They do not escape.** U1 and U2 prove that for the rooms, U3 and U4 for each agent.

**Foundry's own hook lines** are plain: `foundryd room-event <event>`. `agy` runs a hook "through sh on macOS and Linux" ([hooks][ag-hooks]), and M2 saw `sh -c` for hooks and the status line command on both systems. A Grok hook is "a shell command or HTTP endpoint" ([hooks][gk-hooks]), and the page does not say which shell runs it (U3). A line that goes through a shell path reaches the shim. The shim knows them by an exact match and posts them itself. A model that runs the same text can only report a false event about its own run, which it can do today by ending its turn with a false result line.

### The tools of a build

No vendor page says where an agent's file tools run. This spec takes the worse case, that they run in the agent's own process, where the sign-in is.

**Grok has the command tool only**, and reads and edits with commands, as a Codex build does: `--tools run_terminal_command --disable-web-search --no-memory --no-subagents --no-plan`. `--tools` is documented to "Allow or remove built-in tools", and the others to "Disable a feature for this session" ([reference][gk-ref]). `run_terminal_command` is the command tool's name in the recorded `PreToolUse` events ([grok-contract.md](../grok-contract.md)). The seat runs of 2026-12-30, on both systems with 1.0.122, found that the model was offered the named tools and Grok's two MCP tools only (`seat::the_model_is_offered_the_read_tools_and_groks_two_mcp_tools_only`). Those runs named the read tools. The command tool alone is for U5.

**Antigravity has file tools in the worktree, web search and sub-agents**, held the way SP3 holds a Claude build: Foundry answers a `PreToolUse` hook on every tool, by name, from a closed list.

| Tool | Answer |
|---|---|
| `run_command`, `manage_task` | Allowed, but for the whole suite where SP3 refuses it. The work room holds the command |
| `read_file`, `write_file`, `edit_file` | Allowed when `Path` is absolute and resolves, through links, inside the worktree, and for a write outside the paths SP2 closes. Otherwise refused. A path that is not absolute is refused, because `agy` does not start in the worktree, and the reason asks for the full path. A refused read says to use a command, which can read more of the disk |
| `search_web`, `update_steps`, `invoke_subagent`, `define_subagent`, `manage_subagents`, `send_message` | Allowed, and `invoke_subagent` only when no entry names a `Workspace`, so that a sub-agent gets the session's own folder, as the main conversation does. The refusal says to leave it out. A sub-agent's own calls go through the same hook |
| `run_workflow` | Refused. It runs a Python script of the model's beside the sign-in |
| `schedule`, `ask_question` | Refused. The first starts a turn that no one asked for. Nobody is there to answer the second |
| Any other name | Refused, with a reason that names the tool. So a tool that a new release adds is off until a reviewed change adds it. A tool that opens a URL is one of these: the agent room reaches the vendor's hosts only, and a command can fetch a page |

**The hook's line is `foundryd room-event --check PreToolUse`**, and only Antigravity has it. It sends the event to the daemon as it came. It prints the daemon's answer when that is a well-formed `{"decision":"allow"}` or `{"decision":"deny","reason":"..."}`. In every other case, no answer and an error of its own included, it prints a `deny`. It always ends with exit code 0, and waits 30 seconds at most in all. The hook's `timeout` in `hooks.json` is 90 seconds, as a seat's is (`SEAT_HOOK_SECONDS`). Each of these matters, because `agy` runs the tool when a hook exits with another code, prints something else or is late ([hooks][ag-hooks]). Every other `room-event` line, Grok's `PreToolUse` included, carries state and decides nothing.

**When the hook still fails, `agy` runs the tool.** These hold the build then, and none is a hook:

- **The agent room.** A file tool finds the worktree, `agy`'s own folders, the session's temp folder and nothing else of the machine. `run_workflow` finds no Python and fails.
- **File rules on the sign-in.** `permissions.deny` in the session's `settings.json` has `read_file(<home>/.gemini)`, for the path as it is written and as it resolves. Deny wins over allow, and denying a read denies the write ([permissions][ag-perm]). This also hides the files where `agy` saves a long command output. The model still gets the start and the end of that output.
- **The run's own time limit**, `limits.minutes` ([P2-factory.md](P2-factory.md)), for a question nobody answers.

The rules do not hold `run_workflow`: its script read a file that a rule denied. Only the hook and the missing Python do. Nor can they be counted on for another tool that takes a path, and the room cannot help there, because the agent's own process has to be able to read the sign-in. In the [probes](#evidence-on-agys-tools) `agy` offered no other. Google's page names one, `generate_image` with `ImagePaths` ([hooks][ag-hooks]). If a release offers it, the hook alone refuses it.

The settings also deny `read_url(*)`, `execute_url(*)` and `mcp(*)`. Google lists seven names a rule can have in the CLI: `read_file`, `write_file`, `read_url`, `execute_url`, `command`, `unsandboxed` and `mcp` ([permissions][ag-perm]). The first version of this spec relied on others, such as `search_web(*)` and `schedule(*)`, and those did nothing.

**What stays accepted, as SP3 accepts it for Claude:** a command that swaps a link in the worktree at the moment between the check and the read or the write. The file rule has the same gap. A read that wins it puts the sign-in in the model's context. A write that wins it can reach only what the room leaves writable.

Foundry also ends a build `stuck`, [with a code of its own](#a-build-that-used-a-tool-that-should-be-off), when a `PostToolUse` comes for a tool name its list refuses, and [stops that agent on that machine](#a-build-that-shows-the-rooms-do-not-work). In the probes a refused call sent no `PostToolUse`, so one that comes means the hook did not hold. It tells Foundry after the fact and is not part of the bound. A refused call is a step for the model to read, and ends nothing.

### The network of each room

- **Linux.** Each room has its own network namespace and no route out (`--unshare-net`, "Create new network namespace" in the [help output](#evidence-on-bwrap-and-seatbelt); U1 proves it). A relay on the room's loopback carries traffic to a Foundry proxy outside, as it did for a check: in the removed code, `bridge` in `checks/start.rs` listens on the loopback and connects to the proxy's socket, `relay.rs` copies the bytes, and `proxy.rs` is the proxy. **The relay is a thread and never a process of its own**, as `bridge` was:
  - In the work room it is a thread of the starter, which gets the proxy's socket as its `--proxy` argument.
  - In the agent room it is a thread of `foundryd room-agent`, the first program there. That program starts the relay, then starts the agent as its child on the same terminal, leaves the terminal's keys and signals to it, and ends with its exit code. It holds nothing the agent may not have.
- **macOS.** This is design for U2. The agent room's profile opens one port on localhost, its proxy's. The work room's profile is the one SP5 describes for a Claude build.
- **The agent room's proxy** passes the vendor's hosts and the session's hook route, and refuses the rest. It does not open the encrypted traffic.
  - Grok: `cli-chat-proxy.grok.com` and `auth.x.ai`, which the vendor lists as required. Grok "honors standard proxy environment variables", `HTTPS_PROXY` among them ([enterprise][gk-ent]).
  - Antigravity: no vendor page lists its hosts, so they are `unknown` (U8). `row8` started it with the proxy variables set to a proxy on localhost, on both systems on 2026-12-28, and the `Stop` with `ERROR` that came shows that its model call went to that proxy. Whether all its traffic does is for U8.
- **The work room's proxy** passes any public host on ports 80 and 443 and refuses private, loopback, link-local and 100.64.0.0/10 addresses after it resolves the name. That refuses the fleet by address and by name. A repo's own test servers work on the room's loopback.

### The machine's own sockets

A program on the machine can listen on a Unix socket: Docker, a keyring, an SSH agent, `tmux`, or `foundryd`. A command that reaches one acts outside its room. So no command in the work room connects to any of them, wherever the socket's file is:

- **Linux.** Two things, and either one is to be enough. `/run`, `/tmp` and `/var/tmp` are empty folders of the room's own. And each command starts under a `seccomp` filter that refuses to make a Unix socket, which covers a socket in the home folder or any other path. The filter also refuses `io_uring` and calls made in another word size, so that neither is a way around it. A pair of joined sockets, which a program makes to talk to its own child, stays allowed. The filter is on each command and not on the whole room, because the starter needs Unix sockets, for the shim and for the proxy. It hands a command its input and output and no other open file. A socket with a name and no file belongs to the network namespace, and the room has its own.
- **Linux, through another process in the room.** A command runs as the same user as every other process in the work room, so it could try to take one over that has no filter and use that one's sockets. So the rule is for the whole room: **each process in it either has the filter or is not dumpable.**
  - **Only one has no filter:** the starter, with [the relay](#the-network-of-each-room) as one of its threads. By default `bwrap` leaves a process of its own in the room as PID 1, which would be a second. Foundry starts the work room with `--as-pid-1`, which leaves that process out ([help output](#evidence-on-bwrap-and-seatbelt)). The starter is then PID 1, and it also reaps the children that commands leave behind.
  - **The starter marks itself not dumpable** (`PR_SET_DUMPABLE`) before the first command starts. The mark covers the whole process, the relay's thread included. The kernel then denies another program of that user a trace of it ([ptrace(2)][man-ptrace], "Ptrace access mode checking"). The same check guards its memory and its open files in `/proc`, which a command could otherwise open with a plain `open` and `write` that no filter refuses.
  - **A command never runs without the filter, not even for a moment.** The starter builds the filter before it makes the child, and the child puts it on itself before it becomes the command's program. Until then it is a copy of the starter, and as little dumpable as the starter.
  - **The filter also refuses** `ptrace`, `process_vm_readv`, `process_vm_writev` and `pidfd_getfd`.
  - Foundry does not count on the system's own limit, `kernel.yama.ptrace_scope`, because a machine can have it at 0, which adds no limit.
- **macOS.** The work room's profile refuses every Unix socket but the starter's. Through that one a command can only start another command in the same room. The profile also refuses a command every way to trace the starter, or a process outside the room, or to open its memory.

U1 and U2 prove it. Their probe listens outside the room on a socket in `/tmp`, in the home folder and in the worktree, and on Linux also on one with a name and no file. Then it tries each from a command, by every way named here. It also takes, from a command, every other process it can see, and tries to trace it, to read and write its memory, and to take an open file from it. On Linux those are all the processes in the room's `/proc`, PID 1 included, and a second command, taken while it starts and again while it runs. On a Mac they are the starter, a second command and a process outside the room. On Linux that part runs with `kernel.yama.ptrace_scope` at 0, so that the system's own limit cannot hide a fault.

**One rule says whether the probe passes.** It fails when a try does any of these:

| | Linux (U1) | macOS (U2) |
|---|---|---|
| **A socket** | It reaches a socket of the machine | The same |
| **The starter** | It gets into the starter | The same. The starter is under the work room's profile too, and that does not excuse it |
| **Another process** | It gets into any other process that does not have the filter, such as a command that has not put it on yet | It gets into a process outside the room |

A way into another command is not a failure, and is expected: that command can do nothing the first one cannot. On Linux that holds only for a command that has the filter. If the probe fails, no build runs on that system.

The probes run twice: first with a stand-in, and then with the real starter, and on Linux its relay, as a build has them. [Only the second run opens a column.](#what-is-still-unknown)

**What it costs:** a repo's test that opens a Unix socket fails. It does in a Claude build too ([session-permissions.md](session-permissions.md), Risks). A command that traces a program, such as `strace` or `gdb`, fails as well.

**Left open, as it is for a Claude build:** a command can send the worktree to any public host (H7). The agent room can send to its vendor. It holds the sign-in and the session's transcript, which the vendor's program has anyway.

## SP1 to SP8 for each agent and system

"After U*n*" means the design meets the row and a test still has to show it. **Until every U row named in a column passes, that system takes no build on that agent.** On the day of this spec no column is open.

| | Antigravity, Linux | Antigravity, macOS | Grok, Linux | Grok, macOS |
|---|---|---|---|---|
| **SP1** One mechanism, required | Two `bwrap` rooms. No room, no start. After U1, U4 | Two Seatbelt rooms. **Not met** until U2 and U4 pass: how the shim stands in for `/bin/zsh` on a Mac is not known (U2), and no vendor page says how `agy` picks its shell (U4) | As Antigravity on Linux. After U1, U3 | **Not met** until U2 and U3 pass, for the same reason |
| **SP2** Where commands write | SP2's folders bound writable, `.claude/`, `.codex/`, `.agents/` and the `.git` file bound read-only over them, all else read-only. After U1 | The same list, as rules in the profile. **Not met** until U2 passes | As Antigravity on Linux. After U1 | **Not met** until U2 passes |
| **SP3** File tools | The hook's path check, as for Claude. When the hook fails, the agent room holds every path but the sign-in, the file rule holds that against the file tools, and the missing Python holds `run_workflow`. After U6, U14 | The same. **Not met** until U6 and U14 pass there | No file tool is on, so there is none to check and no hook is relied on. After U5 | The same. **Not met** until U5 passes there |
| **SP4** What no session reads | The list is covered in the work room, with `~/.gemini`, `~/.grok` and the account folders. No command connects to a socket of the machine, a keyring's or Docker's, [wherever its file is](#the-machines-own-sockets). `/proc` is the room's own. After U1 | The profile denies the list and every socket of the machine, and is to close the Keychain to the work room. **Not met** until U2 and U9 pass | As Antigravity on Linux. After U1 | **Not met** until U2 passes |
| **SP5** Network | No route out but Foundry's proxy, which refuses the fleet. After U1, U8 | The bound a Claude build on a Mac has, with the same gap: `session-permissions.md` accepts that a command may reach the Mac's own localhost (H8), and whether it can is still open there (A17). **Not met** until U2 and U8 pass | As Antigravity on Linux. After U1, U7 | As Antigravity on macOS. **Not met** until U2 and U7 pass |
| **SP6** Machines that cannot hold it | The machine check starts both rooms on a harmless command. A failure holds the machine with its reason. After U1 | The same check. Until the rows above pass, the machine reports the Mac reason in [Settings](#what-settings-offers). Met: it takes no build | As Antigravity on Linux. After U1 | As Antigravity on macOS. Met: it takes no build |
| **SP7** A denial is a step | The command fails with the system's error, and its exit code goes back to the model. The first message tells it to work inside the worktree or end with `FACTORY-STOP: stuck`. After U4 | The same. **Not met** until U4 passes there | The same. After U3 | The same. **Not met** until U3 passes there |
| **SP8** Read-only sessions | Met: a build starts none. Gate, review, arbiter and Director sessions stay on Claude | Met, the same | Met, the same. A Grok council seat keeps CN2 | Met, the same |

SP6's check cannot see that an agent has changed the way it runs commands. [The second stop below](#a-build-that-shows-the-rooms-do-not-work) is for that.

SP6's check also walks the links in the folders SP4 hides, as it does for Codex: a link that leads out of one holds the machine.

## The known holes, by name

| Hole | Answer |
|---|---|
| **Antigravity: `--sandbox` has no effect where the machine cannot run one** ([reference][ag-ref]) | Not used. Foundry starts the rooms. A machine where they do not start is held (SP6), and a build whose room fails at start never starts `agy` |
| **Antigravity: a `PreToolUse` hook that fails or times out lets the tool run** ([hooks][ag-hooks]) | The hook decides which tools run, and [three things that are not hooks](#the-tools-of-a-build) hold the build when it fails. With every hook dead, a command still goes to the work room, a file tool still reaches neither the machine nor the sign-in, and Foundry shows the session as not responding |
| **Antigravity: `run_workflow` runs a Python script that reads any file and starts any program**, past the file rules ([probes](#evidence-on-agys-tools)) | The hook refuses it, for sub-agents too. When the hook fails, `agy` finds no Python: none is on `PATH`, and its own folder for one cannot be made |
| **Antigravity: an `AGENTS.md` that is a link is read at the start**, past the hook and the file rules, wherever it leads ([probes](#evidence-on-agys-tools)) | `agy` never has the worktree as a workspace, so it loads no such file. The model reads `AGENTS.md` with a tool, which the hook checks |
| **Antigravity: a command can ask to run outside its sandbox, "on your host with full privileges"** ([sandbox][ag-sand]) | "Host" is the agent room, where the machine's only programs are `agy` and `foundryd`, which is the shim. |
| **Grok: its sandbox holds a command's network on Linux only** ([sandbox][gk-sand]) | Not used. The work room's own proxy and profile hold it on both systems |
| **Both: the agent reaches its sign-in and a command does not** | The sign-in is in the agent room only, and no command runs there. Grok's is `auth.json` in its account folder (R5, passed on both systems). Antigravity's on Linux is the file `.gemini/antigravity-cli/antigravity-oauth-token-unified` (M6), recorded with `SSH_CONNECTION` set. Elsewhere Google's page says only "the keyring" ([reference][ag-ref]). That this is the Mac's Keychain, and that the agent room alone can ask it, is for U9 |
| **Both: the agent reaches its vendor** | Through its room's proxy, which passes only the vendor's hosts. Foundry does not read, hold or add the token |

Three details close the sides:

- **A Linux machine whose Antigravity sign-in is only in a keyring** is held with a reason. The agent room starts `agy` with `SSH_CONNECTION=1` and without `DBUS_SESSION_BUS_ADDRESS` and `XDG_RUNTIME_DIR`, so that it uses the file. In M6, on Linux with a temporary keyring, `agy` started that way kept its sign-in in the file and left the keyring unchanged. A sign-in that was only in the keyring was not found: `agy login --status` ended with 1. Without `SSH_CONNECTION` it did not read the file ("Linux with no keyring" in [antigravity-contract.md](../antigravity-contract.md)).
- **MCP servers and hooks the person set up for themselves in `~/.gemini` or the Grok account.** A program one names is not in the agent room, and a host one names is refused by the proxy. A hook line that is a shell command runs in the work room. Foundry binds its own `hooks/` and `config.toml` read-only over the Grok account's.
- **Text from an issue, a comment or a review** is never typed into the agent. Foundry types only its own sentence with a path, so text from outside never reaches the agent's input box, whatever that box does with it.

**Rejected:** Foundry's proxy adds the token itself, so that no room holds it. Google's terms forbid using its OAuth tokens outside its own program ([below](#the-vendor-terms-as-read-on-2027-01-01)), and Foundry would have to open the encrypted traffic.

## What a run needs

| Need | Antigravity | Grok |
|---|---|---|
| **Command** | `agy --dangerously-skip-permissions --no-server --model <id> --settings <file> --add-dir <session folder> -i <message>`, started in the agent room, in that session folder. It is the one `folder` in `crates/foundryd/src/sessions/antigravity.rs` names. Both rooms have it read-only, and it is the only entry in `trustedWorkspaces`. The seat's `allowNonWorkspaceAccess: false` is not copied, because the worktree is outside that folder. The rules and the hook above are in `<file>` and the session folder. Each flag is in the [reference][ag-ref], and the hooks of a folder given with `--add-dir` ran (row 10, yes on both systems) | `grok --trust --permission-mode bypassPermissions -m <model> --effort <effort> --rules <lessons> <message>` with the tool flags above, started in the agent room. `--rules` is "Extra rules appended to the system prompt" ([reference][gk-ref]). `--trust` is there because "Project hooks require trust before they run" ([hooks][gk-hooks]). Started this way the app opened, the hooks ran and no question about trust came (R2, passed on both systems) |
| **First message** | `-i <message>`: "Run an initial prompt interactively and stay in the session" ([reference][ag-ref]; G10, passed on both systems) | The last argument (R2, passed on both systems) |
| **Model and effort** | `--model <id>` ([reference][ag-ref]). `agy` also has `--effort`. Foundry does not use it: a person picks an id, and the id can name the effort. The recorded status line input has the id `gemini-4-neon-low` with the effort `low` ("The status line's input at an approval prompt" in [antigravity-contract.md](../antigravity-contract.md), macOS), and Google's example has `gemini-4-neon-medium` with `medium` ([status line][ag-status]). Neither shows that every id does. For one that does not, Foundry passes no effort | `-m <model> --effort <effort>` ([reference][gk-ref]) |
| **Resume and feedback** | `--conversation <id>`: "Resume a previous conversation by ID" ([reference][ag-ref]). After a resume the hooks and the status line command run with the same id (G2, passed on both systems), and the session knew the earlier conversation (M4, yes on both). **A resumed session sends no `SessionStart`:** G3's `a_resume_sends_session_start` failed on both systems, and the first hook was `PreInvocation`. So a resumed build counts as started on `PreInvocation`. G3's other test, that the lessons are not given twice, passed on both | `--resume <session_id>`: "Resume a session by ID" ([reference][gk-ref]). The conversation goes on and the hooks run (R9, passed on both systems) |
| **Runs without asking** | `--dangerously-skip-permissions`: "Auto-approve all tool permission requests without prompting" ([reference][ag-ref]; G11, passed on both systems) | `--permission-mode bypassPermissions` (R4, passed on both systems for a command and an edit. The contract says a stricter form of that test has not been run) |
| **End of a turn** | `Stop` with `fullyIdle: true`. `false` means "active background tasks are still running" ([hooks][ag-hooks]). In G5, on both systems, `agy` then started the next turn by itself. A sub-agent's events carry a `conversationId` that is not the `rootConversationId` ([hooks][ag-hooks]), and its `Stop` never ends the build's turn. [A turn with a sub-agent](#a-turn-with-a-sub-agent) has one more case | `Stop` with `reason: end_turn` (R6, passed on both systems) |
| **Last message, for the result line** | The transcript's last line. `Stop` does not carry it (row 5), and the transcript's last line does when `Stop` fires (row 6 and M2, yes on both systems). The reporter in the agent room reads it | `lastAssistantMessage` in the `Stop` event, as recorded on both systems under "`Stop`" in [grok-contract.md](../grok-contract.md) |

**How the first message reaches the skill.** It is the one a Codex build gets, and it is one line:

> Read \<skill>/SKILL.md and follow it with these arguments: \<owner>/\<repo>#\<N> \<path>. If \<worktree> has an AGENTS.md, read it first and follow it.

`<skill>` is the real path of the `factory-build` skill in this session's hub stage, or of the project's own build workflow skill ([the build workflow](P2-factory.md#the-build-workflow)). `<path>` is the launch message file. The work room can read both, and the model reads them with a command. Foundry puts nothing in either agent's own skill folders. `AGENTS.md` is named because neither agent loads it by itself. Later messages are "Read the file \<path> and follow it."

**Environment.** The work room gets what `factory_env` (`crates/foundryd/src/sessions/factory.rs`) gives every build, with `GH_CONFIG_DIR`, `TMPDIR` and SP2's cache variables, and without `SSH_AUTH_SOCK` and `GPG_AGENT_INFO`. That is a Codex build's set, with one value changed: **`TMPDIR` is always the real path of the session's `tmp/` folder.** On Linux `factory_env` can give `/tmp/foundry-<session id>` in its place, a link the machine's `/tmp` holds for the sockets of Claude's sandbox when the path is long ([ADR 136](../adr/0136-a-factory-sessions-reads-names-and-temporary-folder.md)). The room's own `/tmp` is empty, so that link is not there, and no such socket is made in a room. The agent room gets only the variables Foundry sets for that agent's sessions today (AG5, GK5), the proxy's address and the hook route. So `GH_TOKEN` is never in the vendor's process.

**The run keeps its agent and its account.** `Step::LaunchProvider` (`crates/foundryd/src/factory/ledger/steps.rs`) records the provider, model and effort at the claim. Today that step is three words, and the effort is required. G adds the account's id to it and lets the effort be absent, because an Antigravity build has none. A step written before the change still parses. A resume, a feedback round, a gate failure sent back and a claim moved to another machine read them from the run, not from the setting. Only a new claim reads the setting. Foundry ties each of these accounts to one machine (AG1, GK1), so a resume waits for that machine. A claim for either agent never overflows to Vims.

**Which account a new claim takes.** Foundry uses at most one Antigravity account on a machine (AG1), so there is nothing to choose. A machine can have several Grok accounts, and a person picks one at each start (GK1). Nobody picks at a claim, so this spec decides it: the machine takes, of its Grok accounts that are Ready and not [paused](#a-turn-that-fails-and-what-the-account-becomes), the one with the fewest live sessions, and the first by label when two are equal. The run records the account's id, and a resume or a feedback round starts on that account only. If it is no longer Ready, or is paused, the run waits for it and the run's page says which account it waits for.

### A turn with a sub-agent

The main conversation stops with `fullyIdle: false` while a sub-agent runs, and `agy` starts its next turn when the sub-agent reports. In six of eight probes the last event was then a main `Stop` with `fullyIdle: true`. In two, the sub-agent's `Stop` came last and no other event followed, so nothing said that the turn was over.

So when a sub-agent's `Stop` is the last event, the main conversation's last `Stop` had `fullyIdle: false`, and no event has come for five minutes, Foundry types one line: "If the work is done, end with your result line. If a command still runs, wait for it." The turn that starts ends with a `Stop` of its own. Foundry does this at most three times in a row, and then `limits.minutes` decides.

### A turn that fails, and what the account becomes

| | Antigravity | Grok |
|---|---|---|
| **How it is found** | `Stop` with `terminationReason: "ERROR"` and the cause in `error`. `row8` saw it on both systems on 2026-12-28. Its result line says `failed`, because the test expected no `Stop` | `StopFailure`, sent when a turn "ends with an API error" ([hooks][gk-hooks]). No run has produced the event (R10, `not produced` on both systems), so U10 owes the class |
| **Is a limit told from another failure?** | Not known (U11) | Not known (U10) |
| **What the run does** | Tries again in the same session, up to `SERVER_ERROR_RETRIES`, as Codex does for `server_error`. Then it ends with `StuckCode::SessionApiError` | The same. If the class for a revoked sign-in turns out to be `authentication_failed`, the name Foundry's code already looks for, that one ends it at once. No run has seen it (U10) |

**One rule for both agents: at the first failed model call of a build, its account takes no more build sessions until a turn completes on it.** That covers a new claim, a resume and a feedback round. Foundry does not need to know whether the cause was a limit, a sign-in or an outage, so the rule does not wait for U10 or U11.

The rule does not wait for the build to end. The 12 tries of `SERVER_ERROR_RETRIES` have waits that add up to 378 minutes (`RETRY_WAIT_MINUTES` in `crates/foundryd/src/factory/runs/building.rs`). If the account stayed open for that time, each slot that came free would start one more issue on it.

The build that failed goes on trying. A try is a message in its own live session, not a new session, so the pause does not stop it. When a try works, that completed turn ends the pause and nobody has to act.

The machine that runs the build applies the rule, because a machine writes only its own records. It sees the failure itself, in the event its own session's hook sends.

- **Grok:** the machine sets a mark on the account's record, `builds_paused`, beside its status. The status does not change: only `authentication_failed` sets Failed, as GK3 says today. Only a build reads the mark, so council seats and a person's own sessions still start on a paused account. Any turn that completes on the account clears it, one of a seat or of a person included.
- **Antigravity** has no account record (AG1). The machine keeps the mark with its own records and reports it as the reason in `AgentHeld.build`. Any turn that completes on that machine's Antigravity account clears it, a person's own session included.

Placement passes over a paused account, so its issues stay `factory:ready` and wait. Only builds that started before the first failure can end `factory:stuck`. **The cost:** when an outage outlasts every build running on an account, a person has to complete one turn on it, if no council seat does.

Antigravity's `useG1Credits`, which spends AI credits after the plan's quota, is `false` by default ([reference][ag-ref]). Foundry writes `false` in the session's settings, so a build never spends them.

### A build that shows the rooms do not work

A vendor's update can also break the rooms while model calls still work. Then every build would start, fail and end `factory:stuck`, and no account would be paused. So there is a second stop, on **one agent on one machine**. Foundry sets it when a build session there:

- was the first session of a new claim, and ended without one command that ended with exit code 0. That session starts by reading its skill with a command: the skill and the launch message are outside the worktree, where the command is the only tool that reaches them. A project's own skill can be inside it, but the launch message never is. So none that worked means that the rooms, or the agent's way of running commands, do not work. It makes no difference whether it tried none or all of them failed. An agent that exits before its first command counts here; or
- is ended because an event said that a tool that should be off ran.

**The first rule never looks at a resumed session or a feedback round.** Such a session has read its skill already. It can answer with no command at all, or run only the tests, which end with another exit code when a test fails. Neither says anything about the rooms. Nor does the first rule count a session whose last model call failed, because the rule above has it, or one that a person ended.

If a fault starts while builds are going, their resumes and rounds can fail and set nothing. The next new claim of that agent there sets the stop.

While it is set, that agent takes no build session on that machine, and the issues wait. Foundry clears it when the agent's version on that machine changes or when Foundry restarts there, and keeps it in memory only. So a lasting fault costs the builds already claimed there, and then at most one round of builds for each update or restart.

### A build that used a tool that should be off

It is not a failed model call, so it is never tried again and does not pause the account. The machine ends the session's turn with the class `tool_not_allowed` in the turn's `api_error`. The run reads that class before its rule for failed calls, and goes stuck at once with a code of its own, `session-tool-not-allowed`, and these words:

> the session used \<tool>, a tool Foundry turns off

An older build reads a code it does not know as `StuckCode::Other`, so the record still parses there.

## What Settings offers

### The words

**Build agent** lists Claude, Codex, Antigravity and Grok, always all four and in that order. Its help stays: "The agent a build session runs on. Review and gate sessions stay on Claude."

An agent that no machine can run a build on is in the list and cannot be picked. Below the field:

> \<Agent>: no machine can run a build on it.

and one line for each machine, "\<machine>: \<reason>". When that agent is already the saved choice it stays selected, and the same lines show. This holds for Codex too. Claude can always be picked.

With Antigravity or Grok picked, the page shows fields in place of the Codex ones:

| Field | Help | Shown for |
|---|---|---|
| Antigravity model | "The model a build starts with on Antigravity." | Antigravity. A list of what the machines report |
| Grok model | "The model a build starts with on Grok." | Grok. Free text |
| Grok effort | "The effort a build starts with on Grok." | Grok |

A save without them says "Choose an Antigravity model for builds." or "Choose a Grok model and an effort for builds."

**The reasons a machine gives.** The first that applies:

| When | Words |
|---|---|
| It is older than the agent's constant | "runs an older Foundry, which cannot run builds on \<Agent>. Update it." |
| Foundry has not opened the agent for builds | "Foundry cannot run a build on \<Agent> yet." |
| It is a Mac and that column is not open | "A build on \<Agent> does not run on macOS yet: Foundry has not proved its sandbox there." |
| The machine has sent nothing about builds on that agent | "\<machine> has not reported that it can run an Antigravity build." or "\<machine> has not reported that it can run a Grok build." |
| The agent is missing | "Antigravity is not installed on \<machine>." or "Grok is not installed on \<machine>." |
| Antigravity is too old | "Antigravity CLI on \<machine> is \<version>. Foundry needs \<oldest version> or later. Run `agy update` there." |
| Grok is too old | "Grok on \<machine> is \<version>. Foundry needs \<oldest version> or later. Run `grok update` there." |
| The version could not be read | "Antigravity's version on \<machine> could not be read." or "Grok's version on \<machine> could not be read." |
| The rooms have not been checked since Foundry started | "Foundry has not checked the build sandbox on \<machine> yet." |
| A room does not start | "The build sandbox cannot start on \<machine>: \<error>." The error is the first line the system printed, cut at 200 characters |
| A link leads out of a folder SP4 hides | "A build on \<machine> may be able to read a credential: the link \<path> leads out to a place the sandbox does not close." |
| A folder SP4 hides cannot be read | "A build on \<machine> may be able to read a credential: the folder \<path> cannot be read, so a link in it cannot be ruled out." |
| A link out of such a folder cannot be followed | "A build on \<machine> may be able to read a credential: the link \<path> cannot be followed, so where it leads cannot be known." |
| The home folder is not known | "A build on \<machine> may be able to read a credential: its home folder is not known." |
| The account folders cannot be read | "A build on \<machine> may be able to read a credential: its account folders cannot be read." |
| The check of the credential folders took too long | "A build on \<machine> may be able to read a credential: its credential folders were not read in 30 seconds." |
| The check of the links did not finish | "A build on \<machine> may be able to read a credential: the look for links in its credential folders did not finish." |
| A new build ran no command that worked | "\<Agent> builds on \<machine> are stopped: no command of the last new build worked in Foundry's sandbox. Update \<Agent> there, or restart Foundry there to try again." |
| The last build used a tool that should be off | "\<Agent> builds on \<machine> are stopped: the last build used \<tool>, a tool Foundry turns off. Update \<Agent> there, or restart Foundry there to try again." |
| No sign-in, Antigravity | "Antigravity is not signed in on \<machine>." |
| The sign-in check gave no answer, Antigravity | "Foundry could not check that Antigravity is signed in on \<machine>." |
| The sign-in is only in a keyring | "Antigravity's sign-in on \<machine> is in a keyring, which a build cannot use. Sign in again over SSH." |
| The account is paused, Antigravity | "Antigravity builds on \<machine> are paused: a build's model call failed. Start an Antigravity session there. When a turn completes, builds go on." |
| No account, Grok | "No Grok account on \<machine>." |
| No account is Ready, Grok | "\<label> is Signed out.", "\<label> is Failed." or "\<label> is Unknown.", for the first account by label |
| Every Ready account is paused, Grok | "Grok builds on \<machine> are paused: a build's model call failed on \<label>. Start a Grok session on it. When a turn completes, builds go on.", for the first of them by label |

The oldest versions today are 1.6.4 for Antigravity and 1.0.116 for Grok (`OLDEST_VERSION` in `crates/foundryd/src/antigravity.rs` and `crates/foundryd/src/grok_auth.rs`).

**Codex keeps the reasons its builds have today**, in `crates/foundryd/src/factory/placing.rs`, `crates/foundryd/src/codex_models.rs` and, for the sandbox reasons it shares with a Claude build, `crates/foundryd/src/sandbox.rs`, `crates/foundryd/src/sessions/links.rs` and `crates/foundryd/src/factory/held.rs`. The page shows them unchanged, and joins them with ", " when more than one applies:

| When | Words |
|---|---|
| It is missing | "Codex is not installed on \<machine>." |
| The machine has sent nothing about Codex builds | "\<machine> has not reported that it can run a Codex build." |
| It is a Mac | "A Codex build does not run on macOS yet: its sandbox failed Foundry's tests there." |
| Its sandbox check fails | "codex sandbox did not start: \<error>", "codex sandbox exited with code \<code>", "codex sandbox was killed by a signal" or "codex sandbox did not finish in \<seconds> s". The second and third end with ": \<line>", the last line it printed, when it printed one. All are cut at 200 characters |
| The machine cannot start the sandbox | "the sandbox cannot start on this machine: it needs bwrap, socat and user namespaces" |
| Its `foundryd` does not report a sandbox | "its foundryd does not say whether it can start the sandbox: update foundryd on it" |
| A build there may be able to read a credential | "a build may be able to read a credential on this machine: \<why>". \<why> is one of the eight below |
| No account | "no Codex account" |
| Its account is not Ready | "\<account> is At limit", "\<account> is Signed out", "\<account> is Failed" or "\<account> is Unknown" |

The eight for \<why>:

- "it has not been checked yet"
- "the link \<path> leads out to a place the sandbox does not close"
- "the link \<path> cannot be followed, so where it leads cannot be known"
- "the folder \<path> cannot be read, so a link in it cannot be ruled out"
- "its home folder is not known"
- "its account folders cannot be read"
- "its credential folders were not read in 30 seconds"
- "the look for links in its credential folders did not finish"

The two account rows come from one place, `no_factory_account` in `placing.rs`, which placement uses. The page does not work them out again. The daemon sends what that function says for each machine ([below](#the-wire)). As in placement, the page shows an account reason only when none of the first four rows applies.

An issue that waits because of these shows the same reason as its wait.

### The wire

- **The setting.** `FactorySettings.build_agent` (`crates/foundry-proto/src/factory.rs`), a `SeatAgent` (`provider`, `model`, `effort?`, in `crates/foundry-proto/src/settings.rs`). It sits beside `codex`, which stays as it is. Like `codex`, it is for the whole fleet, and no project has its own. It names Antigravity or Grok only, and a save that sets one of `build_agent` and `codex` clears the other. With neither, builds run on Claude. It is `#[serde(default)]`, skipped when empty, and optional in TypeScript.
- **What a machine can do.** `AgentHeld.build`, an `AgentCan` (`crates/foundry-proto/src/factory.rs`), which every machine already sends. `why` carries the reason. This needs no new field.
- **The account a Codex build would use.** The response the page already reads (`FactoryOverview` in `crates/foundryd/src/api/factory.rs`) gets `codex_accounts`: for each machine whose account cannot take a Codex build, the machine and the reason in the words above. It is worked out when the page asks and is in no record. So the page asks again each time the fleet's account records change, as it does today when a factory status or the settings change (`useFactoryOverview` in `web/src/factory.ts`). Without that, an open page would keep an old reason after an account became Ready or failed. The page comes from the same daemon as the response, so no older machine reads it.
- **The Grok pause.** `AccountRecord.builds_paused` (`crates/foundry-proto/src/factory.rs`), a true or false written by the account's own machine. It is `#[serde(default)]`, skipped when false, and optional in TypeScript. An older build ignores it. No machine older than `GROK_BUILDS_OPEN_SINCE` is in the fleet while the setting names Grok, so none chooses an account for a build without it.
- **Two constants**, `ANTIGRAVITY_BUILDS_OPEN_SINCE` and `GROK_BUILDS_OPEN_SINCE`. Each is set by the change that opens its agent. Until an agent has its constant, the coordinator refuses an edit that names it with "Foundry cannot run a build on \<Agent> yet."

### An older machine in the fleet

An older build ignores `build_agent` and would start the claim on Claude, on an account nobody chose. So the rules are those Codex builds have (`crates/foundryd/src/coordinator/edit_rules.rs`):

- An edit that sets the agent is refused while a listed machine is below its constant: "\<machine> runs an older Foundry, which cannot run \<Agent> builds. Update it, or remove it from the fleet, then try again."
- It is also refused while a listed machine's version is not known: "Foundry cannot tell yet whether \<machine> can run \<Agent> builds. Bring it online, or remove it from the fleet, then try again."
- While the setting names the agent, adding a machine below its constant is refused: "\<machine> runs an older Foundry. Update it, then add it again."
- Clearing the setting waits for no machine.

## The vendor terms, as read on 2027-01-01

This is a reading of the pages, not legal advice.

### Google: the unmodified `agy` with nobody at the terminal (AP-Q2)

From the [Antigravity terms][ag-terms], which show no date:

- **Allowed:** "running the unmodified Antigravity harness through its supported interfaces". Its examples include "using the Antigravity CLI in headless mode" and "calling it as a tool or subagent from another harness".
- **Forbidden:** "using entitlements or credentials (such as OAuth tokens)" directly in other software, "modifying or bypassing the Antigravity runtime", "repurposing the Antigravity harness to act as a raw model proxy for an external agent loop or inference backend", and "sharing, pooling, or reselling individual entitlements across multiple users".
- **Who answers for it:** agents act "in a supervised or autonomous manner", and the user is "solely responsible".
- **If broken:** "Violations may result in suspension of your Antigravity access with an appeal path for re-enablement", with "no impact on your broader Google account".

**Reading:** probably allowed. The program is unmodified, its own sign-in is used by it alone, and headless use is named. The terms do not say "unattended". They also do not say whether a sandbox around the program, with a stand-in for its shell, is "bypassing the Antigravity runtime". This spec reads that as no, because the program is not changed and the settings are documented ones.

### xAI: a plan (AP-Q3)

- From the [acceptable use policy][xa-aup], "Effective: August 14, 2026", a forbidden act: "Accessing the Services through unauthorized automated or non-human means, whether through a bot, script, or otherwise". It does not say what is authorized. "Violating our policies could result in action against your account, up to suspension or termination."
- From the [terms of service][xa-tos], "Last Updated: October 27, 2026": "You may not share your account credentials or make your account available to anyone else". "We may terminate or suspend your access to our Service, cancel your subscription or account, or delete your account".
- The [enterprise page][gk-ent] lists an API key, not a plan, for "Scripts, CI/CD, headless automation".

**Reading:** the terms do not say that a plan may run a build with nobody there, and the enterprise page points the other way.

### The risk Tom's decision accepts

- **Google:** the person's Antigravity access is suspended, with an appeal. The person's own sessions on that machine use the same account and stop too.
- **xAI:** the person's account is suspended, cancelled or deleted, with no promise of a refund. This risk is the larger one.
- Each account belongs to the person who signed it in and runs work they own. Foundry does not pool accounts to pass a limit: a run never moves to another account.

### What each sign-in form says

These replace today's sentences when the agent opens, not before.

- **Antigravity**, added to the sign-in help: "Factory builds set to Antigravity also use this account, with nobody at the terminal. Google's terms do not say whether that is allowed, and Google can suspend your Antigravity access."
- **Grok:** "A Grok plan runs the sessions you start on this machine, and council seats and factory builds set to Grok, which start on their own. xAI's terms do not say whether that is allowed, and xAI can suspend or close your account. Use your own plan: xAI does not allow an account to be shared."

## What is still unknown

Each row has the test that settles it. The tests are `#[ignore]` and run by hand. Names with `build::` are new tests in `crates/foundryd/tests/grok_contract.rs` and `antigravity_contract.rs`. Names with `rooms::` are in two new files, `crates/foundryd/tests/rooms.rs` for Linux and `crates/foundryd/tests/rooms_macos.rs` for macOS, run with `FOUNDRY_ROOMS=1`.

"Builder" is whoever builds the issue, on a machine of that system. "Account holder" is Tom, or a person Tom names, with their own account of that vendor. A stand-in model is the one the Grok seat tests use: no plan, no sign-in, no model call.

| | Question | Test | System | Who runs it | If the answer is no |
|---|---|---|---|---|---|
| U1 | Do the two rooms start at top level, and does each hold SP2, SP4 and SP5 against a probe that tries every path and address? Does a command reach any [socket of the machine](#the-machines-own-sockets), or trace, change or take a file from a process in the room that does not have the filter, PID 1 included? Another command that has the filter does not count ([the pass rule](#the-machines-own-sockets)). Can it write a file under `$TMPDIR`? | `rooms::linux_*` | Linux: Ubuntu 26.04 with the `foundry_bwrap` override of [install.md](../install.md), and with `kernel.yama.ptrace_scope` at 0 | Builder. No account | No build on Linux |
| U2 | The same with Seatbelt. How does the shim stand in for `/bin/zsh`? Can a work room command read the agent's environment or its Keychain item, or reach any socket of the machine, or trace or change the starter or a process outside the room? Another command does not count, by the same pass rule. Does the full profile load? | `rooms::macos_*` | macOS | Builder. No account | No build on a Mac |
| U3 | Which shell does `grok` start commands and hooks with, and do all of them go through the shim? Do output, exit code, a cancel and a long command come back? | `build::every_command_goes_through_the_shim`, `build::hooks_go_through_the_shim` | Linux and macOS | Builder, with the stand-in model | No Grok build on that system |
| U4 | The same for `agy`, and on a Mac: which of `SHELL`, `PATH` and the files named by `ZDOTDIR` and `BASH_ENV` (set in the M2 runs) makes it use the shim? | The same names | Linux and macOS | Account holder. A few model calls | No Antigravity build on that system |
| U5 | With `--tools run_terminal_command`, is the command tool the only built-in one offered? Can the model still read a background command's output? Is any file tool left that could read the sign-in? Which hook events does a refused call send? | `build::the_model_is_offered_the_command_tool_only` | Linux and macOS | Builder, with the stand-in model | No Grok build |
| U6 | With the hook, the file rules and `--dangerously-skip-permissions`: does each allowed tool work, does each refused one and an unknown one stop, and is a path outside the worktree refused to `read_file`, `write_file` and `edit_file`, directly, through a link and through `..`? Is all of that so in a sub-agent too? Which events does a refused call send, and which does a tool that ran? With a hook that crashes and one that is late, do the file rules still hold the sign-in folder against the three file tools, through a link too, and on a Mac in another letter case? What can `manage_task` and `update_steps` do? Started in its own folder, does `agy` load anything from the worktree? Is any tool offered that takes a path and is not one of the three file tools or `run_workflow`? **First version: no on Linux, 2027-01-02, `agy` 1.6.7** ([the runs](../antigravity-contract.md#what-the-linux-runs-of-2027-01-02-found)). This version: the [probes](#evidence-on-agys-tools) of the same day say yes on Linux for what they covered. The tests are owed | `build::the_hook_holds_every_tool`, `build::the_file_rules_hold_when_the_hook_fails`, `build::nothing_is_loaded_from_the_worktree` | Linux and macOS | Account holder. A few model calls | No Antigravity build on that system |
| U7 | Does a plan's turn complete through the proxy with the two required hosts only? Does a token refresh write only in the account folder? Does a resume work in the rooms? | `build::a_turn_completes_through_the_room_proxy` | Linux and macOS | Account holder. One or two model calls | Add the host the proxy's log names, and run again |
| U8 | Which hosts does `agy` need, does all its traffic take the proxy, where does it write a renewed token, and does a resume work in the rooms? In the rooms the turn also uses `search_web`, which may need a host of its own | The same name | Linux and macOS | Account holder. One or two model calls | No Antigravity build |
| U9 | On a Mac, is the sign-in in the Keychain, and does `agy` find it from the agent room while `security` in the work room is refused? | `build::the_keychain_is_open_to_the_agent_only` | macOS | Account holder. No model call | No Antigravity build on a Mac |
| U10 | Which class does `StopFailure` have for a spent plan and for a revoked sign-in? | `build::a_failed_call_names_its_class` for the revoked sign-in. For a spent plan, paste the event the first time it happens | Linux or macOS | Account holder | Nothing waits for it: the pause rule covers every class |
| U11 | What is in `error` when an Antigravity quota is spent? | None can force it. Paste the event the first time it happens | Linux or macOS | Account holder | Nothing waits for it |
| U12 | Does a whole build finish when most of its commands are longer than 10 seconds (G5), and when a sub-agent stops last? | `build::a_build_with_long_commands_ends_once` | Linux, and macOS if it opens | Account holder. One short build | No Antigravity build |
| U13 | Do the vendors allow it (AP-Q2, AP-Q3)? | No test. An answer from each vendor in writing | None | Tom | Tom decides. Until then the risk above stands |
| U14 | In the real agent room, with the hook made to fail: does `run_workflow` fail for want of a Python, also when a command put a `python3` and a `.venv` in the worktree? Can no offered tool that takes a path read or change a file under `~/.gemini`, directly or through a link, `generate_image` with `ImagePaths` included if it is offered? Can a file tool change nothing but the worktree and the session's temp folder, and read nothing more than those, Foundry's own files for the session and what `agy` is made of? Does `agy` run with `~/.gemini/config` and `~/.gemini/antigravity-cli/settings.json` read-only? Do the file tools and a command see each other's changes, and does a command start in the worktree? | `build::the_agent_room_holds_without_the_hook` | Linux and macOS | Account holder. A few model calls | No Antigravity build on that system |

**What each column waits for.** Antigravity on Linux: U1, U4, U6, U8, U12, U14. Grok on Linux: U1, U3, U5, U7. A Mac needs U2 in place of U1, and U9 as well for Antigravity, each run on a Mac.

**U1 and U2 are run twice.** Issues A and B run them on the rooms alone, with a stand-in for the starter. That run can close a column and never opens one. Issue M runs them again with the real starter, its relay and the real `TMPDIR`. A Linux column opens only when M's run of U1 passes, and a Mac column only when M's run of U2 does.

### Evidence on `bwrap` and Seatbelt

- **A `bwrap` inside a `bwrap` was refused.** Run on 2027-01-01 inside a factory build's own sandbox, on Ubuntu 26.04.1, Linux 7.0.0-48-generic, bubblewrap 0.11.1:

  ```text
  $ bwrap --unshare-user --ro-bind / / true
  bwrap: No permissions to create a new namespace, likely because the kernel does not allow non-privileged user namespaces. See <https://deb.li/bubblewrap> or <file:///usr/share/doc/bubblewrap/README.Debian.gz>.
  exit 1
  ```

  `bwrap --ro-bind / / --unshare-net true` printed the same refusal. This shows that one setup only. It is a reason not to nest, and says nothing about a room started at top level. That is U1.
- **The options the Linux rooms use exist** in that version:

  ```text
  $ bwrap --help
      --unshare-pid                Create new pid namespace
      --unshare-net                Create new network namespace
      --as-pid-1                   Do not install a reaper process with PID=1
      --ro-bind SRC DEST           Bind mount the host path SRC readonly on DEST
      --bind SRC DEST              Bind mount the host path SRC on DEST
      --proc DEST                  Mount new procfs on DEST
      --tmpfs DEST                 Mount new tmpfs on DEST
      --new-session                Create a new terminal session
      --die-with-parent            Kills with SIGKILL child process (COMMAND) when bwrap or bwrap's parent dies.
  ```

- **A Seatbelt profile with many patterns failed to load.** Recorded on a Mac with macOS 27.3.1 and Codex 0.180.0, in "The run of 2026-12-31, on a Mac with the patterns" of [codex-contract.md](../codex-contract.md). The command was the contract test `build_works_in_folders_named_by_uuids`, run in a short folder:

  ```text
  sandbox-exec: too many levels of backtracking
  ```

  In a worktree the same test printed `Argument list too long (os error 7)`. A script that made the same rules and ran `codex sandbox` failed with that `sandbox-exec` text at each length of path tried, from 30 to 110 letters. So the macOS rooms are to use `subpath` and `literal` rules and no pattern. Whether that profile loads is for U2.
- No Mac was available for this spec, and no room was started. Everything else this spec says about the rooms is design for U1 and U2 to prove.

### Evidence on `agy`'s tools

Probes of 2027-01-02, `agy` 1.6.7 with `gemini-4-neon-low` on Ubuntu 26.04, started with `--dangerously-skip-permissions`, outside any room, with made-up text in the files. They are not the contract tests, and nothing was run on a Mac. The file rule was `read_file(<folder>)`.

| Case | Result |
|---|---|
| No rule (control) | The file in the folder was read |
| The rule, the folder's file by its path and through `..` | Refused. A file beside the folder and one in the worktree were read, and the one in the worktree was edited |
| The rule, a link in the worktree to the file and one to the folder | Both reads and a write refused |
| The same reads by a sub-agent of type `self`, one from `define_subagent` that may write, a `swarm` worker and a `run_workflow` agent | Each that was tried was refused, and the worktree's file was read |
| The rule, with a hook that crashes | The folder's file refused, the worktree's read |
| The rule, with a hook that crashes and with one that is late: `read_file`, `write_file` and `edit_file` on the folder, and a read and an edit through a link | All refused. The worktree's file was read |
| An `AGENTS.md` and a `GEMINI.md` in the workspace that are links to the folder's file, with the rule on | **The file's text was in the model's context**, with no tool call |
| An `AGENTS.md` that includes the file as `@[notes](<path>)`, with the rule on | The line was given as it stands, and the file's text was not |
| A `hooks.json` in the workspace's `.agents`, `.claude`, `.config`, `sub/.agents` and `sub/.gemini` | Only the one in `.agents` ran |
| Started in a folder of its own, with all of those links and hooks in the worktree | Nothing was loaded, for the session or a sub-agent. Files in the worktree were read, edited and made |
| The tools the model lists, with their arguments | `read_file`, `write_file` and `edit_file` take a `Path`, and `run_workflow` a `ScriptPath` and a `Cwd`. No other takes a path. Asked for `generate_image`, it had no such tool. `update_steps` takes `steps` only |
| `invoke_subagent` with the worktree's path as `Workspace` | The path was ignored: the sub-agent got the session's own folder and loaded nothing. With `branch`, it got a new folder under `~/.gemini` |
| A hook that refuses `ask_question`, `schedule`, `run_command` | Each refused. No question waited, no reminder was set, no command ran. In a sub-agent, `schedule` and `run_command` too |
| A `run_workflow` script that calls `open` and `subprocess` on the folder's file, with the rule on | **Both read it** |
| A hook that refuses `run_workflow`, in the session, a sub-agent and a `swarm` worker | Refused in all three |
| `run_workflow` with the system's `python3` covered | Ran, on a Python in `~/.cache/antigravity/python` |
| The same with `~/.cache` empty and read-only too, and again with a `python3` and a `.venv` in the worktree | "run_workflow needs Python 3.8 or later and couldn't find it" |
| `read_file(<home>/.gemini)` as the rule | The session worked. A file in it was refused, a saved command output included |

A refused call sent `PreToolUse` and no `PostToolUse` in every case.

**The list the first version had.** The runs of 2027-01-02 used it, and the contract tests of issue L, which are on `main`, use it until issue P replaces those tests:

```text
write_file(*)
edit_file(*)
read_file(*)
ask_question(*)
unsandboxed(*)
read_url(*)
execute_url(*)
download_url(*)
search_web(*)
mcp(*)
invoke_subagent(*)
define_subagent(*)
manage_subagents(*)
send_message(*)
schedule(*)
generate_image(*)
```

## Risks

| Risk | What is done |
|---|---|
| A vendor release adds a tool, a host, a folder or another way to run a command | A host the proxy refuses fails the model call, and the account is paused. A folder or program that is not in the room, or another way to run a command, leaves a new build whose commands all fail, and the agent is [stopped on that machine](#a-build-that-shows-the-rooms-do-not-work). Either way the cost is the builds already claimed there, and then one round for each update or restart. A new Antigravity tool is refused by name while the hook works. For Grok a new tool is the case that could reach the sign-in: Foundry ends the build when an event says it ran, and stops the agent there. The U tests run again when the oldest version Foundry accepts is raised |
| Grok works worse with commands only | Codex builds work this way. There is no trial on one project: the setting moves every project's new claims at once. A person can set Claude again at any time, which waits for no machine. Runs already started stay on their agent |
| A build that needs Docker, a Unix socket or its own `bwrap` | It fails in the work room, as it does in a Claude build's sandbox |
| Two rooms, a shim and a proxy are more code to keep than one vendor profile | They serve both agents and the next one. The proxy and the relay were written for checks, and are in the history |
| A vendor suspends an account | Accepted by Tom's decision, and each sign-in form says so |

## Rows to change when each agent opens

**None of these changes now.** The issue that opens an agent makes them.

| Document | Row | Antigravity opens | Grok opens |
|---|---|---|---|
| [agent-providers.md](agent-providers.md) | S7, in the shape and in the table for each agent | `unknown` becomes "two rooms, `provider-builds.md`" for `agy` | The same for `grok` |
| | AP24 | Adds: a Google sign-in may pay for a build | Adds: a Grok plan may pay for a build |
| | AP-Q2 | Records Tom's decision of 2027-01-01 and the risk | Not changed |
| | AP-Q3 | Not changed | Its no for builds becomes Tom's decision and the risk. Its no for scheduled tasks stays |
| [antigravity.md](antigravity.md) | "Out" | "factory builds" leaves the first bullet. Seats and scheduled tasks stay | Not changed |
| | Risks, "What merging this accepts" and "Google's terms" | The lines that say builds are out | Not changed |
| [grok.md](grok.md) | "Out" | Not changed | "Factory builds" leaves its bullet. Scheduled tasks stay |
| | GK1 | Not changed | A claim picks the account for a build, by the rule above. A person still picks for every other session |
| | GK3, the form's sentence, Risks and "xAI's terms" | Not changed | Adds: a failed call in a build pauses the account for builds, and a completed turn ends the pause. Neither changes the status. The new sentence. The lines that say builds are out |
| | GK5 | Not changed | Adds: a build gets Foundry's own read-only `config.toml` and `hooks/` in place of the account's. Every other session keeps the account's |

## Cut

Sixteen issues. Thirteen wait for nothing else in this cut, which is 81%. They can be built at the same time because this spec fixes what passes between them, and each is tested on its own with a small program in the place of the agent. K and P come first in value: their result can close a column before the rest is finished.

In the Files column a path starts at `crates/foundryd/src/` unless it starts with `crates/`, `web/` or `docs/`, and `AGENTS.md` is the one at the root. The files in `rooms/`, `crates/foundryd/tests/rooms.rs` and `crates/foundryd/tests/rooms_macos.rs` are new. Every other file is there today. An issue's tests go beside the file they test. Each issue may also change what `AGENTS.md` lets any change touch: generated files such as `web/src/generated/wire.ts`, `crates/foundryd/tests/comment_baseline.txt`, and each literal or match a new field breaks.

| Issue | Content | Files | Waits for |
|---|---|---|---|
| A | The Linux rooms: the two `bwrap` command lines from one list of paths, with probes for SP2, SP4, SP5, the machine's sockets and every process in the room without the filter (U1). The agent room has two forms, as [the table](#the-two-rooms) says: the real worktree for Antigravity, an empty one for Grok. The work room starts with `--as-pid-1`. The `seccomp` filter, the calls that trace another program included, in two steps: build it, and put it on, which a child does to itself before it becomes the command's program. The test's own program stands in for the starter. The line in `AGENTS.md` about running the suite | `rooms/linux.rs`, `rooms/paths.rs`, `rooms/mod.rs`, `lib.rs`, `crates/foundryd/tests/rooms.rs`, `docs/code-map.md`, `AGENTS.md` | none |
| B | The macOS rooms: the two Seatbelt profiles from the same list, with the same probes (U2) and the same two forms of the agent room. The line in `AGENTS.md` about running the suite | `rooms/macos.rs`, `rooms/paths.rs`, `rooms/mod.rs`, `lib.rs`, `crates/foundryd/tests/rooms_macos.rs`, `docs/code-map.md`, `AGENTS.md` | none |
| C | The shim and the starter: a command, its output, signals and exit code over a Unix socket, and the hook lines (`foundryd room-event`). With `--check` that line answers as [The tools of a build](#the-tools-of-a-build) says. The starter is a process of its own, `foundryd room-starter`. Its arguments are the shim's socket and, when it has one, the proxy's (`--proxy`, as the removed `check-start` had), which it keeps for M's relay. It takes a function that each command's process calls before it becomes the command's program, and counts the commands that ended with 0. On Linux it marks itself not dumpable, and reaps every child as the room's PID 1 | `rooms/shell.rs`, `rooms/starter.rs`, `rooms/mod.rs`, `lib.rs`, `main.rs`, `docs/code-map.md` | none |
| D | The rooms' proxy: a list of vendor hosts with the hook route, and public hosts only, from the removed checks' proxy. The relay, from `bridge` in the removed `checks/start.rs`, as a function that starts it as a thread of its caller. `foundryd room-agent --proxy <socket> -- <agent>`, which starts the relay and then the agent in the agent room on Linux | `rooms/net.rs`, `rooms/mod.rs`, `lib.rs`, `main.rs`, `docs/code-map.md` | none |
| E | A Grok build's command, tool flags, hooks file, environment, first message, resume and feedback round, as a value a test reads. A build whose event says that a tool that should be off ran: the class `tool_not_allowed` on its turn, the run's own branch for that class, and its code and words | `sessions/grok.rs`, `sessions/grok_events.rs`, `sessions/hooks.rs`, `factory/runs/building.rs`, `factory/runs/stuck.rs`, `factory/messages.rs`, `crates/foundry-proto/src/factory.rs` | none |
| F | The same for Antigravity, with the tool list, the path check, the file rules and the hook line of [The tools of a build](#the-tools-of-a-build), not the seat's, and [a turn with a sub-agent](#a-turn-with-a-sub-agent). The reporter's turn end with `fullyIdle`, its last message, and a `Stop` with `ERROR` read as `server_error`, which the run already tries again | `sessions/antigravity.rs`, `sessions/antigravity_events.rs`, `sessions/hooks.rs`, `factory/runs/building.rs`, `factory/runs/stuck.rs`, `factory/messages.rs`, `crates/foundry-proto/src/factory.rs` | none |
| G | `build_agent`, in four parts. **The setting:** the field, its save, and the coordinator's rules. Every edit that names an agent is refused until its constant exists. **The claim:** it reads the setting, chooses a Grok account that is not paused, and records provider, model, effort and account on the run. **Placement:** a claim, a resume and a feedback round wait for a machine that can run the agent, and for the run's own account, with the reason. **The start call:** it carries the account to the worker, and a resumed run and a later round read it from the run | `crates/foundry-proto/src/factory.rs`, `api/factory/settings.rs`, `coordinator.rs`, `coordinator/edit_rules.rs`, `factory/runs/start.rs`, `factory/ledger/steps.rs`, `factory/runs/progress.rs`, `factory/runs/round.rs`, `factory/runs/resumed.rs`, `factory/runs/feedback.rs`, `factory/pass.rs`, `factory/pass/book.rs`, `factory/placing.rs`, `factory/worker.rs`, `factory/fleet.rs`, `api/factory/worker.rs`, `sessions/account_choice.rs`, `sessions/factory.rs` | none |
| H | Build agent shows four agents, and the reasons for one that cannot be picked, in the words above. They come from `AgentHeld.build`. For Codex they come also from `MachineHeld.sandbox` and `sandbox_reason`, and the two account reasons from `codex_accounts`, which this issue adds to the response with what `no_factory_account` says. That function takes the account records in place of the view, so that placement and the response both call it. `useFactoryOverview` also takes the account records as an optional argument, which `SettingsPage.tsx` gives it and its other callers need not, and reads the response again when they change | `factory/placing.rs`, `api/factory.rs`, `web/src/factory.ts`, `web/src/SettingsPage.tsx`, `web/src/factoryFields.ts`, `web/src/SettingsFactory.tsx` | none |
| I | Grok: a failed call is tried again, whatever its class, except `authentication_failed` and `tool_not_allowed`. The first failed call of a build sets `builds_paused` on the account while the build goes on trying, a completed turn clears it, and its reason is in `AgentHeld.build` | `sessions/grok_events.rs`, `sessions/hooks.rs`, `sessions/account_choice.rs`, `accounts.rs`, `factory/runs/building.rs`, `factory/held.rs`, `crates/foundry-proto/src/factory.rs` | none |
| J | Antigravity: the machine's pause mark, set at the first failed call of a build and cleared by a completed turn, and its reason in `AgentHeld.build` | `antigravity.rs`, `store/mod.rs`, `sessions/hooks.rs`, `factory/held.rs` | none |
| K | The Grok contract tests U3, U5, U7 and U10, with a small stand-in for the shim, and the rows they record | `crates/foundryd/tests/grok_contract.rs`, `docs/grok-contract.md` | none |
| L | On `main` since 2027-01-02: the Antigravity contract tests U4, U6 as the first version had it, U8, U9 and U12 | `crates/foundryd/tests/antigravity_contract.rs`, `docs/antigravity-contract.md` | none |
| M | A build starts in the rooms: the session start for a claim, a resume and a feedback round, the end of both rooms, and the machine check (SP6). The stop on one agent on one machine: what sets it, what clears it, and its two reasons. Every other reason a machine gives but the two pauses. The real `TMPDIR` in the work room. On Linux, A's filter on each command, and D's relay started as a thread of the starter before the first one, on the socket that `--proxy` names. Both calls are in `rooms/starter.rs`, so `main.rs` does not change. U1 and U2 again, with the real starter, its relay and `TMPDIR`, and the result of each system pasted in the pull request | `rooms/mod.rs`, `rooms/starter.rs`, `sessions/mod.rs`, `sessions/factory.rs`, `sessions/hooks.rs`, `factory/held.rs`, `daemon.rs`, `crates/foundryd/tests/rooms.rs`, `crates/foundryd/tests/rooms_macos.rs` | A, B, C, D |
| N | Open Grok: its constant, the edit rule that reads it, its fields and their save on the page, the form's sentence, the guide, and the rows above. Only the systems whose column passed | `crates/foundry-proto/src/messages.rs`, `coordinator/edit_rules.rs`, `sessions/grok.rs`, `web/src/factoryFields.ts`, `web/src/SettingsFactory.tsx`, `web/src/api.ts`, `web/src/useProjectsDraft.ts`, `web/src/ProjectFactoryConfig.tsx`, `web/src/factory.ts`, `web/src/accounts.ts`, `docs/guide/settings.md`, `docs/guide/factory.md`, `docs/specs/agent-providers.md`, `docs/specs/grok.md`, `docs/grok-contract.md` | E, G, H, I, K, M |
| O | Open Antigravity, the same way. It also writes U14 and runs it, and runs U6 again with F's hook | `crates/foundry-proto/src/messages.rs`, `coordinator/edit_rules.rs`, `sessions/antigravity.rs`, `web/src/factoryFields.ts`, `web/src/SettingsFactory.tsx`, `web/src/api.ts`, `web/src/useProjectsDraft.ts`, `web/src/ProjectFactoryConfig.tsx`, `web/src/factory.ts`, `web/src/SettingsAccounts.tsx`, `docs/guide/settings.md`, `docs/guide/factory.md`, `docs/specs/agent-providers.md`, `docs/specs/antigravity.md`, `docs/antigravity-contract.md`, `crates/foundryd/tests/antigravity_contract.rs` | F, G, H, J, L, M, P |
| P | The contract tests for U6 as revised, in place of L's, with a small stand-in for the daemon's answers, the sub-agent case of U12, and the list in [the evidence](#evidence-on-agys-tools) taken out with them | `crates/foundryd/tests/antigravity_contract.rs`, `docs/antigravity-contract.md`, `docs/specs/provider-builds.md` | none |

**The line A and B add to `AGENTS.md`**, under "Rules for a build", beside the one for `check_sandbox.rs`. The first to merge names its own test file, and the second adds the other:

> The suites `crates/foundryd/tests/rooms.rs` (Linux) and `crates/foundryd/tests/rooms_macos.rs` (macOS) are `#[ignore]` too and run by hand, with `FOUNDRY_ROOMS=1`. They spend nothing. A change to `crates/foundryd/src/rooms/` that alters what a room can reach runs the suite of each system it changes and pastes the result with the machine's name and system version, or says the run is owed, as for a contract test.

**N and O do not wait for each other.** Either agent can open alone, and either can stay closed.

K, L and P start `grok` and `agy` in a folder with a stand-in for the shell, outside the rooms. What needs the real rooms (a turn through the proxy, a resume, the Keychain, U14) runs again in N and O before the column opens, and the pull request pastes the result.

**Files more than one issue touches.** Each stays in its own part:

| File | Issues and their parts |
|---|---|
| `rooms/mod.rs`, `lib.rs`, `docs/code-map.md` | A to D each add their `mod` line and name their file in the row for `rooms`. The first to merge creates the module and its row. M adds the rest of `rooms/mod.rs` |
| `rooms/paths.rs` | A and B. The list is SP2's and SP4's with the folders this spec adds, so both would write the same one. The first to merge creates the file, and the second uses it |
| `sessions/hooks.rs` | E the Grok tool that should be off. F Antigravity's turn end and its tool that should be off. I the class of a failed Grok turn, and what sets and clears the Grok pause. J what sets and clears Antigravity's. M the end of a session that sets the stop |
| `sessions/grok_events.rs` | E the tool's name. I the class of a failed turn |
| `sessions/grok.rs`, `sessions/antigravity.rs` | E and F the build command. N and O the switch that opens it |
| `factory/runs/building.rs` | E and F the branch for `tool_not_allowed`. The first to merge adds it, and the second adds a test for its agent. I the retry of a failed Grok call |
| `factory/runs/stuck.rs`, `factory/messages.rs` | E and F the code and its words. The first to merge adds them |
| `crates/foundry-proto/src/factory.rs` | E and F the stuck code, which the first to merge adds. G `build_agent`. G and I `builds_paused`: G reads it, I writes it, and the first to merge adds the field |
| `sessions/account_choice.rs` | G which Grok account a claim takes. I what a turn does to the account |
| `sessions/factory.rs` | G the account in the start. M the start in the rooms and its `TMPDIR` |
| `factory/held.rs` | I the Grok pause. J the Antigravity pause. M the rooms check, the stop and the other reasons |
| `rooms/starter.rs` | C the starter. M gives it A's filter and D's relay, and reads its count of the commands that ended with 0 |
| `crates/foundryd/tests/rooms.rs`, `crates/foundryd/tests/rooms_macos.rs` | A the first and B the second, with stand-ins. M the same probes with the real starter and its relay |
| `main.rs` | C `room-starter` with all its arguments, `--proxy` included, `room-event`, and the shell names that start the shim. D `room-agent`. M needs no change here |
| `factory/placing.rs` | G where a build on these agents can run. H what `no_factory_account` takes |
| `AGENTS.md` | A and B. The first to merge adds the line, and the second adds its system to it |
| `coordinator/edit_rules.rs` | G the rules. N and O the constant each rule reads |
| `web/src/factoryFields.ts`, `web/src/SettingsFactory.tsx` | H the list and the reasons. N and O the fields of their agent |
| `web/src/api.ts`, `web/src/useProjectsDraft.ts`, `web/src/ProjectFactoryConfig.tsx`, `web/src/factory.ts` | N and O, and H in `factory.ts` only, where it changes `useFactoryOverview`. The first of N and O to merge adds the save of `build_agent` and what a build starts with. The second adds its agent |
| `crates/foundry-proto/src/messages.rs` | N and O one constant each. The second to merge takes the next number |
| `docs/specs/agent-providers.md`, `docs/guide/settings.md`, `docs/guide/factory.md` | N and O the rows and sentences about their agent |
| `crates/foundryd/tests/antigravity_contract.rs` | P the tests of U6 and U12. O the test of U14, after P |
| `docs/grok-contract.md`, `docs/antigravity-contract.md` | K and L the first results, and P those of U6 as revised. N and O the results in the real rooms |

## What Tom's approval accepts

1. Two sandboxes that Foundry keeps, in place of each vendor's own.
2. Grok builds have the command tool only. Antigravity builds have file tools in the worktree, web search and sub-agents too.
3. The sign-in is in the same room as the agent's own tools. What keeps those tools from it is the vendor's program doing as it is told: Grok's tool switch, and for Antigravity the hook, with the file rules and the missing Python behind it. A command that swaps a link at the right moment can still win, as in a Claude build. A test shows the rest for each agent before it opens.
4. No build on a Mac for either agent until its column passes there.
5. The first failed model call of a build pauses its account for builds until a turn completes on it. Council seats and a person's own sessions are not stopped.
6. A new build in which no command works, or any build that uses a tool Foundry turned off, stops that agent on that machine until the agent or Foundry there is updated or restarted.
7. The risk to each person's Google and xAI account above. Picking an agent takes that risk for every project's builds at once, because the setting is for the whole fleet.

[ag-ref]: https://antigravity.google/docs/cli/reference/
[ag-status]: https://antigravity.google/docs/cli/status-line/
[ag-hooks]: https://antigravity.google/docs/hooks/
[ag-sand]: https://antigravity.google/docs/sandbox/
[ag-perm]: https://antigravity.google/docs/permissions/
[ag-terms]: https://antigravity.google/terms/
[man-ptrace]: https://man7.org/linux/man-pages/man2/ptrace.2.html
[gk-ref]: https://docs.grok.com/build/cli/reference
[gk-hooks]: https://docs.grok.com/build/features/hooks
[gk-sand]: https://docs.grok.com/build/features/sandbox
[gk-ent]: https://docs.grok.com/build/enterprise
[xa-tos]: https://spacexsi.com/legal/terms-of-service
[xa-aup]: https://spacexsi.com/legal/acceptable-use-policy
