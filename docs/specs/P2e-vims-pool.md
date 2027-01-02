# P2e: Vims in the pool

Product: Foundry, a dark software factory that also runs manual sessions.

Status: approved; 2026-12-01, nineteenth version, with the results of its checks applied. It comes from Tom's brief and a council of four models (claude, gemini, grok, sol), which agreed the shape in two rounds and then reviewed the text. "Review history" at the end says what each version changed. It changes P2c (`docs/specs/P2c-vims-host.md`). See [docs/specs/README.md](README.md) for build status.

## Why

A Vims run is invisible. It takes a run slot and builds a pull request, but it has no card on the board, no terminal in Foundry and no state of its own. A machine's session is a real terminal that Tom can open and type into, with its state taken from Claude Code's hooks (P1 D5, D6). A Vims session is a headless `claude -p` turn that nobody can watch (P2c V15). So Foundry has two kinds of capacity that look and act differently, and only one of them can take manual work.

Tom's brief: Vims becomes a source of workspaces that adds to the pool of slots, every session in it shows on the board, and every project on GitHub may use it.

## Goal

Every Vims session is a session like any other. It has a card on the board with its state from hooks. Its terminal opens live in Foundry and takes typing, under the rules below. It raises attention items. Stop and archive work. The Machines view shows Vims as one pool card beside the machines. A project on GitHub with a template can take a manual task on Vims from the New task box.

Exit criterion: on tc-supplier-portal-v2, 10 factory runs on relay sessions end at `pr-open` or `stuck` and are no worse than the last 10 headless Vims runs on P2c's two counts (gate pass and stuck). During those runs Tom opens at least three of their terminals from the board while the session works and sees it live. One manual Vims task runs for a day through a sleep and a wake, and its archive removes the workspace.

## What "the pool" means

There are three limits. They stay separate, because they limit different things.

| Limit | What it caps | Where it lives |
|---|---|---|
| `max_runs`, `max_gates` | How many factory runs and gates work at once. They stand for model throughput, which Tom's subscriptions bound on both hosts | Fleet factory settings (P2), unchanged |
| A machine's session, load and disk limits | What one machine holds | Each machine (P1), unchanged |
| `host:vims.vcpu_limit` | How many Vims workspaces run at once, by their vCPU | Vims's fleet setting (P2c), counted across the whole account (see "Admission") |

- **One task, one workspace.** A factory run's build, a gate and a manual task each get their own workspace. Placement never puts a second task in a workspace. Isolation is why Vims exists: two runs in one workspace would share its database and ports.
- **One session per workspace in this spec.** Tom's "2 slots per workspace" is a second session or a shell beside the first, for the same task. It never adds a task, so it does not add to the pool, and it is left to a later change that also says how a shell is hosted and how it lets the workspace sleep.
- **Vims adds places, not throughput.** With `max_runs` at 3 and machines that hold 3 or more sessions each, Vims adds no factory runs until `max_runs` rises. It adds isolation, and it takes work off the machines. Tom raises `max_runs` when his subscriptions can carry more.
- At 8 vCPU and a 4 vCPU template, Foundry runs two workspaces at once. A build paused for its gate leaves room for the gate (see "Admission").

## Scope

In:

- A Vims run's card on the board and a Vims pool card on Machines, from what P2c already records.
- One account-wide vCPU count for every Foundry workspace on Vims.
- Interactive Claude Code in a tmux session inside the workspace, with hooks written to a journal there, read back by the session's owner, and a terminal attached on demand.
- Manual tasks on Vims for a project on GitHub that has a template.
- Factory build sessions moved from P2c's headless turns to that interactive session.

Out:

- A Vims workspace joining the fleet as a machine (P2c V1 stands).
- Overflow between machines and Vims for one project. See "Later".
- A second session or a shell in a Vims workspace.
- Moving a manual Vims workspace to another owner ("Reattach here"). While its owner is offline, its session runs on in tmux, its card shows unreachable as P1 shows an offline machine's sessions, and the card's attach command reaches it while the workspace runs.
- Gates with a terminal. A gate stays headless in a fresh closed-egress workspace (P2c V6).
- Credit balance, burn rate and a credit floor, until a `vims` command reports numbers that match the bill.
- Changes, Next step, Timeline and file drop on a Vims card. P1 already leaves them off another machine's workspace, and each would wake a sleeping workspace.
- Merging. Trilogy repos stop at a pull request.

## Decisions

| # | Question | Decision |
|---|---|---|
| E1 | How a Vims session is hosted | Claude Code runs interactively inside the workspace, in a detached tmux session named `foundry-<session id>`. tmux holds the PTY and its scrollback, and keeps them through a disconnect, a daemon restart and any fleet machine going down. Foundry's `holder` exists only while someone has the terminal open |
| E2 | Launch and attach | Separate commands. Launch is one keyed, non-TTY `vims exec` that refuses when the tmux session is already there. Attach is `vims exec --tty` of a script that attaches to that tmux session. A reconnect can never start a second Claude Code |
| E3 | Session state | From Claude Code's hooks, as P1 D6 says. A hook appends one line to a journal in the workspace. The session's owner reads the journal by byte offset and applies each line as if the hook had called the local daemon. Nothing reads the screen |
| E4 | Who owns a Vims session | One owner per generation, fenced in the workspace. A factory session's owner is the project's lease holder, and its generation is the lease's. A manual workspace's owner is the machine that made it, for the workspace's whole life. The owner writes its generation and machine id into the workspace, and every script Foundry runs there refuses any other owner (see "Owner and fence"). No machine writes another's record (P1 D8) |
| E5 | Who types into a factory session | The factory, by default. Its terminal attaches read-only. **Take over** gives Tom the keyboard and holds the run. **Hand back** returns it (see "Take over") |
| E6 | Idle sleep and credit | Foundry keeps a workspace awake only while its session is starting or working, a background task its newest Stop left is still at work, or a terminal on it is open. Otherwise a session that waits for a person, is idle or has ended lets the workspace sleep. Opening its terminal wakes it, unless it is a build at rest for its gate |
| E7 | Power and state | Two things, shown side by side. Power is the workspace's: running, paused, asleep, stopped or unknown, from one Vims listing per pass. State is the session's: P1's states, as last read from the journal. A session waiting for you on a sleeping workspace still needs you |
| E8 | Permissions | A factory session skips permissions, as P2's G12 does on a machine. A manual session gets no permission flag, so it takes the Vims profile's own mode. That differs from a Claude session a person starts on a fleet machine, which gets `--dangerously-skip-permissions` ([session-permissions.md](session-permissions.md), SP10). Today the profile's mode is auto mode, which runs a low-risk call unasked and asks, or blocks, the rest (check 4) |
| E9 | Model calls | Vims's own proxy on Tom's subscriptions, as P2c V3 says. The card says "model: Vims". Usage views built on the gateway do not count Vims sessions, and say so |
| E10 | Order of the work | The board card first, then admission, then manual tasks, then factory sessions. The relay is proven on manual tasks, with Tom watching, before unattended runs depend on it. P2c's headless turns stay until factory sessions match them |

## Owner and fence

The folder `/root/.foundry/<session id>/` in the workspace, outside the checkout and readable by root only, holds the session's files: the hooks file, the journal `events.ndjson`, message bodies, `launch-offset` (see "Launch"), the claims `prompted` and `sent-<n>` (see "Sends"), the lock files `lock` and `launch.lock`, and `owner`, which holds the owner's generation and machine id.

