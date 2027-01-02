# P1: Core

Product: Foundry, a dark software factory that also runs manual sessions.

Status: See [docs/specs/README.md](README.md) for build status. To install it, see [install.md](../install.md).

## Why

Three factories came before this one. Rust softfac drove a separate T3 Code server over an undocumented socket. t3fac moved the factory inside a fork of T3 Code. factory-on-paradev drives Paradev through its CLI. Each one depends on a host app it does not control, and each has stopped building because the host's state changed underneath it. On 2026-11-17 the runner skipped a whole repo for three hours because a project had been detached inside Paradev.

Foundry owns the agent session itself. There is no host app. It replaces Paradev and T3 Code.

## The whole product, in five pieces

| Piece | What it adds | When it is done |
|---|---|---|
| P1 Core (this spec) | The daemon on every machine, workspaces, terminals, agent sessions, load, placement, sync, a moving coordinator, a minimal UI | Manual sessions run on any machine and Paradev is no longer needed for them |
| P2 Factory ([spec](P2-factory.md)) | GitHub logins per machine and project, the label state machine, claims, dependencies, the gate, feedback, project leases, the ledger, attention items: the Paradev runner's behaviour, ported | The current runner is turned off |
| P2b Review and merge | The review loop to 5 out of 5, the merge setting and the merge queue | |
| P3 Full UI | The Paradev-like layout, diffs, the PR view, run history, a scoreboard, the Tauri wrapper | The browser tab is no longer the main way in |
| P4 Later | A phone app, sandboxed runs on rented machines, Linear, machines started on demand, a preview per PR | |

Each piece gets its own spec and plan. This spec covers P1 only. "Decisions already made for later pieces" at the end records what the brainstorm settled for P2, so it is not lost.

## Goal

One Rust binary, `foundryd`, runs on every machine and the machines find each other over Tailscale. From a browser on any of them Tom can create a workspace on a machine he picks, or let Foundry pick one by load, and work in a terminal running Claude Code or Codex, with a Claude session going through the model gateway when the machine has one. Every machine, workspace and session shows its state at all times.

Exit criterion: for one week Tom runs his manual agent sessions in Foundry on at least two machines and does not open Paradev for them.

## Scope

In:

- `foundryd` as a background service on macOS and Linux.
- Machines joining each other over Tailscale.
- Projects as a repo URL and a name.
- Workspaces: a git worktree and branch on one machine, with setup commands.
- Terminals: PTYs that outlive the UI and the daemon.
- Agent sessions: Claude Code or Codex in a terminal. A Claude session has the gateway address and key set when the machine has a gateway, and runs on the account its start chose otherwise ([ai-accounts.md](ai-accounts.md), A6). A council seat that names an account runs on that account and not through the gateway ([council.md](council.md), CN2). A Codex session always runs on the account its start chose ([agent-providers.md](agent-providers.md), AP23).
- Session state from the hooks of the session's own agent, Claude Code or Codex.
- Load, memory, disk and session counts per machine, with limits.
- Placement by headroom, with a visible wait queue.
- Sync of every machine's records to every other machine.
- A coordinator role that moves by a priority order.
- An attention list.
- A minimal web UI: a sidebar of machines and workspaces, and the terminal.
- Updates from a tag, installed from the UI, with rollback.

Out, and where it goes:

- GitHub logins, issues, labels, gates, leases, the ledger: P2. Reviews and merging: P2b.
- Diffs, the PR view, run history, the desktop wrapper: P3.
- File editing in the app: never. Code changes go through a terminal.
- Automations, tasks, pages: never.
- Containers or VMs per run, machines started on demand, moving a live session between machines: P4.
- Logins per user. Access is anyone on the tailnet until a second person needs the app.

## Decisions

| # | Question | Decision |
|---|---|---|
| D1 | Language | Rust, built with Cargo. One binary per machine, no runtime to install |
| D2 | Form of the app | A web UI served by the daemon. A thin desktop wrapper comes in P3 |
| D3 | UI libraries | React, Tailwind, Radix, TanStack Query and Router, xterm.js with its serialize add-on. Chosen to match what Paradev ships |
| D4 | Daemon to UI | One WebSocket carrying JSON events and terminal bytes. No tRPC, because that needs a TypeScript server |
| D5 | How a session is hosted | A real terminal running interactive Claude Code or Codex. No headless mode. A session Tom cannot open and look at does not exist |
| D6 | Session state | From the hooks of the session's own agent, Claude Code or Codex, calling the local daemon, never from reading the screen |
| D7 | Topology | Every machine is a worker. One is the acting coordinator. The role moves by a priority order when the coordinator disappears |
| D8 | Who owns a record | The machine a workspace, terminal or session lives on. No two machines write the same record |
| D9 | Models | A machine with a gateway runs every Claude session through it (`ANTHROPIC_BASE_URL` is set on the session, and its key comes from the daemon through `apiKeyHelper`, see [scoped-session-credentials.md](scoped-session-credentials.md); a machine in `static` key mode sets `ANTHROPIC_AUTH_TOKEN` instead), as the `ccp` alias does. A Codex session never uses the gateway ([agent-providers.md](agent-providers.md), AP23). A machine without one runs Claude Code or Codex on the account chosen at start (see [ai-accounts.md](ai-accounts.md)). See [optional-gateway.md](optional-gateway.md) |
| D10 | Local data | SQLite on each machine |
| D11 | Network | Tailscale only. The daemon never listens on a public interface |

## Architecture

```
   browser ──────────────► any machine's foundryd (serves the UI)
                                   │
        ┌──────────────────────────┼──────────────────────────┐
        ▼                          ▼                          ▼
   foundryd                   foundryd                   foundryd
   this Mac                   trilogy-mac                a VPS
   worker                     worker + acting            worker
                              coordinator
        │                          │                          │
   holder ─ PTY ─ claude      holder ─ PTY ─ codex       holder ─ PTY ─ shell
        └────────── every machine syncs its records to every other ─────────┘
                                   │
                          model gateway :8317
```

Units, each with one job:

