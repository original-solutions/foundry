# P2e Vims pool implementation plan

**Goal:** every Vims session is a session like any other: a card on the board with its state from hooks, a terminal that opens live in Foundry, attention items, Stop and archive. Machines shows Vims as one pool card. A project on GitHub with a template takes a manual task on Vims from the New task box, and factory builds on Vims move from P2c's headless turns to the same interactive sessions.

**Architecture:** Claude Code runs interactively in a tmux session inside the Vims workspace. Its hooks append to a journal there. The session's owner, a fleet machine, reads the journal by offset through `vims exec` and applies each line as P1 applies a hook. The owner fences the workspace before it acts, so an older owner can do nothing once a newer one has fenced. What the owner learns goes into `host_session` and `host_workspace` factory records, which every machine syncs and sends to its UI, so the board, attention items and carried calls work from any machine. Everything new for a relay session lives in `crates/foundryd/src/factory/vims/relay/`, beside P2c's Vims client. Admission becomes one count that the acting coordinator grants.

**Tech stack:** as P1 and P2. Rust with tokio, axum, rusqlite, serde. The scripts the workspace runs are bash, with `tmux`, `flock` and `python3`, which check 1 found in the declared base. Web: React, Tailwind, Radix, TanStack Query and Router.

**Spec:** [P2e-vims-pool.md](P2e-vims-pool.md), on top of [P2c-vims-host.md](P2c-vims-host.md). Each task names the spec sections it builds. The builder reads both.

**How this plan is executed:** each task is one GitHub issue on `original-solutions/foundry`, filed with the `factory-issue` skill and built by the factory. Every issue is linked to the issues it depends on. The plan gives each task its files, what it produces and its tests, and leaves the code to the builder, which works test-first. Where a task's tests name a spec test, the issue copies that bullet from the spec's "Tests" section.

The phases follow the spec's "Cut" and E10. Phases 2, 3 and 4 are filed together. Phase 5's issues are filed without `factory:ready`. Tom readies them once a manual Vims task has run for a day through a sleep and a wake (the third part of the exit criterion), so the relay is proven with him watching before unattended runs depend on it.

## Global constraints