- Every script Foundry runs in the workspace for a session but the fence (launch, prompt-body once it is built, prompt, send, attach, capture, kill, read and the archive check) takes the caller's generation and machine id, and checks them against `owner` while it holds a shared `flock` on the folder's `lock`. It goes on only when both match `owner`, and stops with exit 3 (`EXIT_NOT_OWNER`) otherwise. An attach holds that lock for its whole life. An attach whose owner is overtaken ends.
- An owner's first step, keyed `fence:<generation>:<machine id>`, makes the session's folder when it is missing and writes its generation and machine id into `owner` only when the generation is higher than the one there, compared as a number, or when `owner` already names this same generation and this same machine. A missing `owner` is lower than any generation, so the first owner's fence passes. Any other fence fails with exit 3, a fence by another machine on the same generation included. The fence checks under the shared lock, then takes the lock exclusively, detaching every tmux client of the session (`tmux detach-client -s foundry-<session id>`) until it has it, so an older owner's script in flight finishes first. It checks again and then writes `owner`. A passing fence then detaches every client again, a repeat by the same owner included. From then on no older owner can type, send or attach, even one cut off from the fleet that has not heard it lost. The same owner's fence passes again so that a fence that ran, but whose answer said it did not, never locks the session's rightful owner out; a manual session has only one generation.
- A manual workspace's `host_workspace` is written before its create, as P2c writes a record before the call it describes, and its creator is its one owner. A `host_session` is written only after its generation's fence succeeds, or to record that fence's failure (below). A fence that exits 3 writes nothing, and the machine shows the session as owned elsewhere.
- A fence that ran and exited with a code other than 0 or 3 is a result, as a failed launch is (see "Launch"). The fence is not sent again, by this owner or after it restarts, with one exception: after a restart it runs once more when Vims refused it under an earlier attempt and the record of its failure did not land (see "Keys"). Whether or not a fence of the same generation and machine passed before it, the owner writes the session's end: a manual session is failed with the script's output, and a factory run is stuck with it as the reason, spends no resume and opens no other workspace. The machine shows it as failed, not as owned elsewhere. An owner that restarts finds the failed fence by its key and writes the same end when it was not yet written. A record without a failure at a generation comes only from the machine whose fence passed, so within a generation a record without a failure outranks a failed one, and a split-fleet failure never hides the machine whose fence passed: the failure stays beside that machine's record, outranked, and the owner stops showing it as its record once that record arrives. An owner whose fence passed, restarted before its own record was written, settles from the newest record below its generation when the only record of its generation it holds is another machine's failure. A takeover owner whose fence fails writes its failure, which the board shows and which stops an older owner that may still have been running; a later lease holder whose settle finds that fence's operation finished with an exit code other than 0 settles from the generation below. When the record settle would settle from has a failure and a generation below the owner's own, settle looks up that record's writer's fence key from the record's own attempts entry for it, or attempt 1, and drops the record only when an operation under that key finished with an exit code other than 0 and none exited 0; it reads again with every dropped record skipped until it holds a record without a failure, a failed record it keeps, or nothing. Its look-ups of the session's keys start at the highest attempts entry for each key that the record it holds or any record it dropped holds, or attempt 1, since a stale copy's entry is never above the attempt its key last ran under, and the record it writes carries those entries, so the owner after it starts there too, and its launch, capture, kill and wake counters and its newest message sent start at the highest that record or any record it dropped holds, since a record raises a counter only after the step under it ran; a dropped copy can be ahead of the record below it that this machine has. When it is left with nothing, an owner that holds a launch settles as if there were no record. An owner that reowns a session holds no launch, so it settles as if there were no record only when the session's launch keys show a launch; when they show none, it keeps the last record it dropped, with a warning naming the session, the generation and the writer, and the session ends. A failed fence records the attempt it ran under in its record's attempts entry for its key when that attempt is above 1. A failed record whose writer's fence key lists no operation is kept, with a warning naming the session, the generation and the writer, so the session ends; a listing that fails makes settle wait. The cost: until a new lease holder writes its record, the board can show a session ended by a fence failure that a takeover later drops, repeated fence failures no longer end a session on their own while a record lies below them or a launch was found, since the lease bounds how often a takeover starts, a reowning takeover that drops every record and finds no launch still ends a session whose launch it cannot find: one launched after a refusal, when no record it read names the attempt the launch ran under, and an empty listing fails closed, so when the losing machine's fence operation cannot be listed its split-fleet failure still ends the session while the machine whose fence passed was running.
- A step whose output cannot be read is settled without it after `LOG_READS` failed reads of its operation, as the worker's setup and gate steps are (#702): a fence, launch or first prompt that failed ends the session with "the output of the <step> step could not be read in 3 passes" in place of its output, a fence named there as `fence:<generation>`, and a capture keeps no screen.
- A new lease holder looks up by key every step the previous one could have sent, as P2c's takeover does, whether or not the previous record shows it, and settles each one before its own fence. It applies no journal line before its fence.
- An owner that hears of a newer generation for a session it owns closes its holders, lets its hold lapse and stops reading and sending.
- A factory session's generation is the lease generation, so a takeover is the lease's. In a split fleet two lease holders can hold the same generation for a moment. The machine id in the key and in `owner` lets the first fence through and fails the second. A manual session has one generation, its owner's.
- A workspace that is not running is woken before its fence (see "A sleeping workspace"), except a build at rest for its gate, which is fenced on the first pass after the gate ends.
- Only a machine that holds the `vims` token can own a session. **on: Vims** is offered only there (P2c's `MachineHeld.vims`). Every machine that can act as coordinator holds it already (P2c "Before it starts").

## The session

### Keys

Each new step is a `vims exec` with an idempotency key made from the session id, the step and an attempt number, so a new owner can work out every key the old one could have sent, as P2c's "Keys" does: `fence:<generation>:<machine id>`, `detach:<generation>:<machine id>` (Hand back's detach, see "Take over"), `launch:<k>`, `prompt-body` (planned, see "The scripts"), `prompt`, `send:<message n>`, `capture:<k>`, `kill:<k>` and `wake:<k>`, beside P2c's `remove` step for the workspace. The whole key is `foundry:<session id>:<step>:<attempt>`, joined by `:` with the attempt last, which keeps it within Vims's rule for a key, `^[A-Za-z0-9:._-]{8,128}$`: the longest, a detach at the largest generation and attempt, is 120 characters, so a relay key never takes P2c's hash of an overlong run. So every step has its own attempt number, the fence, the detach, `prompt` and each send included, apart from the k or n in its name. Each k is kept in the session's record. The k of `launch` rises for each Resume and each relaunch after an interruption; the others rise with each capture, kill and wake. P2c's rules for a lost answer and a refused call apply, with one change: a call that could not run waits 30 s and goes again under the same attempt, not the next. Vims never had that key, and if it had, the same key returns its operation. A step whose exec Vims refused for any reason but a workspace that is not running, or a wake whose `vims start` Vims refused for any reason, is tried again under the next attempt number no sooner than 30 s later, with Vims's reason as the session's wait. It has no cap. An exec that Vims ended without an exit code counts as refused. A refusal for credit or a member's limit is one of these: a wait, as "Admission" says. An exec refused because the workspace is not running also goes under the next attempt, with no 30 s floor: the owner takes the workspace as paused, unless it is asleep, and wakes it as "A sleeping workspace" says. Vims keeps no operation for a call it refused, so after a refusal the session's record holds the attempt the step goes on under in `attempts`, keyed by the step as the key names it, and the owner writes it before a call goes under that attempt. A step that goes on under the next attempt after a call Vims kept an operation for, such as a prompt Claude was not ready for, a kill that failed or an exec Vims ended without an exit code, needs no entry, since the lookup goes past that call's key. The record keeps only the entries a new owner's lookup still reads: it drops a `launch`, `capture`, `kill` or `wake` whose k is below that step's k in the record, a `send` at or below the newest message sent, and every fence and every detach but the writing owner's own: it keeps the writing owner's own detach entry as it keeps its own fence. Every Hand back writes the attempt its detach goes under in `attempts`, attempt 1 included, in the same record that writes "handing back", whether the session is running or asleep, so the detach entry always belongs to the latest Hand back. A detach goes under an attempt above every detach Vims ran or refused before it under that generation and machine: once a detach ends, or Vims refuses it, the owner moves the step to the next attempt, and an owner that restarts starts past every detach key Vims had, as the lookup below says. So a later Hand back never reuses a key whose stored operation would answer for it without detaching. A detach that could not run goes again under the same attempt, since Vims never had that key. A record the store refuses is written again before the call goes. A new owner's lookup of each step starts at the highest attempt that the record it settles from or any record it dropped holds (see "Owner and fence"), or 1, and stops at the first key Vims never had. A listing that fails, or that holds an operation still running, ends the lookup for that pass, and the next pass keeps every answer it already had and reads only the rest. Only an owner past its fence writes the record, so the attempt its fence ran under, and that of a wake it sent before the fence, go into the first record it writes after the fence. An owner that stops between such a call and that write leaves them out, and so does an owner whose fence finds another owner, as it writes no record. A fence that fails writes the attempt it ran under, when above 1, in the failure record it writes (see "Owner and fence"). So when that failure record did not land, a fence refused under attempt 1 and failed under a later one runs once more, under attempt 1, when its owner restarts, and the next owner does not find a wake sent before the fence under an attempt past 1, so it can send that wake once more. Foundry assumes a repeated `vims start` of a running or booting workspace is harmless: Vims either does nothing or refuses it, and the owner waits the refusal out. This is an assumption, not checked against Vims. A call sent after a refusal whose record had not synced is still missed, as P2c's holder can be behind. An older build ignores `attempts` and leaves it out when it writes the record, so a new owner settling from such a copy starts at 1.

### The scripts

Each step runs a script in the workspace (`factory/vims/relay/scripts.rs`) as `bash -lc`, tagged `# foundry:relay-<step>` and named `foundry-relay-<step>`, so none shares a name with P2c's headless scripts. Its first arguments are the session's folder, its tmux session, and the caller's generation and machine id. It writes under `umask 077`, and runs tmux under the umask it was given. A script answers with its exit code:

| Exit | Name | Meaning |
|---|---|---|
| 0 | | done |
| 1 | | failed; the output says why |
| 2 | | an argument, or a send's line, is malformed; nothing was done |
| 3 | `EXIT_NOT_OWNER` | `owner` names another generation or machine, or no fence has passed; a fence refused |
| 4 | `EXIT_SESSION_EXISTS` | a launch found the tmux session running, and started nothing |
| 5 | `EXIT_NOT_READY` | a first prompt or a send found the session not idle, or a send found another prompt count; nothing was typed |
| 6 | `EXIT_WORK_FOUND` | the archive check found work that a removal would lose |
| 7 | `EXIT_SENT_ALREADY` | a first prompt or a message was claimed by an earlier attempt; nothing was typed |

### A sleeping workspace

Vims refuses `vims exec` on a workspace that is not running, and does not wake it. So any step that needs an exec (a fence, a send, a capture, a kill, a Resume, the archive check) on a workspace that is asleep or paused asks admission for a wake, sends `vims start` keyed `wake:<k>`, reads the journal once, and goes on a later pass. The exceptions:

- Once a factory run's Stop is asked or the run is stuck, nothing of the run is woken. Its Stop's steps are those of "Ending".
- A manual session's Stop wakes the workspace for its capture and kill, and a Resume after a session has ended wakes it for the launch.
- A build is at rest for its gate while its run waits for or is in its gate, P2c's gating step: from the moment it is paused for it, or is found asleep idle with the result that sent the run to its gate already read, until the gate ends. Nothing wakes it while it rests: no fence, no terminal, no other step. A build that fell asleep idle that way needs no pause.

### Launch