| Unit | Job | Depends on |
|---|---|---|
| `holder` | Owns one PTY and its child process. Keeps a scrollback buffer. Speaks a small protocol on a Unix socket | Nothing but the OS |
| `terminals` | Starts holders, reattaches to them after a restart, relays bytes | `holder` |
| `sessions` | Starts Claude Code or Codex in a terminal, receives hook calls, keeps each session's state | `terminals` |
| `workspaces` | Bare clones, worktrees, branches, setup commands, archiving | git, `terminals` |
| `machine` | Reads load, memory, disk. Applies the machine's limits | The OS |
| `placement` | Picks a machine for a workspace, or queues it with a reason | `machine` records from sync |
| `sync` | Sends this machine's records to peers, accepts theirs | The store |
| `coordinator` | Decides which machine holds the role. Owns shared settings | `sync` |
| `store` | SQLite, one database per machine | |
| `api` | The WebSocket and HTTP the UI talks to | All of the above |
| `attention` | The list of things a person should look at | All of the above |
| `web` | The UI | `api` |

### Terminals

- Each terminal is a PTY owned by a `holder` process. `foundryd` starts the holder detached, so the terminal survives the UI closing and the daemon restarting for an update.
- The holder keeps the last 10,000 lines of scrollback and the current screen.
- A holder whose socket is gone, or names a different file than the one it bound, ends its terminal as a `Close` does and exits, because nothing can reach it again ([ADR 104](../adr/0104-a-holder-ends-its-terminal-when-its-socket-is-gone.md)).
- After a restart `foundryd` finds its holders by their sockets in the data directory and reattaches.
- A UI that opens a terminal first gets the saved screen and scrollback, then live bytes. A terminal pane says its size, and the owning machine sends the screen and scrollback as they stand at that size, not every byte that drew them, so switching to a session on another machine takes under a second. A pane wider than 500 columns or taller than 300 rows gets every kept byte, and so does a reply sent from the board, which says no size.
- Terminal bytes are not synced between machines. They stream from the owning machine, relayed through the machine the browser is connected to.
- When the child exits, the holder keeps the exit code and the final screen until the terminal is closed in the UI.

### Sessions

- A session is a terminal whose child is `claude` or `codex`, started in the workspace's worktree. A Claude session has the gateway variables set when the machine has a gateway, unless it is a council seat that names an account ([council.md](council.md), CN2).
- `foundryd` passes Claude Code a settings file that registers hooks, and Codex a profile that does ([agent-providers.md](agent-providers.md)). Each hook calls the local daemon with the session's id.
- States a session can show:

| State | Meaning | Set by |
|---|---|---|
| starting | The process has been launched and has not reported yet | Launch |
| working | The agent is running a turn, or its turn ended while a background agent it began is still at work | A prompt was submitted or a tool is running, or a stop hook whose `background_tasks` lists a `subagent` or `workflow` that is `running` or `pending`, unless the turn's last line is a factory result line (`FACTORY-DONE` or `FACTORY-STOP`) |
| waiting for you | The agent needs a permission answer or other input | The notification hook, while the session is starting, working or stuck. Claude Code's idle notice (`notification_type` `idle_prompt`, or the message "Claude is waiting for your input") asks nothing and changes no state |
| idle | The turn ended, no background agent is at work, and the agent waits for the next prompt | The stop hook, when its `background_tasks` lists no background agent at work or the turn's last line is a factory result line. A shell or monitor left running does not hold the session working |
| finished | The session ended normally, or its end was chosen | The session-end hook, unless its reason is `clear` or `resume` (`/clear` and `/resume` keep the session running), or exit code 0. Also a terminal close or an archive that ends a live session outside the factory, whatever its state, and a close Foundry makes on purpose to end a factory session or a scheduled session past its time limit. The close that ends a factory session because its machine is cut off from the lease holder is not one of these ([ADR 0169](../adr/0169-a-close-or-an-archive-ends-a-persons-session-as-finished.md)) |
| failed | The process died or exited non-zero, and not by a close or an archive the `finished` row names. A factory session that any other close or an archive ends reads failed, and so does one its own machine ends because it is cut off from the lease holder ([P2-factory.md](P2-factory.md), G10) | The holder |
| stuck | Working, with no terminal output and no hook event for 10 minutes | A timer in `sessions` |
| unreachable | The owning machine is offline | `sync` |

- A shell terminal has only running, exited and unreachable.
- The exact hook-to-state mapping is pinned by a contract test against the real Claude Code (see Testing). If a Claude Code update changes the hooks, that test fails and no live session does.

### State is always visible

This is a rule for every piece, not only P1: nothing runs without the UI showing that it runs and what state it is in.

- Every session and terminal shows its state in the sidebar and on its tab.
- Every workspace in the sidebar, folded or unfolded and on any machine, shows under its name its project and where its work stands, read from the machine that owns it: `PR #n merged`, `PR #n closed`, `PR #n · Checks failing`, `PR #n · Changes requested`, `PR #n · Checks running`, `Draft PR #n`, `PR #n · Review required`, `PR #n · Ready to merge`, `Building`, `Pushed`, `Pushed · No PR yet` or `Not pushed` (an open draft reads `Draft PR #n` in place of `PR #n`), its pull request linked to GitHub. A workspace of an offline machine, or one whose owner does not answer, shows its project alone.
- Every machine shows online or offline, load per core, free memory, free disk and its session count.
- A machine that has not been heard from for 15 seconds is offline, and its workspaces and sessions show as unreachable, apart from an ended session with a conversation, which keeps its state and age (`docs/specs/settled-sessions.md`). They are never hidden.
- The gateway's health is on screen, including whether any account is cooling down, read from its management API.
- Anything that needs a person is an item in the attention list, with what happened and what to do.

## Workspaces

### Projects