- P1's, P2's and P2c's constraints still hold. Every age and wait uses the sleep-counting clock (`clock.rs`), and tests move a `FakeClock`.
- No rule names a protocol number. Code and tests use `HOST_SESSIONS_SINCE` and `RELAY_TURNS_SINCE`. The task that adds each constant sets it to `PROTOCOL + 1` as `main` has it on the day it is built, and raises `PROTOCOL` to it. P5 and P6 take their own numbers the same way (`skills-plan.md`).
- Every `vims exec` that changes a session or a manual workspace is keyed, with P2c's rules for a lost answer and a refused call. A session's steps are keyed `foundry:<session id>:<step>:<attempt>` (the spec's "Keys"), with the spec's steps: `fence:<generation>:<machine id>`, `launch:<k>`, `prompt`, `send:<n>`, `capture:<k>`, `kill:<k>`, `wake:<k>`. A manual workspace's steps (`create`, `fetch`, `branch`, `provision`, `check:<k>`, `remove`) are keyed `foundry:<workspace id>:<step>:<attempt>`. A journal read changes nothing and goes unkeyed through `Vims::run`. A terminal's attach is an unkeyed `vims exec --tty` run as a holder's child.
- Every script Foundry runs in the workspace for a session, except the fence, takes the caller's generation and machine id and checks them against `owner` under one `flock`. A record of a session is written only after its generation's fence passed, or to record that fence's failure, which never outranks a record without a failure on the same generation.
- A prompt, a message body and a pasted buffer reach the workspace on standard input. They are never an argument.
- Text from a workspace reaches a record, an event or a comment only after it has been hidden twice: by the hider inside the workspace, and again on the owner by P2c's rule (`factory/text.rs`). A pane capture stays on the owner's disk and never reaches a record.
- Nothing on a card reads a workspace through `vims exec`. Only an open terminal and the journal reads of "Hooks and the journal" do. A Vims workspace is matched to a listing entry by its Vims id, never by its name (P2c V8).
- Timings from the spec: journal reads every 2 seconds while they run, a manual first prompt read for at most 2 minutes, stuck after 10 minutes with no hook line and no pane output while power is running, a journal unreadable for 10 minutes makes the session stuck, a room grant lapses after 60 seconds.
- No test calls Vims or spends model calls, except the contract test of task 19. It runs with `FOUNDRY_VIMS_CONTRACT=1`, `FOUNDRY_VIMS_TEMPLATE` and `FOUNDRY_VIMS_TOKEN`. Its pull request pastes the run, or says the run is owed and uses `Refs #N`, not `Closes #N`, as the skills plan's rule says.
- The workspace scripts are tested by running them with `bash` against a temporary folder, as `factory/vims/turns/tests.rs` runs P2c's. A tool the test machine may lack (`tmux`, `flock`) is a stub script on `PATH`, as that file's `FAKE_CLAUDE` is.
- Edit only the files your task names, plus `crates/foundryd/tests/comment_baseline.txt`. When two tasks with no dependency between them name one file, each edits its own function or block named in the task and appends its tests in a `mod` block named for its subject. A task that adds a field, a variant or a prop also fixes every full literal, exhaustive match and pass-through the compiler or type check then breaks. The lists below name the ones known today. One found outside the list may be fixed in place, with only that change in that file, and the pull request names it.
- The gate is the one in `AGENTS.md`.

## Review focus

The conditions most likely to hurt in use. Each has a test in the task named.

1. A second Claude Code in one workspace: a launch sent twice, a lost answer retried, or a reconnect that launches instead of attaching. The launch script refuses when the tmux session exists, and attach never launches (tasks 8, 13 and 16).
2. An older owner that has not heard it lost, typing or sending after a newer one fenced, including two lease holders on one generation in a split fleet (tasks 8 and 13).
3. A result acted on twice, or a prompt of Tom's read as a factory turn: a `<task-notification>` prompt that quotes a marker, a Stop with only a background shell at work, a lease change between a message's prompt and its Stop (tasks 10 and 21).
4. A workspace that never sleeps because Foundry keeps reading it, which spends credit for hours. No read of an idle session with nothing at work and no terminal open (task 11).
5. A secret that leaves the workspace in an exec's output, which Vims keeps for 7 days. The hider runs before the owner reads, and a line that only looks like a result line is hidden too (task 9).

## File structure

```
crates/foundry-proto/src/
  factory.rs                         Power, OnHost, HostSession, ManualWorkspace, Keyboard,
                                     VimsSettings.relay, VimsRun.turn_mode
  messages.rs                        HOST_SESSIONS_SINCE, RELAY_TURNS_SINCE, UiMessage::HostRecords
crates/foundryd/src/
  factory/vims/
    mod.rs, cli.rs, fake.rs          the trait gains list(); the fake gains tmux, journal, owner
    answer.rs                        the listing's answer, and power read from it
    admission.rs                     the account-wide count and the order of room (pure)
    worker/pacing.rs                 asks the acting coordinator for room
    worker/relay.rs                  start_session, send, turn and end_sessions for relay runs
    relay/
      mod.rs                         the relay service: every session this machine owns
      keys.rs                        session and manual workspace keys and ids
      scripts.rs                     fence, launch, prompt, send, attach, capture, kill, read, check
      hook.rs                        the hooks file, the journal append and the hider
      journal.rs                     lines to state, counts, the open message, results (pure)
      schedule.rs                    when to read, and what power and state do (pure)
      owner.rs                       one session's owner: fence, launch, reads, wakes, stuck
      manual.rs                      a manual task's start
      terminal.rs                    open, seed, attach, hold, reconnect
      ending.rs                      Stop, Resume, archive
      sends.rs                       factory messages with markers, tied to the ledger
      keyboard.rs                    Take over and Hand back
  coordinator.rs                     room grants; the relay floor
  attention.rs                       items for relay sessions
  api/carry.rs                       relay sessions' calls carried to their owner
  sessions/claude.rs                 settings built around any hook command
  store/factory.rs                   reads of host_session and host_workspace
  sync/factory.rs                    the new kinds on HOST_SESSIONS_SINCE links, catch-up from zero
  factory/github/write.rs            the claim's third word
  fixtures/vims/list.json            a real `vims ls --json` answer
  fixtures/vims/hooks/*.json         real hook inputs, one per kind
crates/foundryd/tests/
  fleet/vims_manual.rs               a manual task on the fake host
  fleet/factory/vims_relay.rs        P2c's fleet runs again on relay sessions
  vims_contract.rs                   one more ignored test
web/src/
  HostRunCard.tsx, VimsPool.tsx      a Vims run's card, the pool card
  lanes.ts, Board.tsx, Machines.tsx, Composer.tsx, launch.ts, useFleet.ts,
  TerminalPane.tsx, TerminalHeader.tsx, Utilisation.tsx
```

`HostWorkspace` is already the name of `FactoryStatus.to_remove`'s item, so the record the spec calls `host_workspace` is `ManualWorkspace` in Rust and keeps `host_workspace` as its kind. `vims::room::Ask` exists, so admission's ask is `RoomAsk`. A relay session's folder is the spec's `/root/.foundry/<session id>/`. P2c's headless turns keep `/workspace/.foundry`.

## Tasks

Dependencies are in brackets. Tasks with no dependency between them can build at the same time.

### Phase 2: Vims run cards and the pool card

#### 1. Power from one Vims listing per pass

- **Spec:** E7, "States and power" (how `paused` reads), "Board and Machines".
- **Files:** `crates/foundry-proto/src/factory.rs`, `web/src/generated/wire.ts`, `crates/foundryd/src/factory/vims/{mod,cli,fake,answer,worker}.rs`, `crates/foundryd/src/factory/vims/worker/{pacing,ends}.rs`, `crates/foundryd/src/factory/worker.rs` (`HostPlace` and its constructors), `crates/foundryd/src/fixtures/vims/list.json`, `crates/foundryd/src/factory/mod.rs`, `crates/foundryd/src/factory/pass.rs`, `crates/foundryd/tests/fleet/coordinator.rs` (a `RunOnHost` literal).
- **Produces:**
  - `Power::{Running, Paused, Asleep, Stopped, Unknown}`. `paused` with reason `AUTO_SLEEP` is `Asleep`; `paused` with any other reason is `Paused`.
  - `trait Vims` gains `list() -> Vec<Listed>` over `vims ls --json`, with `Listed { vims_id, name, power, created }`. `FakeVims` answers it.
  - The lease holder of a Vims project lists the account once per pass, and a machine shares that answer across its projects in the pass. This is the spec's "one Vims listing per pass"; the holder lists, since it holds the token and writes the run's status.
  - `RunOnHost` gains `power: Option<Power>` and `workspaces: Vec<OnHost>`, `OnHost { name, role, vcpu, power, created }`, both `#[serde(default)]`. `vcpu` is the workspace's recorded vCPU (#723), or its template's size for a record without it. They reach `pass.rs` through `HostPlace`, which gains the same two fields. `HostWorkspace`, the item of `FactoryStatus.to_remove`, gains `on_host: Option<OnHost>`, so a stuck run's stopped workspace and one still to be removed keep their role, age and power. No protocol changes.
- **Tests:** the fixture parses, and each listed state maps to its power. A pass with two Vims projects lists once. A listed workspace matched by Vims id when its name differs. A `LiveRun` written with the new fields parses with the reader as it stood before them, and one without them parses now. The pass fills power for a run whose workspace is in the listing and `Unknown` for one that is not.

#### 2. Vims run cards on the board [1]

- **Spec:** "Board and Machines" (a Vims run's card, a gate's card), "The terminal" (the phase 2 card keeps `vims shell`).
- **Files:** `web/src/lanes.ts`, `web/src/lanes.test.ts`, `web/src/Board.tsx`, `web/src/Board.test.tsx`, `web/src/HostRunCard.tsx`, `web/src/HostRunCard.test.tsx`, `web/src/api.ts`.
- **Produces:** a live run with `host` gets a card in its step's lane, as `openPrs` puts a `pr-open` run in review today. The card shows the workspace's name, its power, what the run waits on, and `vims shell <workspace>` with a copy button. A run in its gate, or back from a failed one, shows the gate's output tail from its run events (`GET /api/factory/runs/{id}`).
- **Tests:** a Vims run card in each lane with each power, and one from an older peer with no power shown as unknown. The card sends no request to the workspace.

#### 3. The Vims pool card [1]

- **Spec:** "Board and Machines" (the pool card), "What the pool means".
- **Files:** `web/src/VimsPool.tsx`, `web/src/VimsPool.test.tsx`, `web/src/Machines.tsx`, `web/src/Machines.test.tsx`, `web/src/App.tsx` (passes the factory statuses and settings to `MachinesPage`).
- **Produces:** after the machine cards, one Vims card when Vims is on. It reads the factory statuses every machine already has, so it needs no new route: the `OnHost` entries of every live run, and the `on_host` of each `to_remove` item. It shows vCPU in use against `host:vims.vcpu_limit`, each workspace with its project, role, age and power, the number of sessions, any wait Vims gave, and "Vims has room" or "Vims full" in `RoomLine`'s style. A stuck run's stopped workspace shows as stopped.
- **Tests:** the room line at the limit and under it; a workspace asleep or paused not counted in use; two projects' workspaces on one card; no card while Vims is off.

### Phase 3: Admission

#723, merged, already counts every Vims project's workspaces against one `vcpu_limit` and records each workspace's vCPU (`runs_elsewhere`, `store::host_runs_beside`). #744, filed, bounds that read and blocks nothing here. Phase 3 moves the decision to the acting coordinator, counts by power, and orders the room.

#### 4. The admission count [1]

- **Spec:** "Admission".
- **Files:** `crates/foundryd/src/factory/vims/admission.rs`, `crates/foundryd/src/factory/vims/mod.rs` (registers it).
- **Produces:** a pure function from the asks, the grants, the sent calls, every Foundry workspace with its vCPU and last power, `vcpu_limit` and the time, to the grants to give: `admit(asks, grants, sent, workspaces, vcpu_limit, now)`. A sent call is `Sent { key, workspace, vcpu, settled }`, and `sent` holds settled calls too, until their grant would have lapsed. A settled call counts nothing itself and only retires its grant. Like any call in `sent`, it also stops its key from being granted again while it is there. Without it, a wake that settles inside 60 seconds would count twice, once by its grant and once by its `Running` power. `RoomAsk { key, kind, vcpu }`, with `kind` one of `Wake`, `Gate`, `Resume`, `Feedback`, `TerminalOpen`, `ManualCreate`, `Claim`, and room given in that order. A workspace counts once: by its grant until its call is sent, then by that call until it is settled, then by its power. A grant whose call is not seen sent lapses after 60 seconds. A workspace with no Foundry record is not counted.
- **Tests:** the spec's "Tests of admission", except the split fleet and the refusal, which are task 5's. A `ManualCreate` ask and a `Claim` ask with room for one, where the claim waits. A wake whose call settled inside 60 seconds, counted once by its power and not by its grant too. An ask whose key has a settled call in `sent`, not granted, and granted once that call is gone and its grant has lapsed.

#### 5. Room granted by the acting coordinator [1, 4]

- **Spec:** "Admission", P2c V10.
- **Files:** `crates/foundryd/src/coordinator.rs` (a `grants` block), `crates/foundryd/src/api/factory.rs` (the room route), `crates/foundryd/src/api/carry.rs` (the route carried to the acting coordinator), `crates/foundryd/src/factory/vims/admission.rs` (the asker), `crates/foundryd/src/factory/vims/worker.rs` (`Room` carries the grant), `crates/foundryd/src/factory/vims/worker/pacing.rs`, `crates/foundryd/src/factory/vims/worker/tests.rs` (its `Room` literals), `crates/foundryd/src/factory/mod.rs`, `crates/foundryd/tests/fleet/factory/mod.rs`.
- **Produces:** the acting coordinator holds the asks it receives, lists the account once per pass and grants by task 4. `admission::Asker::ask(RoomAsk) -> Granted | Waiting(reason)` is the one call every Vims step makes for room, here and in tasks 13, 14, 16 and 17. It sends a carried call keyed by the step's key, and a later call sees the grant. `pacing.rs` asks instead of counting itself. An acting coordinator whose build has no room route, or that cannot be reached, gives no grant, so the step waits with the reason shown. It never fails. A lease holder on a build before this task still counts for itself, as #723 does. A refusal for credit or a member's limit is a wait, as P2c V10 says. The asker passes `admit` every call it sent, as a `Sent` whose `settled` says whether it has settled, for at least `GRANT_LAPSE` (60 seconds) after its grant. It drops a settled call once `GRANT_LAPSE` has passed since its grant, so a later ask with the same key can be granted.
- **Tests:** a coordinator change that drops the asks, after which the steps ask again and are granted once. A split fleet whose two sides each grant, after which nothing is granted until the count is back under the limit. A refusal from Vims while the count shows room, read as a wait. A coordinator on a build without the route, which leaves every Vims step waiting with its reason. A settled call kept until `GRANT_LAPSE` has passed since its grant and then dropped, after which an ask with the same key is granted.

### Phase 4: Manual tasks on Vims

#### 6. Session types and `HOST_SESSIONS_SINCE` [1]

- **Spec:** "Records and sync", "Owner and fence".
- **Files:** `crates/foundry-proto/src/factory.rs`, `crates/foundry-proto/src/messages.rs`, `crates/foundry-proto/src/wire_ts.rs` (a `HostRecords` sample in `sent()`), `web/src/generated/wire.ts`, `crates/foundryd/src/store/factory.rs` (its match over every `FactoryBody`), `crates/foundryd/src/api/tests.rs` (its three matches over every `UiMessage`, which ignore `HostRecords` as they ignore `Held`).
- **Produces:**
  - `HOST_SESSIONS_SINCE`.
  - `FactoryBody::HostSession(HostSession)`, kind `host_session`, keyed by session id, generation and owner machine. It holds every field the spec's `host_session` lists, and what the card must show: `since`, when it entered its state, `stop_pending`, `prompt_unconfirmed`, `fresh_resume`, and `failure: Option<String>`, a failed launch's hidden output.
  - `FactoryBody::ManualWorkspace(ManualWorkspace)`, kind `host_workspace`, keyed by workspace id and owner machine. It holds its Vims id and name, project, branch, source key, vCPU, power, `created`, `setup_failed`, `removal_asked` and `removed`.
  - `Keyboard::{Factory, Person, HandingBack { target: u64 }}`. Both kinds' `since()` is `HOST_SESSIONS_SINCE`.
  - `UiMessage::HostRecords { protocol, sessions: Vec<HostSession>, workspaces: Vec<ManualWorkspace> }`, with both types exported to TypeScript.
- **Tests:** a JSON round trip for each type, `since()` of each new kind, and each key.

#### 7. Session records on the link and in the store [6]

- **Spec:** "Records and sync".
- **Files:** `crates/foundryd/src/sync/factory.rs`, `crates/foundryd/src/sync/link.rs`, `crates/foundryd/src/store/factory.rs`, `crates/foundryd/src/store/tests.rs`, `crates/foundryd/tests/fleet/sync.rs`.
- **Produces:** the two kinds go only on links at `HOST_SESSIONS_SINCE`. A machine that first speaks `HOST_SESSIONS_SINCE` on a link asks that peer for them from zero, as `CATCH_UP_SINCE` does for `host_run`. `Store::host_sessions()`, `newest_host_session(session)`, `manual_workspaces()`. The refusal of task 14 uses `SharedSettings::behind` with `HOST_SESSIONS_SINCE`, as it stands.
- **Tests:** the spec's protocol bullets for `HOST_SESSIONS_SINCE`. A record written by a machine that is not its owner is refused. The store reads the newest generation of a session.

#### 8. Scripts in the workspace

- **Spec:** "Owner and fence", "Keys", "Launch", "Sends" (the guard), "The terminal" (attach and capture), "Ending" (kill, the archive check), E8.
- **Files:** `crates/foundryd/src/factory/vims/relay/mod.rs` (registers every module in the file structure's `relay/`, each a stub file that its own task fills), `crates/foundryd/src/factory/vims/relay/{keys,scripts}.rs`, `crates/foundryd/src/factory/vims/relay/scripts/tests.rs`, `crates/foundryd/src/factory/vims/mod.rs` (registers `relay`).
- **Produces:**
  - `keys.rs`: the keys of the global constraints. A manual workspace's id is a random `WorkspaceId`, minted when the create is asked and written in `host_workspace` before the create is sent. Its session's id is a version 5 UUID of the workspace id and the word `session`, in P2c's namespace (`vims/ids.rs`), so it stays the same across Resume and generations.
  - Each script as text and as an `Exec`. `fence` makes the folder, writes `owner` only for a higher generation, or for the first owner, and detaches every client. `launch` refuses when the tmux session exists, writes the hooks file it is given on standard input and starts `tmux new-session -d -s foundry-<session id> -x 200 -y 50 -c <checkout>` with Claude Code's command line: `--settings`, the model, `--resume <id>` when given, for a factory session `--dangerously-skip-permissions` and the effort, then any further arguments its caller gives (task 21's `--plugin-dir`). A manual session gets no permission flag and no further arguments.
  - `prompt` loads standard input with `load-buffer -` and pastes it with `paste-buffer -p` and Enter. `send` writes the body, then types the line with `send-keys -l` and Enter, and refuses unless the journal's newest state is idle and its prompt count is the one given.
  - `attach` (read-only or not), `capture` (`capture-pane -p -e -S -10000`), `kill`, `read` (`tail -c +<offset>` of the journal and the pane's `window_activity`), and `check` (uncommitted and unpushed work, as P1's archive check reads it).
  - Every script but `fence` refuses a caller that does not match `owner`.
- **Tests:** an older owner's send, attach and kill refused after a newer generation wrote `owner`. Two fences on one generation from two machines: the first passes, the second fails. The first fence with no folder passes, and a launch before any fence is refused. A launch run twice starts one tmux session. A launch that fails before it makes the session leaves none. A manual launch without `--dangerously-skip-permissions` and a factory launch with it. The prompt never appears in the script's arguments. A send refused while the count has risen.

#### 9. The hook command and the hider [8]

- **Spec:** "Launch" (the settings file), "Hooks and the journal".
- **Files:** `crates/foundryd/src/sessions/claude.rs` (the two settings builders only), `crates/foundryd/src/factory/vims/relay/hook.rs`, `crates/foundryd/src/factory/vims/relay/hook/tests.rs`, `crates/foundryd/src/factory/vims/relay/scripts.rs` (`capture` pipes through the hider), `crates/foundryd/src/fixtures/vims/hooks/*.json`.
- **Produces:** `claude.rs` builds both settings files around any hook command, and `settings_json` and `factory_settings_json` call that with today's post command, unchanged. `hook.rs` gives the hider and the journal append, both `python3` programs. The hider hides every word of 24 or more mixed letters and digits, keeps a `github.com` pull request link whole, and keeps a last line whole only when it is exactly one of P2's three result lines on the project's repo. The append, under `flock`, writes one line with only the fields the spec lists, passed through the hider, and for a `UserPromptSubmit` the marker its prompt names and whether it begins `<task-notification>`. Such a prompt is classified first and carries no marker. The line's fields are a `JournalLine` struct in `hook.rs`, with serde names, that the append writes and task 10 reads.
- **Tests:** the spec's journal bullets on hiding, for the hook (a Stop's message, a `PermissionRequest`'s input, a fake `FACTORY-DONE:` line) and for the pane capture; on the settings files; on a line holding a marker and never the prompt's text; on `SessionStart`'s id and `SessionEnd`'s reason; and on a `<task-notification>` prompt that quotes `[foundry message 5]`. The programs run on the hook fixtures. `settings_json`'s output is unchanged for a machine session.

This task follows skills task 1 (#732's code) and skills task 5 if their pull requests are open, since both edit `sessions/claude.rs`'s settings JSON.

#### 10. The journal [6, 9]

Task 9's append fixes the journal line's fields and their names. This task reads them as task 9 writes them.

- **Spec:** "Hooks and the journal", "Sends" (what a turn and its result are), P1 D6.
- **Files:** `crates/foundryd/src/factory/vims/relay/journal.rs`, `crates/foundryd/src/factory/vims/relay/journal/tests.rs`.
- **Produces:** a pure reader. From an offset and the bytes read, it applies whole lines only, through `sessions/state.rs`'s `Hook` and `next_state`, and returns the new offset, state, prompt count, open message and any result of message n. A `<task-notification>` prompt continues an open turn and counts as a prompt. A Stop with a background agent at work leaves the turn open. A Stop with only a background shell at work ends it. A prompt with no marker is Tom's, and its Stop is no result.
- **Tests:** the spec's journal bullets on whole lines and offsets, on `<task-notification>` turns, on background agents and shells, and the session bullets on message n's result, on Tom's prompt before n's Stop, and on a new owner that carries on from the open message.

#### 11. When to read, and what power and state do [10]

- **Spec:** "Hooks and the journal" (when the owner reads), "States and power", "A sleeping workspace".
- **Files:** `crates/foundryd/src/factory/vims/relay/schedule.rs`, `crates/foundryd/src/factory/vims/relay/schedule/tests.rs`.
- **Produces:** a pure function from a session's state, power, open terminals, sends and waits, keyboard holder, gate rest and the clock to what the owner does now: read, wake through admission, capture, nothing, stuck or failed. It holds the stuck timer, which counts only while power is running, and the 2-minute limit of a manual first prompt.
- **Tests:** each row of the table in "States and power". The spec's read-schedule bullets, including no read at all of an idle session with nothing at work and no terminal open. Pane output with no hook line for 12 minutes not stuck, 10 minutes of neither stuck, and a sleeping workspace never stuck. A build asleep idle before its run reached its gate not taken as at rest.

#### 12. The fake Vims host gains tmux [1, 8]

- **Spec:** "Tests" (the fake Vims host).
- **Files:** `crates/foundryd/src/factory/vims/fake.rs`, `crates/foundryd/src/factory/vims/fake/workspace.rs`.
- **Produces:** each fake workspace keeps a tmux session, a journal, an `owner` file, a pane output time, and its clients. It answers task 8's scripts by their step, by the same rules those scripts follow: a launch starts the session once, the session outlives its exec and survives pause and start, a kill ends it, a fence detaches its clients. Tests append hook lines to its journal and move its pane time. It refuses an exec on a workspace that is not running, as Vims does.
- **Tests:** each of those rules, and a lost answer to a launch, looked up by its key, that started one session.

#### 13. The owner of a relay session [5, 7, 9, 11, 12]

- **Spec:** "Owner and fence", "Keys", "A sleeping workspace", "Launch", "Hooks and the journal", "States and power".
- **Files:** `crates/foundryd/src/factory/vims/relay/owner.rs`, `crates/foundryd/src/factory/vims/relay/owner/tests.rs`, `crates/foundryd/src/factory/vims/relay/mod.rs` (the service), `crates/foundryd/src/daemon.rs` (starts the service and hands it to the API), `crates/foundryd/src/api/mod.rs` (`Api.relay: Option<Arc<Relay>>`, `None` until the daemon sets it, as `secrets` is), `crates/foundryd/src/api/factory.rs` (`View.relay`), `crates/foundryd/src/sync/mod.rs` (`Peers::serve_relay(Arc<Relay>)`, kept on `sync::Inner` beside `terminals`).
- **Produces:** a relay service in each daemon that drives every session the machine owns, each one tick every 2 seconds. It lists Vims for power at the factory pass's interval, not every tick. Later tasks reach it through `Api.relay`, `View.relay`, and `sync::Inner` for a terminal another machine opens. The daemon sets `Api.relay` before it clones the API for placing. A tick fences first, launches, sends a manual first prompt once `SessionStart` is read, and reads the journal when task 11 says so. It stores turn texts on its own disk before it writes the offset, state, counts and open message in one record write. It wakes a sleeping workspace through task 5's room, captures the pane before a pause, stop or kill, and turns a gone tmux session with no `SessionEnd` into failed. A launch that fails before it makes the session fails a manual session with the script's output. An owner that hears of a newer generation closes its holders and stops. A new owner settles by key every step the old one could have sent before its fence.
- **Tests:** the spec's ownership bullets, except the offline owner, which is task 18's. Turn texts stored before the offset is written, and the offset written in one record write with the state, the counts and the open message. A working session whose workspace sleeps, woken through admission with no second launch. A tmux session gone with no `SessionEnd`, failed. A failed launch, failed with its output and not sent again. The journal unreadable for 10 minutes while running, stuck.

#### 14. Manual tasks on Vims: start [13]

- **Spec:** "Manual tasks on Vims", "Owner and fence" (the record before the create).
- **Files:** `crates/foundryd/src/factory/vims/relay/manual.rs`, `crates/foundryd/src/api/mod.rs` (`Pick` gains `Vims`, and `create_workspace` sends it to `manual`), `crates/foundryd/src/placement.rs` (the wait queue's Vims reason), `crates/foundryd/src/coordinator.rs` (the `grants` block counts every `host_workspace` against `vcpu_limit`), `crates/foundryd/tests/fleet/vims_manual.rs`, `crates/foundryd/tests/fleet/main.rs` (registers it).
- **Produces:** a create on Vims, offered only for a project that has a template and whose repo is on GitHub, on a machine that holds the `vims` token, and refused while any machine is below `HOST_SESSIONS_SINCE`. It writes `host_workspace`, asks room, makes the workspace from the build template, fetches, makes the branch as P1 does, runs `provision` and launches with the first prompt. A failed `provision` marks the record so task 15 raises "Setup failed", and leaves the workspace usable. No room puts the task in P1's wait queue with Vims's reason.
- **Tests:** each refusal; a create that waits for room and starts when room comes; a failed `provision` marked on the record; a first prompt on standard input.

#### 15. Relay sessions on every machine's UI [7]

- **Spec:** Goal (attention items), "States and power" (an item survives sleep), "Manual tasks on Vims" (Setup failed), "Ending" (archive carried to the owner).
- **Files:** `crates/foundryd/src/api/mod.rs` (the events socket only), `crates/foundryd/src/attention.rs` (a `relay` block), `crates/foundryd/src/api/carry.rs` (the owner of a relay session or manual workspace), `web/src/fleet.ts`, `web/src/fleet.test.ts`, `web/src/useFleet.ts`, `web/src/api.ts`.
- **Produces:** each machine sends `UiMessage::HostRecords` with the newest `host_session` and `host_workspace` records, as it sends factory statuses, and `fleet.ts`'s `apply` keeps them in `FleetState`. Attention items for a relay session come from its record: waiting for you, stuck, failed and "Setup failed", raised on every machine as P1 raises them from session records. A call on a relay session or a manual workspace is carried to its owner, found from the record. `carry.rs` registers these routes, which task 17 serves: `POST /api/sessions/{id}/stop`, `POST /api/sessions/{id}/resume`, and the existing archive route for a manual workspace. A terminal is not a POST and does not go through `carry.rs`: task 16 relays it to the owner through `sync/relay.rs`, as P1 relays any terminal.
- **Tests:** an item raised for a session waiting for you whose workspace is asleep. "Setup failed" from a marked record. A call carried to the owner, and one waiting while the owner is offline. An older peer's UI that receives no `HostRecords`.

#### 16. The terminal [13, 15]

- **Spec:** "The terminal", E5.
- **Files:** `crates/foundryd/src/factory/vims/relay/terminal.rs`, `crates/foundryd/src/terminals.rs`, `crates/foundryd/src/sync/relay.rs`, `crates/foundryd/src/api/terminals.rs`, `web/src/TerminalPane.tsx`, `web/src/TerminalPane.test.tsx`, `web/src/TerminalHeader.tsx`, `web/src/fleet.ts` (`terminalRunning` and `locate` answer for a relay session from its record), `web/src/App.tsx`.
- **Produces:** opening a relay session's terminal from any machine goes to its owner. The owner wakes a sleeping workspace through room, or shows the wait and its reason. It seeds the terminal from `capture`, then starts a holder whose child is `vims exec <workspace> --tty -- <attach script>`, read-write for a manual session and read-only for a factory one unless Tom holds its keyboard. It renews `vims hold <workspace> foundry-view` while a viewer is there and lets it lapse when the last one leaves. A dropped relay is attached again and shows "reconnecting". Every attach shows the notice that Vims keeps the end of what the terminal shows for 7 days, readable by its organisation's admins. A build at rest for its gate is not woken and shows its newest capture.
- **Tests:** the spec's session bullets on the terminal: opening on a sleeping workspace, read-write and read-only on open and on reconnect, the notice on open, reconnect and reattach, a drop with no second launch, and the hold let go.

#### 17. Stop, Resume and archive [13, 15]

- **Spec:** "Ending", "States and power" (Resume).
- **Files:** `crates/foundryd/src/factory/vims/relay/ending.rs`, `crates/foundryd/src/factory/vims/relay/ending/tests.rs`, `crates/foundryd/src/api/mod.rs` (serves `POST /api/sessions/{id}/stop` and `POST /api/sessions/{id}/resume`, and `archive_workspace` sends a manual workspace to `ending`).
- **Produces:** a manual Stop captures and kills, waking a sleeping workspace for it, and shows pending until then. Resume is the next `launch:<k>`, with `--resume` and Claude Code's session id, or a fresh session that the card names. Archive asks room for a wake for its `check`. With no room, or with work found, it offers Archive anyway, which needs no wake. Any archive writes `removal_asked` and then sends `vims remove --in-use` under the workspace's `remove` key. While the mark stands nothing else touches the workspace. An owner restarted with the mark finishes the removal first.
- **Tests:** the spec's session bullets on a manual Stop, Resume and archive, and on a launch sent just before the mark. The factory half of the Stop bullet is task 21's.

#### 18. Manual Vims sessions on the board and in New task [2, 3, 14, 15, 16, 17]

- **Spec:** "Manual tasks on Vims" (the card), "The terminal" (the card's fallback), "States and power" (Resume), "Ending", "Board and Machines", E9.
- **Files:** `web/src/Board.tsx`, `web/src/Board.test.tsx`, `web/src/HostRunCard.tsx`, `web/src/Composer.tsx`, `web/src/Composer.test.tsx`, `web/src/NewTask.tsx`, `web/src/Launchpad.tsx`, `web/src/launch.ts`, `web/src/launch.test.ts`, `web/src/api.ts` (`Placing`, `createWorkspace` and the Stop and Resume calls), `web/src/App.tsx` (passes host records and settings to `Board`, `NewTask` and `Launchpad`, and does not show the first-run page while a manual Vims workspace exists), `web/src/VimsPool.tsx`, `web/src/Utilisation.tsx`.
- **Produces:**
  - A relay session's card, built from its `host_session` record. It shows the state, power, "model: Vims", the branch, and the attach command with the retention notice, and no `vims shell`.
  - Its actions: open the terminal, Stop, Resume, Archive and Archive anyway.
  - Its labels: Stop pending, first prompt unconfirmed, Resume started a fresh session, and a failed launch with its output.
  - The New task box offers "on: Vims" where task 14 allows it.
  - The pool card lists manual workspaces with their age and power.
  - An offline owner's session shows unreachable with its attach command.
  - Utilisation says it leaves Vims sessions out.
- **Tests:** the card's attach command with `-r` for a factory session and without for a manual one. Each action calling its route, and each label from its record field. A machine without the `vims` token not offered "on: Vims". The offline owner's card. Utilisation's note.

#### 19. Contract test [8, 9]

- **Spec:** "Tests" (the contract test).
- **Files:** `crates/foundryd/tests/vims_contract.rs`.
- **Produces:** one more `#[ignore]` test: it fences, launches Claude Code in tmux in a real workspace with task 9's hooks, attaches, reads one hook line, detaches, and removes the workspace. It spends credit and one model call.
- **Tests:** the test itself, run or owed as the global constraints say. The pull request records the Claude Code version and what was seen.

### Phase 5: Factory sessions on the relay

Filed without `factory:ready` (see "How this plan is executed").

#### 20. `RELAY_TURNS_SINCE` and turn mode [6]

- **Spec:** "Factory sessions on the relay" (turn mode).
- **Files:**
  - `crates/foundry-proto/src/messages.rs`, `crates/foundry-proto/src/factory.rs`, `crates/foundry-proto/src/settings.rs` (`VimsSettings` literals), `web/src/generated/wire.ts`;
  - `crates/foundryd/src/factory/github/{mod,write}.rs`, `crates/foundryd/src/factory/runs/{mod,start,resume,feedback}.rs`, `crates/foundryd/src/factory/pass.rs`, `crates/foundryd/src/factory/worker.rs` (the mode passed to `create`), `crates/foundryd/src/factory/vims/worker.rs` (records the mode at create), `crates/foundryd/src/factory/vims/rules.rs`;
  - `crates/foundryd/src/coordinator.rs`, `crates/foundryd/src/join.rs` (`JoinRequest` gains the joining build's protocol, defaulted, read as below `RELAY_TURNS_SINCE` when missing), `crates/foundryd/src/lister.rs`, `crates/foundryd/src/api/factory.rs` (the host settings edit takes `relay`), `crates/foundryd/src/attention.rs` (a `VimsSettings` literal);
  - `crates/foundryd/tests/fleet/coordinator.rs`, `crates/foundryd/tests/fleet/sync.rs` (`VimsRun` literals);
  - `web/src/SettingsIntegrations.tsx`, `web/src/SettingsIntegrations.test.tsx`, `web/src/integrations.ts`, `web/src/integrations.test.ts`, `web/src/api.ts` (`saveVimsHost`).
- **Produces:** `RELAY_TURNS_SINCE`, above `HOST_SESSIONS_SINCE`. `VimsSettings.relay`, `#[serde(default)]`, skipped when false and optional in TypeScript, so a body that omits it is unchanged, and refused on unless every machine speaks `RELAY_TURNS_SINCE`. `VimsRun.turn_mode`. A claim records it in `host_run` and in its marker, `<!-- foundry:claim <run id> vims relay -->`, and `parse_foundry_claim` reads an optional third word. The mode is kept through every round, resume, feedback round and lease change. While `relay` is on, or any relay run has not ended, a machine below `RELAY_TURNS_SINCE` is not added.
- **Tests:** the spec's "Turn mode" bullet and its protocol bullets for `RELAY_TURNS_SINCE`.

#### 21. Factory sessions on the relay [13, 20, skills plan tasks 6 and 10]

- **Spec:** "Factory sessions on the relay", "Sends", "Owner and fence" (the lease holder), "A sleeping workspace" (at rest for the gate), "Ending" (Stop on a factory run), "Take over" (what the hold stops, and Hand back's completion).
- **Files:** `crates/foundryd/src/factory/vims/worker/relay.rs`, `crates/foundryd/src/factory/vims/worker.rs`, `crates/foundryd/src/factory/vims/worker/{pacing,ends,turns}.rs`, `crates/foundryd/src/factory/vims/relay/{sends,owner}.rs`, `crates/foundryd/src/factory/mod.rs` (`VimsWorker::new` takes the relay service), `crates/foundryd/src/factory/vims/worker/tests/relay.rs`, `crates/foundryd/src/factory/vims/worker/tests.rs` (registers it).
- **Produces:**
  - For a relay run, `start_session` launches as task 13 does with the lease generation as the owner's, `send` is a send with its marker, `turn(session, n)` is message n's result from the journal, and `end_sessions` is the kill. Which result was acted on is read from the run's events.
  - A failed launch makes the run stuck with no resume. A gone tmux session is P2c's interruption, relaunched under the next `launch:<k>`. The pause for the gate reads the journal and captures first. A build at rest for its gate is woken by nothing until the gate ends. A factory Stop on a workspace that is not running wakes nothing. A send the script refuses reads the journal once.
  - The hold. A session waiting for a person makes the run stuck only while the keyboard is `Factory`. While it is `Person` or `HandingBack`, the worker sends nothing, acts on no result and pauses no gate, and records the hold as an excused span, so `limits.minutes` stops. While a `HandingBack` reminder's send is uncertain, the span is closed and the clock runs.
  - Hand back's completion, which a new holder or a restart also runs from the stored target: once the session is idle, act on the target's result, or send P2's reminder once, then write `Factory`.
  - The launch gets the skills and lessons a headless Vims turn gets, through the same calls `carry_launch` in `worker/turns.rs` makes (`deliver_now`, `lessons::prepare`, `lessons::write_prompt`), with `--plugin-dir` passed as task 8's further arguments. Headless runs keep P2c's turns.
- **Tests:** the spec's session bullets on sends, markers, the reminder and results across a lease change; its state bullets on a build at rest for its gate; the factory halves of the failed launch, the gone tmux session and Stop; the refused send's one read; the hold's and Hand back's bullets on what the worker does; and a relay launch that carries the same skills and lessons as a headless turn.

#### 22. Take over and Hand back [2, 16, 18, 21]

- **Spec:** "Take over", E5.
- **Files:** `crates/foundryd/src/factory/vims/relay/keyboard.rs`, `crates/foundryd/src/factory/vims/relay/keyboard/tests.rs`, `crates/foundryd/src/factory/vims/relay/terminal.rs` (reattach in the keyboard's mode), `crates/foundryd/src/api/factory.rs` (`POST /api/sessions/{id}/take-over` and `/hand-back`), `crates/foundryd/src/api/carry.rs` (carries both to the owner), `crates/foundryd/src/attention.rs` (the keyboard item), `web/src/api.ts`, `web/src/HostRunCard.tsx`, `web/src/TerminalHeader.tsx`, `web/src/App.tsx`.
- **Produces:** the controls and the record writes. Take over, offered while the run builds and its build is not at rest, waits until no send is unsettled, writes `Person` and reattaches read-write. "You hold the keyboard of #N" stays up until Hand back has finished. Hand back detaches every client, writes `HandingBack` with its target, reads the journal once when no terminal is open, and reattaches open terminals read-only. Task 21's worker does the rest.
- **Tests:** the spec's session bullets on Take over and Hand back that are about the controls, the item, the attach mode and the record; and a Hand back with no terminal open reading the journal once.

#### 23. Fleet tests on the relay [21, 22]

- **Spec:** "Tests" (P2c's fleet tests again).
- **Files:** `crates/foundryd/tests/fleet/factory/vims_relay.rs`, `crates/foundryd/tests/fleet/factory/mod.rs` (registers it).
- **Produces:** P2c's fleet tests that take an issue to `pr-open`, send a failed gate back and kill the coordinator mid-build, run again with relay sessions on the fake host.
- **Tests:** those three, and a split fleet whose two lease holders fence one generation.

## Not factory issues

- **The listing fixture.** One real `vims ls --json` answer with a running, an `AUTO_SLEEP` and a `vims pause`d workspace, read for anything private and saved as `crates/foundryd/src/fixtures/vims/list.json` before task 1 is filed. It also records the reason `vims pause` gives, which no check did.
- **The hook fixtures.** In place under `crates/foundryd/src/fixtures/vims/hooks/`: 15 real hook inputs from Claude Code 2.1.322, one per kind and case, with home paths written as `/root`. They hold a Stop with a background shell running, both kinds of `<task-notification>` prompt, a Stop ending in a result line, a refused `PermissionRequest`, the idle notice, `SessionStart` and `SessionEnd`. They hold no Stop with a subagent still at work and no `permission_prompt` notice; task 9's tests build those two from the captured shapes.
- **The exit criterion.** One manual Vims task for a day through a sleep and a wake, then archived, before phase 5 is readied. Ten relay runs on tc-supplier-portal-v2, with three terminals opened live.
- **Deleting the supervisor and the `relay` setting.** One issue, filed once the ten runs meet the exit criterion and no headless run is left that has not ended.

## Order

```
1 ─┬─ 2
   ├─ 3
   ├─ 4 ── 5
   └─ 6 ─┬─ 7 ── 15
         └─ 20
8 ─┬─ 9 ─┬─ 10 (with 6) ── 11
   │     └─ 19
   └─ 12 (with 1)
5, 7, 9, 11, 12 ── 13 ── 14
13, 15 ─┬─ 16
        └─ 17
2, 3, 14, 15, 16, 17 ── 18
13, 20, skills plan tasks 6 and 10 ── 21
2, 16, 18, 21 ── 22
21, 22 ── 23
```

Two lines start at once, tasks 1 and 8. Once task 1 merges, tasks 2 to 6 build side by side; once task 8 merges, tasks 9 and 12 do. They meet at task 13, the owner, after which 14 to 17 build together. Phase 5 waits on Tom's day-long manual run, not on code.