Pending amendment: [machine-skills.md](machine-skills.md) (approved, building in #1909) MS6 to MS8 change this: a factory session also gets `--add-dir <folder>/skills` and the lessons prompt, and launches only once the placing host's hub has arrived. Plan task 21's `--plugin-dir` delivery is replaced.

Launch, keyed `launch:<k>`, runs a small script that:

1. stops with exit 4 (`EXIT_SESSION_EXISTS`) when the tmux session `foundry-<session id>` exists, so a repeated launch starts nothing. It holds the folder's `launch.lock` while it acts, so two launches at once start one session,
2. writes the hooks file, from standard input, into the session's folder, which the fence made,
3. writes the journal's size in bytes, 0 when there is no journal, to `launch-offset`, so the state is read from this launch on (see "Sends"),
4. runs `tmux new-session -d -s foundry-<session id> -x 200 -y 50 -c <checkout>` with Claude Code as its command, with `--settings <hooks file>`, the model, and for a factory session `--dangerously-skip-permissions`, the effort (E8), and `--strict-mcp-config` and `--autocompact 150000` from `claude::factory_args`. The settings file is the one a session on a machine gets (`sessions/claude.rs`): `settings_json` for a manual session and `factory_settings_json` for a factory one, with each hook's command swapped for the journal append. A factory session's `PermissionRequest` hook appends its line and then still prints the refusal, as it does on a machine. A manual session's settings file holds `enableAllProjectMcpServers: true`, without which Claude Code stops at approving the repo's MCP servers. A factory session's holds `enableAllProjectMcpServers: false`, which `factory_settings_json` sets, and `--strict-mcp-config` keeps Claude Code from loading or asking about any MCP server, the project's `.mcp.json` and the user's alike, so no MCP approval prompt can show. It also holds `skipDangerousModePermissionPrompt`, without which it stops at the bypass warning, and the `PermissionRequest` refusal (check 4). `--autocompact 150000` compacts a long build at 150K tokens of context (`docs/claude-code-contract.md`, "The MCP server prompt").

A launch that exited with a failure and left no tmux session started nothing. It is a result and is never sent again. A manual session is failed with the script's output. A factory run is stuck with the script's output as the reason, spends no resume and opens no other workspace.

A manual task's first prompt goes once the session is idle: one exec, keyed `prompt`. `SessionStart` in the journal is not enough. The script reads the state as a send's guard does (see "Sends"), so it also waits out a turn of Tom's own or a permission question, and its Enter never answers a dialog. A session that is not idle answers exit 5 (`EXIT_NOT_READY`), which means "not yet": the owner tries again on a later pass. A tmux session that is gone is not "not yet": the script fails with exit 1 before it reads the journal, as a send does. Planned, not built yet: the relay's prompt script still types the first prompt as it is, so a long skill prompt arrives inside `<pasted_content>` and the skill does not load. Once built, the first prompt goes through the same pure function as a session on a machine (`claude::first_typed`, see [long-skill-prompts.md](long-skill-prompts.md)), which gives either the prompt as it is or a short line and a body. When it gives a body, an exec keyed `prompt-body` writes the body to `<session folder>/prompt.md` from standard input, never as an argument, under the key rules above and the owner check. It runs after launch and before the `prompt` exec. When there is a body, launch writes the same `Read` allow rule for that file into the hooks file before Claude Code starts; a short prompt gets no rule for a body file. An idle session's line, today the prompt as it is, is claimed by making the folder `prompted`, then loaded with `tmux load-buffer -` from standard input, never an argument, then pasted with `paste-buffer -p` and Enter. Once `prompt-body` is built, the `kill` exec's script also removes `prompt.md`. A load or paste that fails, so nothing was typed, removes the claim, and a failed paste deletes its buffer. An Enter that fails after the paste keeps the claim. So the first prompt is typed at most once. A second attempt after the claim exits 7 (`EXIT_SENT_ALREADY`) and types nothing, even once its turn has started, and whether the prompt landed is settled by the journal: its `UserPromptSubmit` means it did. A first prompt that ran and exited with a code other than 0, 3, 5 or 7, a gone tmux session's exit 1 included, is a result, as a failed launch is: a manual session is failed with the script's output, and a factory run is stuck with it as the reason, spends no resume and opens no other workspace. The first prompt is not sent again. A factory session's first message is a send like any other (see "Sends").

### Hooks and the journal

The hooks file registers every hook P1 maps to a state but `PostToolUseFailure`, since a run on Vims keeps no steps ([readable-steps.md](readable-steps.md)). Each hook runs one command that appends one line to the journal under `flock`. The line holds only the fields that P1's hook-to-state mapping, P2's G1 and this spec read, taken from the hook's input: the hook's name, a notification's type and message, the background tasks' kinds and states, `SessionStart`'s session id, `SessionEnd`'s reason, a Stop's `last_assistant_message`, a `StopFailure`'s `last_assistant_message` and `error`, a `PermissionRequest`'s tool and input, and for a `UserPromptSubmit` the message marker its prompt names, if any (see "Sends"), and whether the prompt begins `<task-notification>`, never the prompt itself. A prompt that begins `<task-notification>` is classified first and carries no marker, whatever text it holds, so it never opens a turn or settles a send. The hook command pulls these out with what the base already has. Each field the send guard reads keeps the name Claude Code's hook input gives it, as a session on a machine reads them (`sessions/state.rs`): `hook_event_name`, `reason`, `notification_type`, `message`, `background_tasks` with each task's `type` and `status`, and `last_assistant_message`. A `StopFailure`'s `error` keeps its name too. The owner reads the journal with the read script, which prints the pane line (below) and then the journal from the offset: `tail -c +<offset + 1>`, the bytes from the offset on, cut at `READ_LIMIT` (64 KiB) and then at the end of the line the limit falls in. So Vims's tail of the exec's output keeps the pane line, and a line longer than the limit is still read whole. The owner applies only whole lines. It first stores the turn texts it took from them on its own disk (G1), then writes the new offset in one record write with the state, the counts, and the open message: the newest marker read and whether its turn has ended. A new owner carries on from that offset with that context, and reads from the journal any turn text it lacks.

The owner reads the journal:

- every 2 seconds while the session is starting or working, or a terminal on it is open,
- every 2 seconds after a Stop that left a background agent or shell at work, until a later line shows none at work, since that task's end starts a `<task-notification>` turn (check 10),
- after every send, until a prompt with the send's marker is read, or the send's outcome is settled as "Sends" says, and after a manual task's first prompt, until its `UserPromptSubmit` is read or 2 minutes pass, after which the card shows the prompt as unconfirmed and the reads stop,
- once after every wake, and once before every pause, stop or kill.

A send the script refuses, and a Hand back while no terminal is open, each read the journal once first. Otherwise it reads nothing. Every `vims exec` keeps a workspace awake, and so does an open attach (check 5), so a read on an idle session with nothing at work would stop it from ever sleeping. A prompt typed through the card's attach command while Foundry is not reading is seen at the next wake or terminal open, and until then the card shows the newest state read. So is a manual first prompt that lands after its 2 minutes. Such a turn works unseen, and nothing keeps its workspace awake: about 15 minutes after the last exec or attach ends, Vims puts the workspace to sleep and the turn freezes partway until that wake or terminal open (check 2, and see "Risks").

Each read also returns the pane line: `pane <epoch>`, tmux's time of last output for the session's pane (`#{window_activity}`), which stands in for P1's "terminal output" in the stuck timer, or `nopane` when tmux has no such session. A pane that tmux has but cannot be asked about fails the read. The owner finds the pane line after anything a login profile printed, since the script runs under `bash -lc`, and the journal follows it.

What the owner keeps from a line is what P1 and P2 keep from a hook: the state, the prompt count, a question cut short, and for a factory session each turn's final message (P2 G1). The hook has already hidden secrets in each line inside the workspace (below), and the owner reads a factory result line from that hidden text. Every text also passes P2c's rule again on the owner before it reaches a record, an event or a comment, which changes nothing in text already hidden. A pane capture is kept on the owner only, as a holder keeps its scrollback, and never reaches a record.

Vims keeps an exec's output for 7 days, after its workspace is removed too, and any admin of the organisation can read it (check 9). So the hook command and the pane capture apply P2c's rule for secrets inside the workspace, before the owner reads them: every word of 24 or more mixed letters and digits is hidden, a `github.com` pull request link is kept whole, and so is a last line that is exactly one of P2's three result lines (`FACTORY-DONE: <a pull request URL on the project's repo>`, `FACTORY-STOP: needs-info` or `FACTORY-STOP: stuck`), which the owner then reads from the hidden text. The pane capture has no repo, so only the two `FACTORY-STOP` lines stay whole there. A last line that only looks like one is hidden like any other. A live terminal cannot be hidden that way: Vims keeps the end of each attach's output as it keeps any exec's, so what a terminal shows can reach the organisation's admins (see "Risks").

### States and power

A Vims session has P1's states. Power comes from Vims's listing (E7), which the owner reads once per pass for its own workspaces and writes into its record when it changes. In the listing, `paused` with reason `AUTO_SLEEP` is asleep (checks 2 and 5), and `paused` with any other reason is paused, since no check recorded the reason `vims pause` gives. They combine as follows:

| Power | Newest state read | Card shows | Foundry does |
|---|---|---|---|
| running | any | the state | reads the journal as above |
| asleep or paused | idle, waiting for you, finished | the state, and "asleep" | no reads; a step that needs an exec wakes it as "A sleeping workspace" says. Waiting for you stays in Needs you |
| asleep | starting or working | the state, and "asleep" | wakes it through admission, unless its factory run's Stop is asked or the run is stuck. A manual Stop wakes it to kill, as "Ending" says. No resume is spent and nothing is launched again |
| at rest for its gate, paused or asleep | any | "resting for gate" | nothing until the gate ends (P2c V12, "A sleeping workspace") |
| stopped | any | "stopped" | nothing |
| unknown | any | "unknown" | waits, as P2c V11 does for Vims unreachable |

- P1's 10-minute stuck timer counts only while power is running and the journal reads. It is cleared by a hook line or by new pane output. It runs on the owner's own clock, never on a time in a record.
- The journal unreadable for 10 minutes while power is running makes the session stuck.
- **failed** is the tmux session gone, a read's `nopane`, with no `SessionEnd` in the journal. A dropped terminal is not a failure. A factory session that fails is P2c's interruption, and its relaunch is the next `launch:<k>`.
- A manual session that has failed or finished offers **Resume** on its card. Resume is the next `launch:<k>`, with `--resume` and Claude Code's session id from `SessionStart`, or a fresh session, said on the card, when the journal holds no id.
- An attention item raised for a session survives the workspace sleeping. Its action opens the terminal, which wakes the workspace.

### The terminal

Opening a Vims session's terminal, from any machine's page, goes to the session's owner, as P1 relays any terminal it does not own:

1. If power is asleep or paused, the owner asks admission for a wake. With no room, the terminal shows the wait and its reason, and opens when room comes. A build at rest for its gate is not woken; its terminal shows the newest screen captured, if any.
2. The owner seeds the terminal from `tmux capture-pane -p -e -S -10000` and starts a `holder` whose child is `vims exec <workspace> --tty -- <attach script> <session folder> <tmux session> <generation> <machine id> read-only|read-write` (see "The scripts"). The script attaches with `tmux attach-session -t foundry-<session id>`. A manual session attaches read-write. A factory session attaches with `-r`, and without resizing the pane, unless Tom holds its keyboard (E5). Every attach and reattach follows that, during Hand back included.
3. While the terminal is open the owner renews `vims hold <workspace> foundry-view`. When the last viewer leaves, the holder ends, which detaches tmux, and the hold lapses.

A relay that drops while the terminal is open is attached again. The card shows "reconnecting" until it is.

Before any pause, stop or kill, the owner captures the pane once and keeps it, so a stopped or paused session still shows its last screen. A capture that ran and exited with a code other than 0 or 3, exit 1 included, lets the pause, stop or kill go on once without a screen, and the capture is not sent again for that end.

The card's fallback is a command that attaches the same tmux session: `vims exec <name> --tty -- tmux attach-session -r -t foundry-<session id>`, without `-r` on a manual session. Vims has no link that opens a workspace (check 8), so there is no "Open in Vims". The command does not go through Foundry's fence, and the card says so. A relay session's card does not offer `vims shell`, since it attaches Vims.app's own session. A phase 2 card of a headless run still does, since that run has no tmux session of its own. It works only while the workspace runs, since a sleeping one refuses `vims exec`. A factory session's command attaches read-only; typing into a factory session takes **Take over** in Foundry. Every attach in Foundry says on opening that Vims keeps the end of what the terminal shows for 7 days, readable by its organisation's admins (check 9), and the card says the same beside its command.

### Sends

A factory message is P2's line and body (F12). Every message on the relay carries a marker naming its ledger number n. A message with a body names its body file, `body-<n>`. P2's reminder, which has no body, ends its line with `[foundry message <n>]`. One exec, keyed `send:<n>`, takes the line, a NUL and then the body on standard input. It writes the body, when there is one, then types the line with `tmux send-keys -l` and Enter. The script refuses with exit 5 (`EXIT_NOT_READY`) unless the newest state in the journal is idle and the prompt count is the one the send names, as P2's G2 says. A send whose tmux session is gone fails with exit 1 before the guard. It reads the state as a session on a machine reads the same hooks (`sessions/state.rs`), from the newest launch only: from the byte `launch-offset` names, so a Resume or relaunch starts from starting. The prompt count is of the whole journal. A line that holds a newline or another control character is refused with exit 2 before anything is claimed. Every relay exec that carries standard input (launch, prompt and send) passes its byte count as the argument after the session's, and its script reads exactly that many bytes with `head -c`, never up to end of file. Such an exec is sent without `--no-wait`, because on vims 0.1.0 an `exec --no-wait` that carries standard input never starts its command. It still carries its key, and with its `--timeout` it runs to the end even if the call is let go. Its operation is read from the `operation` event the exec streams, and a call that gets no answer finds it by its key, as any other does. A length that is not a number exits 2. Fewer bytes than the length exit 1 and leave nothing typed and no file written. A prompt or send reads its bytes before it claims the prompt or the message, so a read that falls short, or never ends until the exec is killed, leaves nothing claimed, so nothing was typed. A send's length must also end after its line's NUL, and a send with no body must have no bytes after it, or it exits with a failure.

Each message is typed at most once. A send claims message n by making the folder `sent-<n>`, as P2c's `turn-<n>` folders claim a launch, before it writes `body-<n>`, so a send refused as typed already leaves that body alone. A body that cannot be written, or a line that `send-keys -l` could not type, removes the claim. An Enter that fails after the line was typed keeps it. A second attempt at message n exits 7 (`EXIT_SENT_ALREADY`) before the guard, even once its turn has started, and types nothing. Its outcome is settled by the journal, as a lost answer is below.

- A `UserPromptSubmit` line with marker n is message n's turn. Its result is the first Stop after it, and before any later `UserPromptSubmit`, that P1 reads as the end of a turn: no background agent at work, or a last line that is a result line. A `UserPromptSubmit` whose prompt begins `<task-notification>` is not a later prompt: it is message n's turn going on after its background work ended (check 10), as on a machine. It counts as a submitted prompt, as P1 counts it, and only an open turn goes on this way. A Stop with a background agent at work leaves n's turn open, so n's result is the first Stop after the notification that ends it. A Stop with only a background shell at work ends the turn, as P1 reads it on a machine, so a notification after that Stop starts no new result: "acted on once" holds, and when n's Stop had no result line, P2's reminder follows as it would on a machine. When a later prompt comes first, message n has no result. When the Stop that ends n's turn is a `StopFailure`, n's result is its `last_assistant_message` and it carries the `StopFailure`'s `error`, or `unknown` when the line has none, as a factory session on a machine keeps it in `turns/<n>.error` (`docs/claude-code-contract.md`); a Stop's result carries no error. A `StopFailure` with a background agent at work and no result line as its last line is read as a Stop that leaves n's turn open, so its error is not a result. A prompt with no marker that does not begin `<task-notification>` is Tom's, and its Stop is not a factory turn.
- While the factory has the keyboard, a session that is idle with its newest message n left with no result, because a prompt typed outside Foundry cut it short, through the attach command run without `-r`, gets P2's reminder as the next message. Hand back follows the same rule.
- A send whose answer is lost is settled by its key, then by the journal: a prompt with its marker means it landed. A send that exited 7 is settled by the journal the same way. Nothing is sent again until the send is settled. A send whose exec finished and whose marker is not read is waited on, and after `limits.minutes` the run is stuck, as P2c says of an outcome that stays unknown.
- Acting on a result writes the run's events, as on a machine, and the run's events say which message's result was acted on. A new owner reads that from them, so no result is acted on twice across any number of owners. The session's record keeps a copy for display.
- No send goes while Tom has the keyboard.

### Take over

- **Take over** is offered while the run is building and its build is not at rest for its gate. It waits until no send is unsettled, then writes "person" as the keyboard's holder in the session's record and attaches read-write. It may start while a factory turn works. The keyboard's holder carries to the next generation.
- While Tom has the keyboard, and until Hand back has done what it does below, the run is held. No send goes, no result is acted on, the build is not paused for a gate, `limits.minutes` does not count, and a session waiting for him is not made stuck. An attention item, "You hold the keyboard of #N", stays up until Hand back has finished. The run keeps its slot.
- **Hand back** writes "handing back" as the keyboard's holder with its target, the newest message n the factory sent, and the attempt its detach goes under (see "Keys"), and reattaches open terminals read-only. A record the store refuses answers Hand back with "the session could not be stored on this machine; try again" and keeps the keyboard the person's. Only when the session is running does Hand back then detach every client of the session, in a step of its own keyed `detach:<generation>:<machine id>`, which runs the fence's script again (see "Owner and fence"); a session that is not running gets no detach. While the detach runs, the factory reads the keyboard as the person's: it types nothing and acts on no result. Take over is refused with "the keyboard is being handed back" for as long as the holder is "handing back", the detach included, so no read-write client attaches while the detach runs. A detach whose answer is lost is looked up by its key on each pass, and sent again under the same key when Vims never had it. A detach that exits 0 or `EXIT_NOT_OWNER` keeps "handing back"; after `EXIT_NOT_OWNER` this owner stops as an overtaken owner does, and the next generation resumes the "handing back". A detach that Vims refused, one that could not run, one that exits with any other code, or one that Vims ended with no exit code writes "person" back as the keyboard's holder, with a warning naming the session, and, when Hand back is still waiting on it, answers Hand back with "the session's terminals could not be detached, so the keyboard stays yours; try Hand back again" and the reason. After a detach that Vims refused or that could not run, a Hand back of a running session within 30 s writes nothing, sends no detach, and is answered the same way with that reason. The run stays held, under every rule of the hold, and the target carries to the next generation. The factory waits until the session is idle and looks at the newest message n it sent. When n's result has been read and not yet acted on, it is acted on now: a result line moves the run, and none gets P2's reminder. When n has no result, because Tom's prompt came before it, the factory sends P2's reminder as the next message. When n's result was acted on before Take over, nothing is sent. Hand back is the only thing that acts on n's result or sends that reminder while the run is held, and a reminder it sent does not become a new target. Then it writes "factory", the hold ends, and the run carries on, the reminder's own rules included. A Stop of Tom's prompts is never read as a result.
- Any holder that resumes a "handing back", a new lease holder or the same one after a restart, settles the stored target before anything but its own detach (below), from the run's events and the reminder's `send` key. When the target's result was acted on, or the reminder was sent, it writes "factory" at once. It waits for idle only when the target still needs one of the two. A reminder whose send is uncertain is settled as "Sends" says, and while Hand back waits on it `limits.minutes` counts again, so the run is stuck when it runs out. The reminder is never sent twice. Before it settles the target, an owner that restarts with a "handing back" of a running session in its record, and its own detach entry in that record's `attempts`, settles that detach, by its key from the recorded attempt. While the detach is still running it waits. When the newest detach exited 0 or `EXIT_NOT_OWNER`, it keeps "handing back". When the detach failed, with another exit code or with no exit code, it writes "person" back with a warning and the keyboard is the person's again. When no detach ran under the recorded attempt, it runs the detach itself under that attempt and follows it as Hand back does. A new lease holder holds no detach entry of its own and runs no detach: its fence detached every client.

### Ending

- **Stop on a manual session** ends that session in two execs, as "The terminal" says: one keyed `capture:<k>` captures the pane, piped through the hider (see "Hooks and the journal"), and then one keyed `kill:<k>` runs `tmux kill-session`. The kill does not capture. The capture takes the visible screen only and hides it best effort (see "Risks"). A kill that finds the tmux session ended already succeeds. The session shows finished once `SessionEnd` or the tmux session's end is read. The workspace stays. On a sleeping workspace the capture and kill need a wake, as "A sleeping workspace" says, and Stop shows as pending until it is done.
- **Stop on a factory run** follows P2c V7. When power is running, the session is captured and killed as above first. When it is not running, nothing is woken, and V7's `vims stop` ends its compute.
- **Archive of a manual workspace** checks the checkout for uncommitted or unpushed work, and more than P1's archive does. The check script lists uncommitted files, untracked ones included, and checked-out submodules, in the checkout and in every other worktree of it (`git worktree list`); each commit not on a remote, from the session's branch, HEAD, every local branch and each other worktree's HEAD; and every stash entry. It exits 6 (`EXIT_WORK_FOUND`) when it found any, and prints `clean` otherwise. It reads more than P1's because a Vims archive is `vims remove --in-use`, which destroys the whole workspace, so another branch, a stash or another worktree's edits would be lost silently. P1's archive removes only a worktree and keeps the clone's branches and stashes. The check needs the workspace running, so it asks admission for a wake. With no room, or with work found, it offers **Archive anyway**, which skips the check and needs no wake. Archive is carried to the workspace's owner, as P1 carries any archive, and waits while the owner is offline. The owner first writes "removal asked" in `host_workspace`, then sends `vims remove --in-use`, keyed by P2c's `remove` step, under P2c's rules for a lost answer and for a refusal tried again under the next attempt. The removal ends everything in the workspace, a session and any launch or prompt sent before the mark included, so it needs no kill and no wake. While the mark stands, the owner takes no other action on the workspace: no wake, no attach or reconnect, no journal read, no Resume, launch or prompt. After a restart, an owner that finds the mark finishes the removal first. The card shows the workspace archived once Vims says it is gone.
- A manual workspace is never removed by a timer. The pool card lists each one with its age and power.

## Records and sync

- **`host_session`**, keyed by session id, generation and owner machine: the workspace, the project, manual or factory with its run, the state, when it entered that state, the journal offset, the prompt count, each step's k, the attempt a step goes on under after a refusal (see "Keys"), the newest ledger number sent and a copy of the newest acted on, who holds the keyboard (factory, person or handing back) with Hand back's target message, the open message (see "Hooks and the journal"), the workspace's power, and the pane's last output time for display. Only its writer writes it, and only after its fence passed or to record its fence's failure (see "Owner and fence").
- **`host_workspace`**, keyed by workspace id and its one owner machine, for a manual workspace: its Vims id and name, project, branch, template source key and vCPU, its power, and whether removal is asked. A factory workspace stays in its run's `host_run`, which gains each workspace's vCPU and the run's turn mode (see "Factory sessions on the relay").
- Ids are P2c's version 5 UUIDs, so a card keeps one id across generations. The board shows the newest generation. Within one generation, a record without a failure, then the lower machine id.
- Turn texts are kept as P2's G1 keeps them, on the owning machine. A new owner that lacks one reads it from the journal, waking the workspace through admission when it must.
- Both records come with a new protocol, `HOST_SESSIONS_SINCE`, and follow P2's G7: never sent to a peer on an older protocol. When phase 4 is built, it takes `PROTOCOL + 1` from main as `HOST_SESSIONS_SINCE`, as P5 takes its own number. Protocol 11 is `HOST_GATES_SINCE` (#707), and P5 and P6 expect the numbers after it, so P2e's rules name its constants, `HOST_SESSIONS_SINCE` and `RELAY_TURNS_SINCE`, never a number. Manual tasks on Vims are refused unless every machine in the machine list speaks `HOST_SESSIONS_SINCE`. While any of these records exists, every machine stays on `HOST_SESSIONS_SINCE`, as P2c's operating rule for protocol 8 says. A machine that speaks `HOST_SESSIONS_SINCE` on a link for the first time asks that peer for these records from zero, as P2c's `host_run` catch-up does.

## Admission

One count, across every project and every kind of Foundry workspace on Vims, decides whether a create or a start may be sent. It replaces P2c's count per project, which reads one repo's `host_run` records (`factory/mod.rs`) and sizes them with that project's templates (`vims/worker/pacing.rs`).

What counts:

| Workspace | Counts |
|---|---|
| A create or a start sent and not yet settled by its key, whatever the listing says | yes |
| Running | yes |
| Paused by Foundry, once the pause is done | no |
| Asleep, as Vims lists it | no |
| Stopped, once the stop is done | no |
| Power unknown | as it last counted |

- Each workspace's vCPU is recorded when its create is sent, from its template as `vims templates show` gives it. A record made before this spec is sized from its template, as P2c does today.
- The acting coordinator decides. It holds the `vims` token (P2c "Before it starts") and reads power for the whole account in its one Vims listing per pass. A manual create, a wake and a factory step ask it for room. Each workspace counts once: by its grant until the create or start it allows is sent, then by that call until it is settled, then by its power. A grant whose call it has not seen sent lapses after 60 seconds.
- `vcpu_limit` is Foundry's own admission limit: it caps the vCPU of what Foundry runs. Vims does not refuse a create or a start past its vCPU quota (check 7), so nothing else does. A workspace made outside Foundry is not counted. In a split fleet each side can grant all the room it sees; once their records meet, nothing more is granted until the count is back under the limit. A refusal Vims does give, for credit or a member's limit, is a wait, never a failure, as P2c V10 says. The pool card's "Vims full" says what waits.
- Room goes in this order: wakes (P2c's, and of a working session), gates, resumes and feedback rounds, terminal opens, manual creates, then claims.
- Since Vims enforces no quota, the table is Foundry's own rule. A paused or asleep workspace does not count because it runs nothing: a sleep freezes its processes (check 2).

## Manual tasks on Vims

The New task box offers **on: Vims** for a project whose repo is on GitHub and that has a template set in its host setting, on a machine that holds the `vims` token. The project's factory switch can be on or off.

- Start writes the `host_workspace` record, then makes a workspace from the project's build template, fetches, makes the branch as P1 does from the typed name and base, runs `provision`, and launches one session, with the first prompt when there is one.
- A `provision` that fails leaves the workspace usable and raises P1's "Setup failed" item.
- The workspace's GitHub access is Vims's own token for the workspace owner (P2c V4). Foundry sends no token.
- No room means the task waits in P1's wait queue with Vims's reason.
- The card shows the session's state, the workspace's power, "model: Vims" and the branch.

## Factory sessions on the relay

A run built on Vims has its build session become a relay session. P2c changes in these places only:

- **V15 is replaced for relay runs.** `start_session` launches as "Launch" says, and `send` is "Sends". `turn(session, n)` is message n's result from the journal. `end_sessions` is Stop's kill. The supervisor, turn folders and result files stay for headless runs only.
- **Turn mode per run.** `host:vims` gains `relay`, off until phase 5 ships. A claim records the run's turn mode in its `host_run` and in its claim marker, `<!-- foundry:claim <run id> vims relay -->`, so a new holder whose `host_run` lags still knows it before it sends a turn. Relay turns come with a new protocol, `RELAY_TURNS_SINCE`, since a phase 4 build speaks `HOST_SESSIONS_SINCE` and cannot run them. When phase 5 is built, it takes `PROTOCOL + 1` from main as `RELAY_TURNS_SINCE`, so it is above `HOST_SESSIONS_SINCE`. Turning `relay` on is refused unless every machine in the machine list speaks `RELAY_TURNS_SINCE`. While `relay` is on, or any relay run has not ended, `pr-open` included, a machine below `RELAY_TURNS_SINCE` is not added and every machine stays on `RELAY_TURNS_SINCE`. Once the `relay` setting is retired, relay is the only mode and `RELAY_TURNS_SINCE` stays the floor. From `RELAY_TURNS_SINCE` the claim parser (`factory/github/write.rs`) reads an optional third word as the turn mode: `relay`, or none for headless. A build below `RELAY_TURNS_SINCE` reads the claim as another factory's and leaves it alone, which that floor makes moot. The run keeps its mode through every round, resume, feedback round and lease change. Turning `relay` off sends new claims back to headless turns and lets relay runs finish. The supervisor and the `relay` setting are deleted together, once 10 relay runs meet the exit criterion and no headless run is left that has not ended, `pr-open` included, since it can still take a feedback round.
- **States come from hooks.** A session waiting for a person makes the run stuck at once, as P2 makes a waiting factory session on a machine, unless the run is held by Take over or Hand back.
- **The lease holder owns the session** (E4). A new holder fences first, then reads the journal from the stored offset.
- **Pause for the gate** (P2c V12) reads the journal and captures the pane, then pauses. A build already at rest for its gate needs no pause ("A sleeping workspace"). A wake reads the journal before anything is sent.
- The gate, quota waits, stuck and removal are unchanged.

## Board and Machines

- **A Vims run's card** in phase 2 is built from the run's status, as a "Waiting for merge" card is built from its run today. It sits in its step's lane and shows the workspace's name, its power, what the run waits on, and the `vims shell` command, since the headless run has no tmux session of its own. Power reaches it as a field of `LiveRun.host`, read by the coordinator in its one Vims listing per pass and added with `#[serde(default)]`, so no protocol changes. From phase 4 on, a relay session's card is the session's own.
- **A gate's card** shows what the run's events hold of the gate's output.
- **The Vims pool card** on Machines sits after the machines. It shows vCPU in use against `vcpu_limit`, each workspace with its project, role, age and power, the number of sessions, and any wait Vims gave, with "Vims has room" or "Vims full" in the style of a machine's "Has room" and "Full". Until phase 3 records vCPU, it sums vCPU from the templates.
- Nothing on a Vims card reads the workspace through `vims exec`. Only an open terminal and the journal reads above do.

## To check before the plan is written

Each check that fails stops the plan, and this spec is revised. Each makes a workspace of the gate template or the build template, and spends a few cents.

| # | Assumption | Why it matters |
|---|---|---|
| 1 | tmux is in the declared base (P2c V13), or can join it in the next base change | E1. Adding it is a new base and needs a free base slot |
| 2 | A tmux session started by a non-TTY `vims exec` keeps running after that exec ends, past the resume window, past an hour, and across `vims pause`, idle sleep and `vims start`. Its journal is whole after each. `tmux display -p '#{window_activity}'` gives the pane's last output time | E1, E6, the stuck timer |
| 3 | `vims exec --tty` of the attach script gives a working terminal from a PTY Foundry owns: keys, resize, bracketed paste, colour, and a clean detach that leaves tmux running. A read-only attach does not resize the pane. `detach-client -s` ends another client's attach. The exec is not cut at 3,600 seconds | "The terminal", "Owner and fence" |
| 4 | Interactive `claude` as root, with `--settings` and Tom's Vims profile, starts with no prompt: with `--dangerously-skip-permissions` for a factory session, and asking for permissions for a manual one. It runs `/factory-build` from a typed line and fires every hook P1 maps, alongside the profile's own hooks. `UserPromptSubmit`'s input holds the prompt's text, and the hook command can pull the marker and the other journal fields out of each hook's input with what the base has | E3, E8, "Launch", "Sends". P2c check 4 covered `claude -p` only, and P1 check 4 saw root refuse the flag on another Linux host |
| 5 | An open `vims exec --tty`, and a `vims exec` every 2 seconds, each either keep a workspace awake or do not. With neither and no hold, a workspace whose session is idle sleeps. `vims hold` alone keeps a working session awake. Vims takes an exec every 2 seconds for an hour with no rate limit; if it does not, one streaming `tail -f` from the offset replaces the poll. If an exec keeps a workspace awake, the once-per-pass read of an idle session is dropped, and a prompt typed through Vims's apps is seen at the next wake or terminal open | E6, "Hooks and the journal" |
| 6 | `tmux send-keys -l` and `paste-buffer -p` through a keyed non-TTY exec each reach Claude Code once, as typed input, over 20 sends, also when sent at once after `SessionStart` | "Sends", "Launch" |
| 7 | A workspace paused with `vims pause`, and one asleep, each free their vCPU for a create or a start | "Admission" |
| 8 | **Open in Vims** has a URL that opens the workspace in Vims.app or the portal, and from there a terminal reaches `foundry-<session id>` | The card's fallback. Without one, only the attach command is shown |
| 9 | How long Vims keeps the output of `vims exec`, in `operation logs` or anywhere else, and who can read it | "Hooks and the journal". If it outlives the workspace or reaches anyone but its owner, the workspace hides secrets before they are read |
| 10 | When a turn goes on after a background agent ends, Claude Code fires no `UserPromptSubmit` | "Sends". Otherwise the carried-on turn would read as a prompt of Tom's |

## What the checks have found so far

Run on 2026-12-01, from a Mac, in throwaway workspaces of the gate template `tc-supplier-portal-v2-gate` (4 vCPU, 8 GiB, on the declared base `ubuntu #9`), all removed since. Claude Code was v2.1.331. Where Vims's own source settles a question, the file is cited from `Care-Vicinity/cv-workspaces` at commit `ac36b4bbe5811791f7991a78fa6990587645ceb8`.

| Check | Result |
|---|---|
| 1 | **Passes.** `tmux 3.4` is at `/usr/bin/tmux` in the gate template. `jq`, `python3` and `flock`, which the hook command uses, are there too. Not tried: the build template, which rests on the same declared base (P2c check 14) |
| 2 | **Passes.** A tmux session made by a non-TTY `vims exec` running `tmux new-session -d` was still there after that exec ended, after the 2-minute resume window, 84 minutes later, after the workspace slept on its own (`paused`, `AUTO_SLEEP`) and woke with `vims start`, and after `vims pause` and `vims start`. A loop in it that appended the time to a file every 30 seconds left 167 whole lines, with gaps of 53 to 55 seconds only where the workspace slept, so a sleep freezes the session's processes and does not end them. `tmux display -p '#{window_activity}'` gives the pane's last output as epoch seconds |
| 3 | **Passes.** From a PTY on the Mac, `vims exec <workspace> --tty -- tmux attach-session -t <session>` worked as a terminal. Typed keys ran (`echo typed-$((6*7))` printed `typed-42`), colour reached the client, a resize to 100x30 reached tmux (100x29, as tmux's status line takes a row), and a bracketed paste reached the program in the pane with its `ESC[200~` and `ESC[201~` intact. The attach stayed up for 66 minutes, past 3,600 seconds. A second client, `attach-session -r -f ignore-size` at 60x20, left the pane at 100x29, and a line typed into it did not run. `tmux detach-client -s <session>` from a non-TTY exec ended both attaches, each `vims exec --tty` exited, and the tmux session stayed. The PTY came from Python's `pty` module. Not tried: an attach cut by the network and attached again |
| 4 | **Passes in part.** Interactive `claude` as root in tmux stopped at two dialogs that `claude -p` never shows: approval of the four MCP servers in the repo's `.mcp.json`, and the Bypass Permissions warning. With `enableAllProjectMcpServers: true` and `skipDangerousModePermissionPrompt: true` in the `--settings` file beside the hooks, it started with no prompt. A `/factory-build <repo>#<N> <path>` line typed with `send-keys` loaded the skill from the Vims profile, the skill read the body file outside the checkout, and the Stop hook's message ended with the result line. The skill stopped stuck only because the workspace's GitHub login cannot see this repo. `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `Notification`, `Stop`, `SubagentStop` and `SessionEnd` each wrote a journal line through Foundry's hook beside the profile's own hooks. `UserPromptSubmit`'s input holds the prompt's text, and the hook command pulled the marker and the other fields out with `jq`. A manual session without `--dangerously-skip-permissions` runs in the profile's own permission mode, which is auto mode: it ran a `touch` without asking. With `--permission-mode default` it asked, and a `Notification` of type `permission_prompt` reached the journal. The banner read "API Usage Billing". Breaks "Launch", which must write the two settings, and E8, which must say whether a manual session takes the profile's mode or `default` |
| 5 | **Passes in part.** Idle sleep comes 15 minutes after the last command ends: the workspace whose last command ended at 14:35:53 was `paused`, `AUTO_SLEEP` at 14:51. Vims's code defaults to 30 minutes (`autoSleepIdleMilliseconds`, `platform/host-daemon/DEPLOYMENT.md`), so this deployment sets 15. An open `vims exec --tty` kept a workspace awake for 66 minutes with its pane quiet. An exec every 2 seconds kept one awake for an hour: 993 execs in 61 minutes, one about every 3.7 seconds counting each exec's own time, none refused and no rate limit. With neither and no hold, the workspace slept. `vims hold`, renewed each minute with no exec, kept one awake for 18 minutes past its last command, 3 minutes past the window. A running command keeping a workspace in use matches Vims's own tests (`platform/control-plane/test/idle-use.test.ts`). So the spec's rule for this case applies: the once-per-pass read of an idle session is dropped. Breaks "Hooks and the journal". Not tried: a hold left to lapse mid-turn |
| 6 | **Passes.** 20 sends to one interactive session, each through a non-TTY exec with its own `--idempotency-key`: ten typed with `tmux send-keys -l` and Enter, ten loaded with `tmux load-buffer -` from standard input and pasted with `paste-buffer -p`. Each `[foundry message <n>]` marker was in the journal exactly once, 1 to 20, and the replies were `ok1` to `ok20`. A send fired the moment `SessionStart` was in the journal arrived once, by either method |
| 7 | **Fails.** With one workspace asleep from idleness and one running, a third was made. That says nothing about room, because Vims refused nothing past the quota. `vims start` of the sleeping one and a fourth `vims new` both succeeded, so four 4-vCPU workspaces ran at once, 16 vCPU against the 8 vCPU `limit` that `vims quota show` reports, whose `actual` still read 0 (P2c check 12). So whether a pause frees vCPU cannot be seen, and Vims is no backstop for the count. Breaks "Admission", which says Vims refuses what does not fit: `vcpu_limit` is the only ceiling, and a split fleet that grants twice is not caught. Not tried: what Vims does at a credit or spending limit |
| 8 | **Fails.** Vims.app follows one link only, `vims://settings/github` ("no other link is followed", `platform/console/src/electron/main.ts`), and the portal holds sign-in, billing and shared threads, not workspaces (`PRODUCT.md`). No URL opens a workspace or its terminal. Breaks "The terminal": the card's fallback is the attach command alone |
| 9 | **Fails the spec's condition.** Vims keeps an exec's output for 7 days after the exec ends (`EXEC_RETENTION_MILLISECONDS`, `platform/control-plane/src/control-plane/shared.ts`), and the exec's actor or any admin of the organisation may read it (`mayStreamOperation`, `platform/control-plane/src/control-plane/operations.ts`). Seen here: `vims operation show` still gave a finished exec's `outputTailBase64` 95 minutes after it ran, once its workspace was removed. `vims operation logs` of that finished exec was refused (`HTTP 412: the command exited 0`), so a finished exec's output comes from `operation show`. So the rule in "Hooks and the journal" applies: the hook command and the pane capture hide secrets inside the workspace before they are read |
| 10 | **Fails.** When a background agent or a background shell ends, Claude Code fires `UserPromptSubmit` with no marker and carries the turn on to another Stop. That prompt begins `<task-notification>`. Breaks "Sends": its rule that a later `UserPromptSubmit` leaves message n with no result reads this as a prompt of Tom's. The journal needs a field for a prompt that begins `<task-notification>`, and "Sends" must read it as the same turn going on |

## Cut

Each phase ships on its own and is useful alone.

1. **The checks.** Half a day.
2. **Vims run cards and the pool card.** Board card from status, power in `LiveRun.host`, gate output, pool card, `vims shell`. No protocol change.
3. **Admission.** One account-wide count, the vCPU in each record, the coordinator's grants, the order of room.
4. **Manual tasks on Vims.** Owner and fence, keys, launch, journal, states and power, the terminal, Resume, Stop, archive. Protocol `HOST_SESSIONS_SINCE`.
5. **Factory sessions on the relay.** Turn mode per run, the claim parser's third word, sends tied to the ledger, Take over and Hand back, the lease holder as owner. Protocol `RELAY_TURNS_SINCE`. Deletes the supervisor once 10 runs meet the exit criterion and no headless run is left.

## Later: overflow

Overflow is specified in [P2f: Overflow](P2f-overflow.md). Its entry condition below, that the Factory view has shown a project waiting for machine room while a run slot was free, was dropped on 2026-12-08, when the supplier portal sat idle on Vims with machines free. Of the rules below, P2f keeps the last three as O4, O5 and O6. It replaces the first: the web shows a project one Factory switch, which writes the project's pause when it is turned off, and an Overflow to Vims switch beside it, which is off or on.

Overflow lets one project build on machines or on Vims, whichever has room. It gets its own short spec when both hold: a project has a template, works on both hosts and acts as the same GitHub login on each; and the Factory view has shown that project waiting for machine room while a run slot was free. That spec keeps these rules:

- A project's factory on/off and pause stay as they are. Overflow adds a choice of host beside them, with no "off" of its own, at a new protocol.
- The host is chosen at the claim and kept for the whole run, every round included.
- A Vims run's gate keeps P2c V6: a fresh closed-egress workspace with no credential, at the pull request's head.
- A lost Vims create is settled, and its workspace removed, before the work goes anywhere else.

## Tests

- The fake Vims host (P2c "Testing") gains tmux: a session that a launch starts once, that outlives its exec, that survives pause and start, that a kill ends, and whose clients a detach ends. It keeps a journal that hook events append to, the `owner` file, and a pane output time.
- Tests of the journal:
  - whole lines read by offset, a half-written last line left for the next read, and a new owner carrying on from the newest generation's offset with nothing applied twice
  - reads every 2 seconds while working and not at all while idle with nothing at work and no terminal open, once after a wake, once before a pause, stop or kill, and after a send until its marker is read; and no read at all of an idle session with nothing at work and no terminal open, so it sleeps after Vims's window
  - a Stop with only a background shell at work, read every 2 seconds and kept awake until the `<task-notification>` turn that follows is read as working, and that turn's Stop with nothing at work ending the reads
  - a prompt typed through the attach command while Foundry is not reading, and a manual first prompt that lands after its 2 minutes, each read at the next wake or terminal open, with no read in between
  - a `UserPromptSubmit` beginning `<task-notification>` after message n's Stop with a background agent at work, read as message n's turn going on and counted as a prompt, with n's result the Stop that ends it; after a Stop with only a background shell at work, n's turn ended at that Stop, and the notification's Stop is no second result
  - Vims's `paused` with `AUTO_SLEEP` read as asleep, and with any other reason as paused
  - a send refused by the script, and a Hand back while no terminal is open, each reading the journal once first
  - a manual first prompt whose `UserPromptSubmit` never comes, shown unconfirmed after 2 minutes with the reads stopped
  - a `<task-notification>` prompt whose text holds `[foundry message 5]`, which carries no marker and settles no send
  - a last line `FACTORY-DONE:` with a URL that is not the project's pull request, hidden like any other line
  - the hook command and the pane capture each hiding a word of 24 or more mixed letters and digits, the hook in a Stop's message, keeping a `github.com` pull request link and the result line whole, before the owner reads the line
  - a `PermissionRequest` whose tool input holds a word of 24 or more mixed letters and digits, written to the journal with that word hidden
  - a manual session's settings with `enableAllProjectMcpServers` and no permission flag, and a factory session's with `skipDangerousModePermissionPrompt` and the `PermissionRequest` refusal
  - a journal line that holds a prompt's marker and never the prompt's text
  - turn texts stored on the owner's disk before the offset is written, and the offset written in one record write with the state, the counts and the open message
- Tests of state and power:
  - each row of the table in "States and power"
  - a working session whose workspace sleeps, woken through admission with no resume spent and no second launch, and the same with its factory run's Stop asked, which does not wake it, while a manual Stop wakes it to kill
  - pane output with no hook line for 12 minutes, not stuck; no output and no hook line for 10 minutes while running, stuck; and a sleeping workspace never stuck
  - a tmux session gone with no `SessionEnd`: a manual session failed with Resume offered, a factory session an interruption relaunched under the next `launch:<k>`
  - Resume with Claude Code's session id, and with none, which starts a fresh session and says so
  - a send, a fence and a Resume on an asleep idle workspace, each waking it through admission first; none of a factory run's steps woken once its Stop is asked; a manual Stop and a Resume after it each waking the workspace
  - a build that falls asleep idle with its result read, gated with no pause sent; and a lease change and a terminal open during its gate, neither of which wakes it, with the fence sent on the first pass after the gate ends
- Tests of ownership:
  - an older owner's send, attach and kill each refused by the fence after a newer generation wrote `owner`
  - two lease holders on the same generation in a split fleet: the first fence passes, the second fails under its own key, writes no record, and shows the session owned elsewhere; a retry of the first's own key returns its own outcome
  - the first fence of a new session, with no folder and no `owner`, passing; a launch before any fence refused
  - the same owner's fence, same generation and same machine, passing again and detaching every client again, while another machine's fence on that generation still fails
  - a machine without the `vims` token not offered on: Vims
  - a manual session whose owner is offline, shown unreachable with its attach command while its tmux session runs on
  - a new lease holder settling by key a step the old one sent before its record synced, before its fence
- Tests of the session:
  - a launch sent twice, or whose answer is lost, which starts one tmux session
  - a launch that fails before it makes the tmux session: a manual session failed with the output, a factory run stuck with no resume and no second launch
  - a manual launch without `--dangerously-skip-permissions`, and a factory launch with it
  - a first prompt passed on standard input and never as an argument
  - a first prompt refused with exit 5 while the session is starting, working or waiting for a person, and typed on a later pass once it is idle; a first prompt or a send whose tmux session is gone failing with exit 1
  - a first prompt or message n tried again after its claim: exit 7, nothing typed, settled by the journal; a load, paste or line that typed nothing leaving no claim
  - a launch writing the journal's size to `launch-offset`, and the guard reading the state from the newest launch only, with the prompt count of the whole journal
  - a read cut at `READ_LIMIT` and then at the end of its line, a line longer than the limit read whole, and the pane line found after a login profile's banner
  - a Stop as a `capture:<k>` and then a `kill:<k>`, with nothing captured by the kill
  - an archive check that finds a commit on another local branch, a stash entry, and uncommitted files in another worktree
  - a send whose answer is lost, settled by its marker in the journal and not sent again; a send whose marker never comes, stuck after `limits.minutes`; a send refused while the count has risen; a prompt with no marker not taken as a factory turn
  - P2's reminder carrying `[foundry message <n>]` and its Stop read as message n's result
  - a Stop with a background agent at work not read as a result, unless its last line is a result line
  - a result acted on once across a lease change, read from the run's events
  - message n's prompt followed by Tom's prompt before any Stop: n has no result, and Tom's Stop is not read as one; with the factory holding the keyboard and the session idle, P2's reminder sent once
  - a new owner taking over between message n's prompt and its Stop, which reads n's Stop as its result from the open message in the record
  - a build asleep idle before its run reached its gate, not taken as at rest for its gate
  - a journal line for `SessionStart` holding the session id, and one for `SessionEnd` holding its reason
  - a terminal opened on a sleeping workspace that asks admission, waits with Vims's reason when there is no room, and attaches once there is; a build at rest for its gate not woken and showing its newest captured screen
  - a manual session's terminal read-write on open and on reconnect, and a factory session's read-only unless Tom holds its keyboard
  - the card's attach command holding `tmux attach-session -r` for a factory session and no `-r` for a manual one
  - the notice that Vims keeps 7 days of a terminal's output for its organisation's admins, shown on a terminal's open, on a reconnect, on Hand back's reattach, and on the card beside its attach command
  - a terminal dropped and attached again with no second launch, and the hold let go when the last viewer leaves
  - Take over not offered while the build is at rest for its gate; Take over waiting for an unsettled send; during the hold no send, no gate pause, no limit clock, no stuck while waiting, an item up, and no result acted on; the hold carried to a new lease holder
  - Hand back detaching every client and reattaching read-only, a reconnect during it read-only too, a session waiting for a person during it not made stuck, Hand back's target carried to a new lease holder, which writes "factory" at once when the target's result was acted on or its reminder was sent, and waits for idle otherwise, and the factory acting with the run held, its limit clock stopped and no gate pause until Hand back has acted or sent the reminder; with message n's result read during the hold and not acted on, acted on once the session is idle; with n's result acted on before Take over, nothing sent; with n cut short by Tom's prompt and no result, P2's reminder sent as the next message; and a Stop of Tom's prompt with a result line never acted on
  - manual Stop leaving the workspace, and pending on a sleeping workspace until its wake; factory Stop on a paused workspace not waking it
  - archive asking a wake for its check and refusing on unpushed work; Archive anyway removing a sleeping workspace with no wake; any archive writing "removal asked" and then removing with `vims remove --in-use`, with no kill; a launch sent just before the mark ended by the removal; while the mark stands no wake, attach, reconnect, journal read, Resume, launch or prompt; archive waiting while the owner is offline; an owner restarted with the mark finishing the removal first; and a refused removal tried again under the next attempt
  - a holder restarted in the same generation during Hand back, which finishes it from the stored target; and Hand back waiting on an uncertain reminder, with `limits.minutes` counting until the run is stuck and no second reminder sent
- Tests of admission:
  - each row of the table in "Admission"
  - a manual create and a factory claim in one pass, with room for one, where the claim waits
  - two projects overflowing to Vims whose templates differ in size, counted by each workspace's own vCPU
  - a workspace in Vims's listing with no Foundry record, not counted against `vcpu_limit`
  - a workspace counted once: by its grant, then by its sent call until settled, then by its power; and a grant whose call is never sent dropped after 60 seconds
  - a start accepted by Vims and not yet settled, counted while the listing still shows the workspace asleep
  - power unknown, counted as it last counted
  - a refusal for credit or a member's limit from Vims while Foundry's count shows room, read as a wait; and a split fleet whose two sides each grant, after which no grant is given until the count is back under the limit
- Turn mode: a claim with `relay` on recorded as relay in `host_run` and the claim marker, and kept through a resume, a feedback round and a lease change; a new holder with no `host_run` reading the mode from the marker; the parser reading `vims relay` and `vims` alike as host `vims`, with the turn mode from the third word; `relay` turned off with a relay run in flight, which finishes on the relay while the next claim is headless.
- The P2c tests that take an issue to `pr-open`, send a failed gate back and kill the coordinator mid-build run again with relay sessions.
- Protocol: a link below `HOST_SESSIONS_SINCE` that carries no `host_session` or `host_workspace` record; manual Vims tasks refused while any machine is below `HOST_SESSIONS_SINCE`; `relay` refused while any machine is below `RELAY_TURNS_SINCE`; and a machine below `RELAY_TURNS_SINCE` not added while `relay` is on with no relay run, or while a relay run is at `pr-open`.
- Board and Machines: a phase 2 Vims run card in each lane with each power, read by an older peer without the field; the pool card's room line at and under the limit; and no exec sent by any card but an open terminal.
- One `#[ignore]` contract test, run with `FOUNDRY_VIMS_CONTRACT=1`, launches Claude Code in tmux in a real workspace, attaches, reads one hook line, detaches, and removes the workspace. It spends credit and one model call.

## Risks

- **A relay adds a hop to every keystroke.** Typing goes browser, machine, Vims, workspace. Check 3 saw no lag worth noting. If a person does notice it, the terminal stays watchable. For a manual session, the card's attach command, run in a terminal on their own machine, is the way to type. For a factory session, typing goes through **Take over**, which the lag does not change.
- **Two ways to run a factory turn live for a while.** Turn mode is per run, so each run uses one. Phase 5 deletes the supervisor.
- **Hooks in a profile Foundry does not own.** Tom's Vims profile has hooks of its own. Check 4 shows they sit beside Foundry's. A profile change that drops `--settings` hooks leaves sessions with no new lines, and stuck after 10 minutes, which is the loud failure wanted.
- **What a terminal shows reaches Vims's admins.** Vims keeps the end of every exec's output for 7 days, an attach's included, and the organisation's admins can read it (check 9). The journal and captures are hidden inside the workspace; a live terminal cannot be. Secrets the agent prints on screen are visible to them. The capture before a stop, pause or kill runs with nobody watching and no warning, and a word the program inside the pane breaks across rows itself, such as a diff row Claude Code continues with a leading `+`, is not hidden.
- **The fallback skips the fence.** The attach command reaches the session without Foundry. For a factory session it is read-only; Foundry's way to type is **Take over**. A person who drops `-r` and types anyway is outside Foundry's rules, and the send guard's prompt count is what catches it.
- **A turn Foundry did not see start can freeze.** A prompt typed through the attach command, or a manual first prompt that lands after its 2 minutes, starts a turn Foundry is not reading. Nothing keeps the workspace awake for it, so about 15 minutes after the last exec or attach ends, Vims puts the workspace to sleep and the turn freezes partway. The card shows the newest state read until the next wake or terminal open.
- **A manual session's permission mode is the profile's.** Foundry gives a manual session no permission flag (E8), so it runs as root in the workspace in whatever mode Tom's Vims profile sets. Today that is auto mode. A profile set to bypass permissions would run every call of every manual session unasked, and Foundry would not notice.
- **Credit while nobody watches.** E6 lets workspaces sleep, but a session that works for hours spends credit for hours, and so does one whose background shell never ends, such as a dev server, since Foundry reads it while the shell runs. The pool card shows every workspace and its age. A spending view waits on Vims reporting spend.

## Review history

Version 2 answered the first review: one table of what counts against the quota, workspace power kept apart from session state, a fence in the workspace for every owner change, Take over and Hand back defined, manual sessions keeping their permission prompts, keys for every new step, the factory's switch to the relay made per run, and overflow moved to a later spec with its rules. Version 3 answered the second review:

- the fence and its key carry the owner's machine id, so an equal generation from another machine fails, and records are written only after the fence;
- any step that needs an exec wakes a sleeping workspace first, and an idle sleep with the result read counts as the gate's rest;
- every factory message carries a marker, the reminder included, and the journal holds the marker and never the prompt;
- Hand back acts only on the factory's own unacted result;
- `launch:<k>` rises for Resume and for an interruption;
- power reaches admission from the coordinator's listing, and a start counts until it is settled;
- a run's turn mode is also in its claim marker.

Version 4 answered the third review:

- a factory message's result must come before any later prompt, and Hand back sends P2's reminder when Tom's prompt cut the message short;
- the journal keeps `SessionStart`'s session id and `SessionEnd`'s reason;
- only a factory run's Stop stops wakes, so a manual Stop and a Resume still wake;
- a build at rest for its gate, paused or asleep, is woken by nothing until the gate ends;
- the first fence passes on a missing `owner`, a manual workspace's first record still comes before its create, and a new owner settles the old one's unsettled steps;
- the claim parser reads `relay` as a third word;
- a workspace counts once against the quota;
- which result was acted on is read from the run's events.

Version 5 answered the fourth review:

- a manual Stop wakes a session found asleep mid-work, as "Ending" says;
- the hold lasts until Hand back has acted or sent the reminder;
- a new owner looks up by key every step the old one could have sent, so a removal that landed before its record synced ends the handoff;
- a build is at rest for its gate only while its run waits for or is in its gate;
- the reminder also follows a factory turn cut short through Vims's own apps;
- the record keeps the open message, and the journal keeps background tasks' kinds;
- whether the workspace hides secrets before a read waits on check 9;
- relay turns take `RELAY_TURNS_SINCE`, since a phase 4 build speaks `HOST_SESSIONS_SINCE` and cannot run them.

Version 6 answered the fifth review:

- Archive and Reattach of a manual workspace are granted one at a time by the acting coordinator, and an archive passes its fence again before it sends the removal;
- "handing back" keeps every rule of the hold, attaches read-only, and keeps its target across a lease change;
- `RELAY_TURNS_SINCE` stays the floor while `relay` is on or any relay run has not ended, and after the setting is retired.

Version 7 answered the sixth review:

- the archive's second fence is gone: the coordinator holds its archive grant until the workspace is gone and numbers no Reattach meanwhile, the removal follows the owner-checked kill, and Archive anyway stays without a wake;
- a manual session's terminal is read-write; only a factory session's is read-only;
- a new holder finishes a Hand back from its stored target before it waits for anything.

Version 8 answered the seventh review:

- the archive grant is the "removal asked" mark, so a new coordinator holds it, and once a removal is sent the grant holds until Vims settles it;
- Archive anyway on a running workspace ends the session first, and a session already ended needs no kill;
- any holder resuming a Hand back, after a restart in the same generation too, finishes it from the stored target.

Version 9 answered the eighth review:

- a Reattach withdraws an archive grant whose owner is offline and has sent no removal;
- `limits.minutes` counts while Hand back waits on an uncertain reminder.

Version 10 answered the ninth review:

- an owner confirms its archive grant with the acting coordinator just before it sends a removal, so a withdrawn grant sends none.

Version 11 answered the tenth review by taking machinery out. The archive grant, its withdrawal and its confirmation are gone. An archive is final once asked, every Reattach is refused until the workspace is gone, and if the owner goes offline the coordinator sends the same removal under the same key.

Version 12 answered the eleventh review. Only the acting coordinator removes a manual workspace, the same machine that numbers a Reattach, so it orders the two. The owner only asks, by a mark that counts on the newest generation's record alone, and an overtaken owner can neither ask nor remove.

Version 13 answered the twelfth review. The coordinator seals the workspace's `owner` file before it removes it, so the order of an archive and a Reattach is decided in one place in the workspace, across coordinator changes and splits alike. A pending archive shows as Archiving and refuses anything that would start work.

Version 14 answered the thirteenth review by cutting "Reattach here". Six rounds went to ordering an archive against a Reattach, and each answer added machinery. A manual workspace now keeps one owner for its life, the machine that made it. While that machine is offline its session runs on in tmux, and its card shows unreachable with its fallbacks, as P1 shows any offline machine's sessions. Archive is the owner's alone, so it is ordered on one machine, and the seal, the coordinator's removal and the Archiving state are gone. Moving a manual workspace to another machine is left to a later change.

Version 15 answered the fourteenth review: the owner writes "removal asked" before its kill, settles any launch or prompt already sent, and after a restart finishes an archive it finds marked before anything else.

Version 16 answered the fifteenth review: an archive writes its mark and then removes the workspace with `vims remove --in-use`, which ends everything in it, so it needs no kill and nothing to settle first, and while the mark stands nothing else touches the workspace.

Version 17 applied the results of the checks, run on 2026-12-01 ("What the checks have found so far"):

- launch uses the settings file a session on a machine gets, which clears the MCP approval and bypass dialogs, and a manual session takes the profile's permission mode, not the prompts version 2 gave it (check 4);
- the once-per-pass read of an idle session is gone, since any exec keeps a workspace awake (check 5);
- `vcpu_limit` is the only ceiling, since Vims enforces no vCPU quota, and a paused or asleep workspace does not count by Foundry's own rule (check 7);
- there is no "Open in Vims"; the card's fallback is the attach command (check 8);
- the hook command and pane capture hide secrets inside the workspace, and a live terminal's exposure to Vims's admins is a named risk (check 9);
- a prompt beginning `<task-notification>` is the same turn going on, not a prompt of Tom's (check 10).

Version 18 answered the council's review of version 17:

- the hook hides secrets first and the owner reads the result line from that hidden text, one order only;
- `vcpu_limit` caps what Foundry runs, a workspace made outside Foundry is not counted, and a split fleet's double grant is stated as it happens; a paused or asleep workspace is left out because it runs nothing (check 2), not because check 7 showed it;
- a `<task-notification>` prompt is read as on a machine: it counts as a prompt and continues only an open turn, and a shell-only Stop ends the turn as P1 reads it;
- Vims's `AUTO_SLEEP` is asleep and `USER_PAUSED` is paused;
- a refused send and a Hand back with no viewer each read the journal once, and a manual task's first prompt is read until its `UserPromptSubmit` is;
- the journal keeps a `PermissionRequest`'s tool and input, hidden like the rest;
- the attach command works only on a running workspace, attaches a factory session read-only, and every attach says what Vims keeps.

Version 19 answered the second review of the revision: a manual first prompt is read for at most 2 minutes; only a last line that is exactly P2's result line is kept whole; a `<task-notification>` prompt carries no marker; input outside Foundry is named as the attach command run without `-r`; and check 7's result no longer reads as showing that sleep freed room. It then named P2's three result lines exactly, and the latency risk no longer sends a factory session's typing through the read-only attach command. A review of its pull request then added: a session is read and kept awake while a background task its newest Stop left is at work; a turn Foundry did not see start, which freezes when the workspace sleeps, and a manual session's permission mode coming from the profile are named as risks; `paused` with any reason but `AUTO_SLEEP` is paused, since no check recorded the reason `vims pause` gives; only Foundry's own attaches show the retention notice, which the card shows beside its command; and tests for these, for a `PermissionRequest`'s hidden input, for the card command's `-r`, and for a workspace made outside Foundry.

Once #804 built the relay scripts (`factory/vims/relay/scripts.rs`), the spec took in where they differ from version 19, so the later tasks read what the code does: the same owner's fence passes again; a Stop is a capture and then a kill, and the kill no longer captures; a read is bounded at `READ_LIMIT` and its pane line found after a login profile's output; the first prompt waits until the session is idle and answers exit 5 when it is not; the first prompt and each message are claimed and typed at most once, exit 7 for a second attempt; the journal line keeps Claude Code's hook field names; the launch writes `launch-offset`, and the state is read from the newest launch; the archive check also counts every local branch, each stash entry and every other worktree; and the scripts' exit codes are listed in "The scripts".

Once #1125 made Hand back's detach a keyed step of its own, the spec took in what the code does: the detach is keyed `detach:<generation>:<machine id>`, every Hand back writes its attempt with "handing back", and each new detach goes under an attempt above the earlier ones; a failed detach gives the keyboard back to the person; and an owner that restarts in the same generation settles its own detach, waiting while it runs, before it settles the stored target. That replaces version 7's "before it waits for anything" for that owner; a new lease holder still settles the target first.