- A project is a repo URL and a name, stored as a shared setting.
- A project is added and removed in the UI's Projects dialog, opened from the task box. Remove asks once more before it sends.
- A new project cannot take a name another project has, compared trimmed and in any case. The machine serving the dialog checks its own copy, and the acting coordinator checks again as it numbers the add, so in a linked fleet on current builds a machine that has not yet heard of an add cannot make a second project of that name.
- The machine serving the dialog refuses a remove when it knows of a live workspace made from the project, and the acting coordinator refuses it when its store holds one. A workspace create checks that the project is still there as it writes the workspace's record. If the project is gone, the create takes back its worktree and branch and fails.
- A linked fleet on current builds still has one gap. A create on a machine that does not act checks only its own copy. A remove that the acting coordinator numbers before the create's record reaches it, and that reaches the creating machine only after the record is written, still lands. The workspace stays live without its project, and nothing shows it.
- A split fleet holds neither rule. Each side numbers its own edits, so both sides can add a project of one name, and one side can remove a project while the other makes a workspace of it. The heal keeps both projects, or leaves the workspace without its project, and nothing shows it. Neither rule is checked while the acting machine runs a build from before these checks, and a create on such a build does not check its project. The acting coordinator also numbers an add or remove without either check when it comes from a machine on a build from before edits carried an id: nobody waits for that edit's answer, so a refusal would drop it unseen.
- Each machine keeps one bare clone per project and makes worktrees from it.
- A machine clones a project the first time it hosts a workspace for it, or when `POST /api/projects/{id}/download` asks it to, whichever is first. Adding a machine needs no setup per repo.
- Which credential a machine uses to clone and fetch a project: the project's factory logins while its factory is on, else the token this machine stores for the repo's host, else the token this machine holds for the project's `login` ([first-session.md](first-session.md), FS7), else whatever git credentials the machine already has. A token stored for a host serves an `https://` repo URL with no port and no password, on a host other than `github.com`, while the project's factory is off: `gitlab:<login>` on `gitlab.com`, `bitbucket:<account>` on `bitbucket.org` and `service:<hostname>` on any other host. A user name in a `gitlab.com` or `bitbucket.org` URL picks the account of that name, and the first account in name order is used otherwise ([ADR 0214](../adr/0214-a-host-token-is-picked-by-the-projects-url.md)). A token the host refuses fails the fetch and is not tried again with the machine's own credentials ([ADR 0210](../adr/0210-a-project-names-the-github-login-it-was-picked-under.md)); for a token stored for a host, the error ends `Foundry used the stored token <name>.`
- A project may name setup commands, read from the repo's `.dw/config.yml` `provision` key when the file has one. This is the same step the gate uses in P2.

### Creating a workspace

1. Tom picks a project, a base branch, a name, and a machine or "let Foundry choose".
2. The worker makes a worktree on a new branch from the base. A manual create uses refs this machine fetched less than 2 minutes ago, when the base is among them, and fetches first otherwise. A factory create always fetches first. Each machine fetches every project clone in the background once a minute, holding the create lock only while it updates the clone's refs, so a manual create seldom waits on GitHub.
3. It runs the setup commands in a terminal inside the workspace. A failed setup stays visible there and raises an attention item. The workspace is still usable, so the failure can be fixed by hand.
4. The workspace opens with one agent session. Shells and more sessions can be added.

A session can be started with a first prompt (`POST /api/workspaces/{id}/sessions` takes `prompt` beside `model`): the daemon types it into the session's terminal as one paste and Enter once `SessionStart` has come and Claude Code has then turned bracketed paste on, which it does when its input box takes keys (a sign seen only before the hook counts a second after it), so the agent starts on it at once, its newlines stay in one prompt, and its hooks report it as any typed prompt. Like any paste, one over three lines or about 800 characters reaches the agent, its hooks and so its brief inside Claude Code's `<pasted_content>` tags. A prompt that starts with a slash command (`/name` or `/plugin:name`) and is over one line or 500 characters is not pasted whole, a margin below the paste limit, since the command would not load inside those tags: its whole text is written to the 0600 file `<sessions dir>/<id>.prompt.md`, which is removed with the session, and one short line naming the command and that file is typed instead (docs/claude-code-contract.md, "A long skill prompt"). It is never an argument: a process's arguments are readable by every user on the machine, and the prompt may hold a token or a URL with a password, so it gets the same care as the hook token. Until it is typed, any other prompt is held in the daemon's memory only, and so is the line that names such a file; a daemon that restarts in that moment loses what it held, and the session waits at an empty input box. A blank prompt is none; one with a NUL or over 20,000 characters is refused. The new-session dialog offers it as an optional box; a new workspace is made from the task box below, whose task is its first prompt.

Any machine's UI can make a workspace on another machine and act on another machine's workspaces: a create that picks another machine, a session, shell, archive or close on a workspace or terminal another machine owns, and a read of where such a workspace's branch stands, of what it changed, of one commit's diff, or of the steps of a session another machine owns (a `POST` of `/api/workspaces/{id}/pr`, `/changes` or `/commits/{hash}`, or of `/api/sessions/{id}/trail`), is carried to its owner over the keyed peer link, and the owner's answer comes back unchanged.

A create that names a pull request (`POST /api/workspaces` with `pr`, its number) is made by the machine that owns the workspace, here or a named one, which reads the pull request with `gh pr view <pr> --repo <owner>/<repo> --json headRefName,isCrossRepository,state` and opens the workspace on that pull request's own head branch at origin's tip, so it names no `base`; it is refused with 422, naming the pull request as `#<n>` and making nothing, when the project's repository is not on GitHub, when GitHub has no such pull request, when it comes from a fork, or when it is merged or closed (the message says which), with 502 when `gh` is missing, signed out, slow or offline, so the pull request could not be read from GitHub, with 409 when another workspace of the project has that branch checked out, and otherwise, after fetching origin, with 409 naming the newest ten of the commits this machine's branch of that name holds that no remote has, and how many more, so opening it never moves them off a branch, with 422 on the `base` field when it also names a `base`, and with 422 on the `machine` field when it also picks `"choose"` or `"vims"`, since such a create picks this machine or a named one; a create that names no pull request is refused with 422 on the `base` field when it names no `base`.

Branch names are `<name>` as typed, made safe for git. Worktrees live under the data directory at `worktrees/<project>/<branch>`.

### Archiving

- Archiving stops the workspace's terminals, removes the worktree and keeps the branch. The worktree's folder is moved aside, and deleted in the background once the workspace's record is stored as archived. A deletion that fails, of a worktree or of a build cache below, is logged and tried again at each tidy.
- It refuses when the worktree has uncommitted or unpushed work, and says which. Tom can confirm to archive anyway. A folder git no longer lists as a worktree of the project also holds archive up, and archive anyway deletes it with whatever is in it.
- Each machine tidies its own workspaces every 10 minutes, apart from the factory's, which the factory archives itself. A workspace is quiet while each of its running terminals is a session that is idle, not the factory's, and known to be at rest: a shell, a setup, or a session that is starting, working, waiting for an answer, stuck or unreachable makes it busy. A session is at rest from a `Stop` or `StopFailure` whose `background_tasks` lists nothing at work, apart from Claude Code's own ambient work, and whose `session_crons` is empty, until its next turn. One that sends no `background_tasks`, as a failed turn's does not, says nothing, so the session is not at rest. The mark is a file beside the session's others, so a restart still knows it, and a session no such `Stop` was seen from, as one that was idle when this came, keeps its workspace until it takes a turn or ends. Quiet is counted on the sleep-counting clock from the first tidy that finds it quiet, and starts again when it is busy, when any of its terminal or session records changed since the last tidy, as a turn or a shell between two tidies leaves them, or when the daemon restarts. The records are read again just before an archive closes a terminal and before each cache is taken, and a change since the tidy found the workspace quiet keeps it.
  - A workspace quiet for an hour whose pull request is merged, and whose worktree is on the workspace's branch with `HEAD` at that pull request's head commit, is archived as Tom's archive is, unforced: uncommitted or unpushed work and a running factory session refuse it, and the branch is kept. No one is asked, so it is also refused while the worktree holds anything git ignores that is not known to be made again: a build cache as below, `.DS_Store`, or a folder named `node_modules`, `vendor`, `target`, `dist`, `build`, `.next`, `test-results` or `playwright-report`. A `.env`, a local database or a Python virtualenv, tagged or not, therefore keeps its workspace until Tom archives it. A refusal is logged and tried again at the next tidy. A workspace with no session, no running terminal, no open or merged pull request and no factory run is archived after 24 quiet hours under the same refusals; a merged one stays with the hour rule above. `docs/specs/flow-board.md` "Widened auto-archive" sets this out. The owner deletes a settled session's record 7 days after it ended (`docs/specs/settled-sessions.md`), and once that deletes a workspace's last session record, a dirty unshipped workspace can show the tidy's refusal where it showed nothing before.
  - A workspace quiet for 12 hours has its build caches deleted, once per quiet stretch: each folder at the top of its worktree that git ignores and that holds a `CACHEDIR.TAG` with the standard signature, such as Cargo's `target/`. A Python virtualenv, a folder with a `pyvenv.cfg`, is kept though uv tags it, since no build makes it again. A cache is moved out of the worktree whole and then deleted. One that cannot be moved is logged and tried again at the next tidy, and the others still go. Nothing else is touched.
- A workspace on an offline machine shows as unreachable. If its branch was pushed, Tom can open a new workspace from that branch on another machine.
- Archive is offered for any machine's workspaces from the sidebar row, the board card and any of its terminals' actions (menu and jump palette). Before anything is sent it shows what archiving means, and each terminal that stops, marking a turn it cuts short. It also shows, from one read of the workspace's changes and one of its pull request, the commits kept on its branch, the uncommitted files lost with the worktree and the commits not pushed. For another machine's workspace both reads go through its owner, as the Changes sheet's do. Only when that machine is offline does the dialog send no read; it then shows the terminals that stop and relies on the owner's refusal. The daemon carries the archive to the owning machine, which still decides; its refusal lists what it holds and offers to archive anyway.

### Changes

A P3 diff view, built early on a read the daemon already had. `GET /api/workspaces/{id}/changes` lists what a workspace of this machine changed since it left `origin/<base>`: the commits on its branch and each changed file, committed or not, new files included, with its hunks. The read changes nothing in the worktree, never follows a symlink, and hides credentials in URLs. The UI shows it as a sheet opened from the terminal header or the workspace's row, reading again every few seconds while open. The terminal header names the workspace's project, links the factory issue it is built for, and shows its pull request's state. Its diffs are coloured by the file's language, and a line changed rather than added marks the words that changed. A line number in the sheet takes a comment for Claude on that line; the comments are sent together to one of the workspace's idle sessions as a single message, typed into its terminal with Enter, each with its file, line and the line's text. A session that is working or waiting for an answer cannot be sent to. Unsent comments are kept in the open page only. `GET /api/workspaces/{id}/commits/{hash}` reads one of the branch's commits, by the short hash the changes read lists, as the same files and hunks against its first parent; any other hash is not found and never reaches git. The sheet lists the commits oldest first under "All changes", and a commit picked shows only what it changed, read once since a commit never changes; it takes no Viewed tick and no comments, which belong to the work as it stands.

### Pull requests

A P3 PR view, small. `GET /api/workspaces/{id}/pr` says where a workspace of this machine stands past it: whether its branch is on `origin` and how many commits on its `HEAD` no remote branch has (from git, with no fetch), and, once the branch is on `origin`, the newest pull request whose head commit is one of the branch's own commits: number, title, link, open, merged or closed, draft, its checks rolled up (failing, running, passing or none) and its review decision. The read also tells whether the worktree is still on the head commit of the pull request it names, and on the branch. The branch counts as on `origin` only when `origin`'s branch of that name points at `HEAD` or at one of the branch's own commits since its base, so an older branch that once had the same name is never taken for this one, and neither is its pull request. Once the base has merged the branch with a merge commit, its own commits are counted from where the base stood before that merge, so a merged pull request still shows after the base is fetched. The pull request is asked of GitHub with `gh`, signed in as the machine's user; a `gh` that is missing, signed out or offline makes it unknown, never an error, and a branch never pushed is not looked up. Its title and link are hidden as a changes read is. The UI shows it as one line under a board card of this machine and in the changes sheet's header, linked to GitHub, read when the card comes on screen, when one of its terminals changes state, every minute while its checks run, and every half minute while the sheet is open. Nothing shows for a branch that never left the machine and has nothing to push.

### The board

A P3 overview on the same read. With no terminal open, the UI shows every workspace as a card in three lanes by its most urgent terminal: needs you (waiting, stuck or failed), working (working or starting) and quiet. While any terminal needs you, a strip heads every page but the board's Lanes lens, where the Needs you section is the queue Cmd+J goes through; on the board's other lenses and an open terminal alike, the strip says how many need you and the next one's workspace and question. It (and Cmd+J) opens the first in the board's order, then from a terminal the one after, round again after the last, and fills once the open terminal no longer needs you. The attention card beside it leaves out the items about a session (waiting, stuck or failed), which the strip already leads to. A card lists its terminals with their states and what the workspace changed since its base. Under an idle or finished session it shows what Claude said at the end of its turn, three lines until opened; an idle one's opens a reply box, and the reply is typed into its terminal with Enter, so the next turn starts from the board. A card reads the changes only while it is on screen: when it comes on screen, when one of its terminals changes state, and every half minute while an agent in it works. A quiet card is not read on a timer, so a fleet of dozens of workspaces does not keep git running. A workspace whose changes cannot be read from this machine says so. The board can draw its workspaces as a list instead of cards, kept for the browser: one line each, in the same lanes and order, with a glyph per terminal that opens it, the name opening the most urgent one, what that one is doing (its question, its tool, or the first line of what Claude said) and the changes counted, read as a card reads them.

Above the lanes, one line takes the next task, beside the way to jump. Once used it opens into the first run's composer: the task names the workspace (numbered when its branch is taken in the project's repo, not only by an open workspace; a typed name whose branch is taken is refused), Start makes it on this machine, or on another machine picked in the box when the fleet has one, and lands in its session already at work.

That task box is the one way a workspace is made. The sidebar's New task button opens it over any screen, and the jump palette offers what was typed as a new task in it. With no task written, a typed workspace name makes the workspace with its session idle. A task written as a list of two or more items (each line a dash, star, bullet or number, or indented under the item above) offers to split: each item then names its own workspace, numbered as a single task's name is, and is its session's first prompt, with the box's project, base, model and machine. Start makes them one after another, lands in none of them, and leaves in the box, with why, only the items whose workspace was not made. When the box closed before the last item was done (the dialog shut, or the page changed) and an item did not start or the daemon warned, how it went shows instead in the amber card at the top right, until dismissed.

On a phone the board is the home too. A line above the task box says how many workspaces need you (or that nothing does), then how many work and rest. A bar at the bottom switches between board, timeline and machines, marks the board with the count that needs you, and opens the workspaces as a drawer; the drawer's title leads back to the board from a terminal.

### First run

A fleet with no workspaces opens on one question, what Claude should work on, and a box to answer it in, instead of an empty board. The task names the workspace and its branch as it is typed (its first words, editable); the project, base and model sit under the box, and the machine too once the fleet has another one. Start makes the workspace on the machine picked, this one unless another is, and starts its session with the task as its first prompt, then opens it. Under the box, the three states a task shows first (working, needs you, ready) are explained with their glyphs. A fleet with no project yet gets there in two steps: first the repo Claude will work in, its address naming the project (editable) and Add sending it to the shared settings, then, once the project arrives, the task box on it with the first step ticked off. Nothing shows before the daemon's state has arrived, so the page never flashes a first run at a fleet that has workspaces.

### Briefs

A session is named by what it was asked. The daemon keeps, in memory and for its own sessions only, each session's first prompt since it started, was cleared or resumed another conversation with `/resume` (slash commands left out) and the newest step of its turn: the prompt, the tool about to run with what it acts on, or the question a notification asks. `GET /api/briefs` returns them by session id. Nothing of a brief is written to a record, so briefs do not sync and a peer's sessions show their model alone unless they were renamed. Each text is one line of at most 120 characters, with the gateway key, every session token, the secrets in the daemon's store, token-shaped words and URL passwords hidden. The UI shows the first prompt beside the model wherever a session is listed, and the newest step under it while the session works, waits or is stuck. When a turn ends the brief also keeps what Claude said, from the stop hook's last message, until the next prompt: its lines kept, blank runs cut to one, at most 600 characters, hidden the same way.

A session can be renamed. `POST /api/sessions/{id}/rename` `{name}` is carried to the machine that owns the session, which cuts the name to one line of at most 120 characters, hides secrets in it as in a brief, and writes it to the session record's `name`, so it syncs and shows on every machine in place of the first prompt. An empty name clears it, and the first prompt shows again. In the UI, a double-click on a session's name in the sidebar or its tab turns it into a field, as does Rename in its menu wherever it is listed (opening the terminal when it is not open); Enter saves, Escape puts the name back.

### Steps

A P3 run history on the same hooks. The daemon also keeps each of its sessions' trail: every prompt, tool call and question, and the end of each turn, the newest 200, with the time each hook arrived (for showing; the order is the order they arrived). `GET /api/sessions/{id}/trail` returns one session's trail. A step is one line of at most 120 characters, an error its last 1,000 and what the agent said its first 4,000, all with secrets hidden as in a brief; a session of another machine is `404`, and a secret store that cannot be read is `503`. A tool call that failed or was stopped says so, with its exit code and, for a command, the end of its error, and the end of a turn holds what the agent said ([readable-steps.md](readable-steps.md)). The UI shows it in a Steps column beside the open terminal (the whole screen on a narrow one), opened from the terminal header: one card per turn, earlier turns folded to their prompt, what they did and how long they took, the newest open and growing while the session works. A switch shows the same trail by what it touched instead: each file it read or changed once (changed first), each command and other tool once, with how often and where along the trail, in the trail's order. The column reads the workspace's changes on that switch, again when the session's state changes, and every 15 seconds while it shows them, the pace of the header's changes button. A file in them shows its lines and, like an edit step in a turn, opens its diff in the changes sheet.

### Timeline

A P3 run history on the same trails, across the fleet. The board switches to a timeline: every session of the fleet that took a turn in the window (15 minutes to 12 hours, ending now) is a lane, each turn a bar from its prompt to its end, with a tick for each tool call and a dot for each question. A turn still going runs to the "now" edge in its session's state colour. From a question to the step after it (or to now, while the session's hooks say it waits) the turn waited on the person: that stretch is striped amber and is not agent time. A line above sums the window: turns, agent time, time waiting on you, tool calls and questions. A "Time waited" row over the lanes lays every session's waits over each other, taller where more waited at once, and opens the one that has waited longest. Pointing at a bar shows its prompt, what it did and how long it took; clicking it opens the terminal with its Steps column. A session of another machine has its trail read through its owner. One whose owner answers 404 or 400 is not polled again, and the Timeline and the catch-up card read it again only when its state changes, or when one of them opens after its trail has gone an hour unshown; a busy session's trail is read again every few seconds, a quiet one on a change of state.

A session you are not looking at that finishes its turn or comes to need you is told once, by one rule: as a desktop alert while the page is not in front (when turned on and the browser allows it), else as a card in the page while it shows; an alert left on the desktop is taken back when you return to the page. The tab's title and icon, and a screen reader, always have it. The sidebar's bell holds the choices in one place, kept for the browser: cards (on), desktop alerts (off) and the catch-up below (on). The catch-up and the cards share one stack at the top right (the top on a phone), the catch-up first; a session the catch-up lists gets no card of its own.

Coming back to the page after it was hidden for two minutes or more (another tab, another app on a phone, the tab closed and opened again) shows a catch-up card: how long you were away, and a line for each session whose record moved meanwhile and each that needs you, most urgent first, with its state, the turns it ended and the tools it ran since, and its question or what Claude said. A line opens its terminal. Which sessions moved is read from record versions kept in the browser when the page was hidden; what they did, from their trails. Nothing shows when no session moved.

A news card says the session's workspace, what happened, and what Claude said or asks. Open goes to its terminal; a session resting on this machine can be answered in the card, the answer typed into its terminal as if there. A finished turn's card goes after twelve seconds unless the pointer, the keyboard or a begun answer is on it; one that needs you stays while the session waits. At most three show, newest on top.

### Shipping

A P3 scoreboard on the changes and PR reads, as a grouping of the board rather than a view of its own. Above the lanes, the board groups its cards either by attention (the three lanes above) or by shipping: every workspace of this machine in a lane by how far its work has gone (only here: edits or commits GitHub does not have; pushed: its branch on GitHub with commits of its own and no open pull request, or one that closed; in review: an open pull request; merged), then the ones that changed nothing yet, then another machine's and any that could not be read, named as not read from here. Each lane is counted, and the lines and commits of all the work are summed beside the grouping. A card that moves forward lights up once in its new lane. While grouped by shipping, each workspace of this machine is read when the board opens and when one of its terminals changes state, its changes every half minute while an agent in it works and its pull request every minute while its checks run; grouped by attention, the board reads as above. The grouping is kept for the browser.

In either grouping, under an idle session of this machine a card offers the next step that takes its workspace's work further (as the terminal bar's next steps: commit, push and open a pull request, fix failing checks, answer a review), typed into its terminal, drawn from the reads the card already made.

### Machines

The board also switches to its machines (`/machines`, or a machine's name in the sidebar). Each machine is a card: online or offline, by which machines the daemon serving the page hears (`unknown` shows only before the page has a state that carries that set), when this page last heard a new sample from it, its load per core as a line over the samples this page received (up to ten minutes; the browser keeps them in memory only), its free memory and disk and its session count, its terminals counted by state, and its workspaces, each opening its most urgent terminal. With another machine listed, the view is headed by where a task Foundry chooses the machine for would go now, by placement's rule on each machine's newest sample, or that it would wait and each machine's reason; each card says whether it is that pick, has room, or is full and by which limits. The head's New task opens the task box set to let Foundry choose, and an online card's New task here opens it set to that machine. An offline machine keeps its card with its last known numbers and says how many of its terminals are unreachable. No new read: it is drawn from the samples, records and online set on the events socket. Another listed machine's card offers **Remove from fleet**; this machine's card never does, since a machine is removed from another machine's UI. The UI lists no workspaces, terminals or sessions of a machine that is not in the machine list, once that list is not empty, except on the UI of that machine itself, which always lists its own, under a card named by id.

### Ending terminals

A terminal is ended or cleared from its menu (right-click or long press on its row, or the header's More button) through `POST /api/terminals/{id}/close`, which only the owning machine answers. `GET /api/machine` returns `{"id"}` of the machine serving the UI, and the menu offers End and Clear only for that machine's terminals. Ending one that still runs asks first; clearing one that ended does not, so End and Clear are picked only by a click on them or the keyboard, never by the release of the press that opened the menu.

Ending or clearing a session's terminal settles the session when it has a conversation ([settled-sessions.md](settled-sessions.md)), and its terminal page stays open. A shell's terminal, and the terminal of a session without a conversation, goes as today.

### Handing a terminal files

A file dropped on a terminal of this machine, pasted into it (a screenshot on the clipboard), or picked with the phone key bar's clip is sent with `POST /api/terminals/{id}/files?name=<name>` (at most 25 MB). The daemon keeps it in a folder of that terminal readable by its user only, under a name cut to letters, digits, `.`, `_` and `-` that never overwrites an earlier one, and answers its path. The UI types the path into the terminal without Enter, as dragging a file into a desktop terminal does; Claude Code reads a pasted image path as the image. The folder goes when the terminal is closed. Another machine's terminal takes no files and says so.

## Placement

- Each worker records CPU load per core, free memory, free disk and its session count every 5 seconds.
- Load is the whole machine's, not only Foundry's work, so another program filling a machine counts.
- Each machine has limits, set in shared settings from the machines board: maximum sessions, maximum load per core, minimum free disk.
- "Let Foundry choose" picks, among online machines under all their limits, the one with the lowest load per core. Ties go to the one with fewer sessions.
- When no machine qualifies, the request waits in a queue shown in the UI with each machine's reason, for example `trilogy-mac: load 1.8 over limit 1.0`. It is placed as soon as a machine qualifies.
- A machine Tom picks by name is used even over its limits, after a warning.

## Sync and the coordinator

### Records

- Each machine writes only its own records: its workspaces, terminals, session states and load.
- Every record has an owner machine id and a version that only goes up.
- A machine sends changes to every peer over a WebSocket it opens to them. A receiver accepts a record only from its owner, and only when the version is newer than what it has.
- A machine that was away asks each peer for everything newer than its last known version per owner.
- Every machine therefore holds a full copy of the fleet's state, and any machine can serve the UI.

### The coordinator role

- Shared settings are the machine list, the priority order, projects and machine limits. They are changed only through the acting coordinator, which gives each change the next number in one sequence and sends it to everyone.
- A machine adds itself to the machine list under its Tailscale (MagicDNS) short name, such as `personal-mac`, and keeps its Tailscale address there up to date. Anyone can rename a machine from the UI: with the Rename button beside its name in the sidebar, or by clicking its name on its card on the machines board. The machine never replaces a name it has seen set. Each edit carries the whole entry, so until edits name one field, an edit numbered between another machine's read of the settings and its send is overwritten: a rename can be undone, or an old address put back until the machine's next look moves it again.
- The acting coordinator is the highest-priority machine that a machine can reach. Each machine works this out from who it can reach, and the UI shows which machine holds the role.
- When the coordinator disappears, the next machine in the order takes the role within 15 seconds, using its synced copy.
- When a higher-priority machine comes back, it catches up first, then takes the role.
- If the network splits, each side may have its own acting coordinator for a while. In P1 the only harm is two edits to the same shared setting. The later edit wins when the sides rejoin, and an attention item says a setting was overwritten and shows both values. The one exception is a machine's removal, which wins over any edit of that machine's entry.
- Sessions are never affected by a change of coordinator. They belong to their machines.

P2 adds a lease per project on GitHub, so that claiming issues can never happen from two machines at once. P2b's merging goes under the same lease. P1 has nothing that needs it.

## Security

- The daemon binds to the machine's Tailscale address and to localhost. It refuses to start bound to anything else.
- A new machine joins with a one-time code made for it, by its Tailscale name, in the Add machine dialog of a machine already in the fleet. The code works only from an address that name resolves to. As with all access in P1, anyone on the tailnet who can reach a fleet machine's UI can add a machine. Joining gives it a key of its own. A machine is removed from the machines board of another machine, and every machine then refuses it: each revokes the key it holds for it and closes its links. A machine whose list holds only itself, or is empty, takes a record link from any machine whose key it holds, whenever that is, not only just after it joined. Once its list holds another machine, it follows the machine list. Each link to a removed machine sends it the removal before it closes, and the key is revoked two sync rounds later, so the removed machine holds its own removal and stops listing itself. A removal is one-way: it holds over any later entry for that machine when copies of the settings merge, and the acting coordinator refuses to list a removed machine, so no machine lists it again. A removed machine needs a new identity to join again.
- Each machine's public key travels in its machine-list entry, so a machine admitted by one is admitted by all. Every machine admits the keys its list carries, and never over a key it has revoked or holds otherwise. A join is answered only once the new machine is in the list; when it cannot be listed, the join command says so and can be run again.
- A machine with a gateway keeps the gateway key and the gateway's management key in its own secret store, set with `foundryd secret set gateway` and `foundryd secret set gateway-management`: a file readable only by the service user, on every OS. A Mac that kept them in the login keychain before copies them into that file once, never while an update is on trial (so it takes a hand install, and an automatic rollback never crosses the copy), and from then on a rebuilt or updated binary never stops at a keychain prompt. They are never written to a log or shown in the UI after they are entered. `ANTHROPIC_BASE_URL` is set on the session, and its key comes from the daemon through `apiKeyHelper`, see [scoped-session-credentials.md](scoped-session-credentials.md); a machine in `static` key mode sets `ANTHROPIC_AUTH_TOKEN` instead.
- Hook calls are accepted only on localhost and only with the per-session token the daemon wrote for that session. The token is kept in a 0600 curl config (`<data dir>/sessions/<id>.curl`), which the hook command in the session's settings file reads with `curl -K`, so it never sits on a command line.
- Sessions run as the service user, so a session a person starts can read and change the secrets file, the machine's identity and key table included, on macOS as on Linux. A factory session also runs as the service user, but is held by the sandbox and deny list of [session-permissions.md](session-permissions.md). The sandbox holds only the Bash of a build or gate session. A council seat's reads are held to its workspace and its own session folder ([council.md](council.md), CN2). The file tools of every other factory session are held by the daemon's answer to each call: they write only in the session's own roots, and they read no credential and nothing of Foundry's outside those roots, other worktrees and other sessions' messages included ([ADR 0143](../adr/0143-a-factory-sessions-tool-calls-are-checked-against-roots-kept-in-its-folder.md)). The deny lists of [ADR 0136](../adr/0136-a-factory-sessions-reads-names-and-temporary-folder.md) stay beside it. A session started before that check still has the deny lists alone. Isolation stronger than that is P4.

## Updates

- A release is a `v*` tag. Each machine downloads and verifies a newer tag on its own, and installs it when someone picks it in the UI. Holders are separate processes, so terminals survive.
- [manual-updates.md](manual-updates.md) has the details: when a release is made ready, the machine record's version and waiting tag, the install endpoint and the UI's update badge.
- The rollback from factory-on-paradev carries over: a version that starts three times without becoming healthy puts the previous version back and refuses that tag until a higher one is installed.
- Sync messages carry a protocol version. A newer machine speaks the older form to an older peer, so a fleet can update one machine at a time.
- The holder's protocol is versioned separately and changes rarely, since a running holder cannot be updated without ending its terminal.

## Attention items in P1

| Item | Raised when | Clears when |
|---|---|---|
| Machine offline | No word from it for 15 seconds | It is heard from |
| Session stuck | Working with no output or hook event for 10 minutes | Output or an event arrives, or the session ends |
| Session waiting for you | The agent needs input | It gets it |
| Session failed | The session's state is failed | The terminal is closed |
| Setup failed | A setup command exited non-zero | The workspace is archived or its setup terminal is closed |
| Gateway unhealthy | The gateway does not answer, or every account is cooling down | It answers with an account free |
| Claude Code logged out | On a machine with no gateway, the last login check (at daemon start, every 5 minutes, and at each start) answered not logged in or could not be checked. The item is that machine's own and names the machine's default login, not the start refusal's words. It is not listed while a start with no account picked would run on another account ([optional-gateway.md](optional-gateway.md)) | A check answers logged in, or starts run on another account |
| Disk low | Free disk is under the machine's limit | It is back over |
| Placement waiting | A request has waited over 5 minutes | It is placed or cancelled |
| Setting overwritten | Two sides of a split edited the same setting | Tom dismisses it |
| Update refused | A tag was rolled back | A higher tag installs |

## Testing

- Unit tests for the pure parts: placement, the session state rules, the record version rules, the coordinator order.
- Integration tests that start three daemons on one machine with network links the test can cut. They cover: a peer leaving and returning, the coordinator dying, a split with edits on both sides, a daemon restart with live terminals.
- A fake agent that stands in for Claude Code in those tests. It is a small program that calls the hooks in a scripted order, so no test spends model calls.
- One contract test against the real Claude Code that starts a session, sends one prompt and checks each hook arrives with the fields the daemon reads. It runs on every Claude Code update and before every release. This is the lesson from softfac, whose hand-written T3 socket messages could break on any T3 update.
- A holder test that kills the daemon mid-output and checks the reattached terminal has lost no bytes.
- Tests come first. No production change lands without a failing test before it.

## Checked before the plan is written

These are the assumptions the design rests on, with what a check of each found on 2026-11-17.

| # | Assumption | Result |
|---|---|---|
| 1 | Claude Code's hooks report the state transitions when it runs interactively in a PTY | Confirmed on 2.1.322 for `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `Stop` and `SessionEnd` (with a `reason`). `Notification`, which drives "waiting for you", was not exercised and is covered by the contract test |
| 2 | A settings file passed with `--settings` registers hooks for one session, with no change to the user's own settings | Confirmed |
| 3 | A detached holder survives a `launchd` or `systemd` restart of the daemon | Not checked. The service issue in the plan owns it |
| 4 | Claude Code runs as root on Linux with the permission mode the factory needs | Known to fail: mel-dev refused `--dangerously-skip-permissions` as root on 2026-11-05. `foundryd` runs as a non-root service user on Linux |
| 5 | The gateway's management API can be read with the shared key | No. It takes its own management key, so that key is a second shared secret |

One thing the check found that the design did not expect: in a folder Claude Code has not seen, it opens with a trust prompt whose default answer is "No, exit". `sessions` marks each worktree as trusted in Claude Code's own state before it starts a session there, and the contract test starts in a fresh folder to prove it. In a config folder Claude Code has never run in, as a new account's is, it stops even earlier, at its theme picker and before `SessionStart`, so `sessions` sets `hasCompletedOnboarding` in the same write.

## Acceptance criteria

1. `foundryd` installed on two Macs and one Linux machine shows all three in the UI of each, with live load, memory, disk and session counts.
2. A workspace created with "let Foundry choose" lands on the machine with the lowest load per core among those under their limits.
3. With every machine over a limit, the request waits in the queue with each machine's reason, and is placed within 10 seconds of a machine qualifying.
4. A session started in a workspace on a machine with a gateway runs Claude Code through it. One on a machine without a gateway, on a Claude subscription, runs it with neither `ANTHROPIC_BASE_URL` nor `ANTHROPIC_AUTH_TOKEN` set by Foundry, and anything the daemon's own environment holds, those two names included, still reaches it. A session on a key account and a Codex session do not get the variables that [agent-providers.md](agent-providers.md) names (AP21). Both are checked by the environment of the running process.
5. Closing the browser and restarting `foundryd` loses no session. Reopening the terminal shows the screen as it was and continues live.
6. Each state in the session table is reached and shown in a scripted run with the fake agent.
7. A session that needs input raises a "waiting for you" item within 5 seconds.
8. Stopping the coordinator's daemon moves the role to the next machine within 15 seconds, and sessions on the other machines keep running throughout.
9. A machine taken off the network shows as offline on the others within 15 seconds, with its sessions shown as unreachable, apart from an ended session with a conversation, which keeps its state and age (`docs/specs/settled-sessions.md`).
10. A machine back from two hours offline shows the full current state within 30 seconds of rejoining.
11. Archiving a workspace with uncommitted work is refused with the list of what is uncommitted.
12. A release tag installed from one machine's UI onto all three machines ends no terminal on any of them.

## Decisions already made for later pieces

Settled in the brainstorm on 2026-11-17. P2's spec, [P2-factory.md](P2-factory.md), takes the leases, the gate on any machine, reconciling every pass and what is kept from the earlier factories. Each machine holds tokens for the logins it can act as, and each project names the login it acts as, instead of the coordinator handing credentials out. The review loop, the merge setting and the merge queue belong to P2b and stay recorded here until its spec exists.

- **GitHub accounts.** Replaced by P2's spec: each machine holds its own tokens, a project names the login it acts as, and no credential is handed from one machine to another. Instructors stay a list per project.
- **The unattended loop.** Claim, build with the `/factory` skill, run the gate on a fresh checkout, then run the review gate and fix until it scores 5 out of 5. A cap on rounds ends in the `stuck` state.
- **Review independence, from `wow.md`.** The builder never reviews its own work. Each review is a fresh session with only the spec and the diff. Findings go back to the same builder session. A moved head is gated again. A merge names the exact head that was scored.
- **Merge setting per project.** Either wait for a person, which is the default, or squash-merge when the gate is green and the review is 5 out of 5.
- **Merge queue per project.** One merge at a time: update the PR onto the current base, gate that result, merge. A failure goes back to the PR's session.
- **Project lease.** A machine acts on a project only while it holds that project's lease, a ref under `refs/factory/` in the repo updated by compare-and-swap push, with a holder and an expiry. The acting coordinator holds the leases in the normal case.
- **Any machine can run a gate.**
- **Reconcile against GitHub every pass.** A merged PR or a closed issue ends the run.
- **Kept from the earlier factories.** The label state machine, dependency links, the JSONL run ledger and `retro`, attention items, questions posted to the issue, PR comments fed back to the session, Linear in P4.
- **Phone.** The same web UI over Tailscale first, a native app in P4.
