# Code map

Where each part of Foundry lives. `crates/foundryd/tests/no_comments.rs` checks that every path here exists and that every `pub mod` of `crates/foundryd/src/lib.rs` outside `#[cfg(test)]` has a row in the modules table, so add a row when you add a module.

## Workspace crates

| Crate | Purpose |
|-------|---------|
| `crates/foundry-proto` | Types shared by `foundryd` and the web: records, wire messages, settings, ids, the `PROTOCOL` and `*_SINCE` constants. No I/O. |
| `crates/foundry-holder` | Owns one PTY and its child and serves it on a Unix socket, so a terminal outlives the daemon. |
| `crates/foundry-fake-agent` | Stands in for Claude Code in tests: acts out a script and fires its hooks. |
| `crates/foundryd` | The daemon: workspaces, terminals, sessions, sync, the factory and the web UI on one machine. `main.rs` is only the command line. |

## `foundryd` modules

| Module | Job |
|--------|-----|
| `crates/foundryd/src/accounts.rs` | Which Claude and Codex sign-ins are removed or live on this machine, and a Claude or Codex sign-in on this machine: its private folder under `$FOUNDRY_HOME/accounts/`, the held `claude auth login` or `codex login` terminal, the record it ends in, and the sweep of unnamed folders at daemon start. It also keeps the API keys and endpoints added as accounts on this machine. `crates/foundryd/src/api/accounts.rs` serves the routes for sign-ins, keys and the accounts' order. |
| `crates/foundryd/src/antigravity.rs` | What the `agy` on this machine is: signed in or not, read from the exit code of `agy login --status` alone within 10 seconds, whether `agy` needs `SSH_CONNECTION` set (AG3 of `docs/specs/antigravity.md`), its version, its models, and the oldest version Foundry accepts. What `agy` prints is never logged or quoted, since it has the person's email address. It keeps nothing, so its callers ask each time. |
| `crates/foundryd/src/api/mod.rs` | The HTTP and WebSocket API the web UI calls, with its same-site and carry layers. `crates/foundryd/src/api/hidden.rs` hides the known secrets in an answer. When the secret store cannot be read, a read is refused and a factory write already made is answered with its texts masked. |
| `crates/foundryd/src/attention.rs` | Raises and clears attention items: what needs a person and what to do. |
| `crates/foundryd/src/base64.rs` | Base64 as GitHub writes it, and base64url for JSON Web Tokens. |
| `crates/foundryd/src/claude_auth.rs` | Claude Code's login check: `claude auth status --json` in a configuration directory, with its 10-second limit and the five ways it reads, and `CLAUDE_CONFIG_DIR`, the variable that names that directory. Sessions, sign-ins and the service read it here. |
| `crates/foundryd/src/cli_install.rs` | What a sign-in runs on a machine without the provider's CLI: the vendor's installer for Claude, Codex, Antigravity and Grok, the script that runs it before the sign-in command, and the `~/.local/bin` the daemon adds to its own `PATH` to find what was installed. Also the address that says each CLI's latest version. |
| `crates/foundryd/src/cli_update.rs` | The hourly check for a newer version of each agent CLI on this machine, the entries it adds to the machine's record, and the run of a CLI's own `update` when a person asks. |
| `crates/foundryd/src/codex_auth.rs` | Codex's login: `codex login`, and `codex login status` in an account's folder, read by its exit code alone within 10 seconds, and whether a repeated sign-in wrote a new login, told from the login file's metadata and never its contents, with `CODEX_HOME`, the variable that names that folder, and the `config.toml` a first sign-in writes there. Sessions and sign-ins read it here. |
| `crates/foundryd/src/cli_version.rs` | Reads the version a provider's program prints, and tells whether it is at least the oldest one Foundry accepts. |
| `crates/foundryd/src/clock.rs` | The clock that counts through sleep, for every age and wait. |
| `crates/foundryd/src/codex_models.rs` | What the `codex` on this machine offers: its version, and the models `codex debug models` lists with the efforts Foundry offers. Both commands run with a `CODEX_HOME` of Foundry's own, never `~/.codex`. When the models cannot be read the version is still reported and the list is empty at once, even if models were known before (AP15 of `docs/specs/agent-providers.md`), and the read is tried again after a minute. `crates/foundryd/src/factory/held.rs` runs it on the timer it reads Claude Code's version on. |
| `crates/foundryd/src/coordinator.rs` | The machine priority order, which machine acts as coordinator, and the shared settings sequence. `crates/foundryd/src/coordinator/merge.rs` merges each shared setting. `crates/foundryd/src/coordinator/edit_rules.rs` judges whether an edit breaks a settings rule. |
| `crates/foundryd/src/daemon.rs` | `foundryd run`: takes the data directory lock, then `build` opens the store and wires every part into one node, which a test can call, and `serve` binds it and starts every long-running module. `crates/foundryd/src/daemon/listen.rs` binds the Tailscale addresses and lists this machine in the fleet's machine names, and `crates/foundryd/src/daemon/stop_signal.rs` names who sent the stop. |
| `crates/foundryd/src/dashboard.rs` | `foundryd dashboard`: opens the local web UI in a browser. |
| `crates/foundryd/src/digest.rs` | The morning digest and the webhook: what changed since a time, and posting it. The webhook (`crates/foundryd/src/digest/webhook.rs`) posts attention items and, once a day, the digest. |
| `crates/foundryd/src/factory/mod.rs` | The factory: builds watched issues into pull requests, run by the acting coordinator. Its runs are in `crates/foundryd/src/factory/runs/`, its record of events in `crates/foundryd/src/factory/ledger/`, and its GitHub calls in `crates/foundryd/src/factory/github/`. |
| `crates/foundryd/src/factory/arbiter.rs` | The Director's ruling text work for a disputed finding: which open ids a stuck message disputes, the ruling lines read from the Director's last message, which end they lead to, the ruling comment and its marker read back, the first message and the body file, and the `arbiter-*` stuck texts. |
| `crates/foundryd/src/factory/council.rs` | What a council seat is asked and what it answers: the briefs, the follow-ups and the body it reads, a verdict parsed from its message, and the finding ids. `crates/foundryd/src/factory/council/record.rs` keeps the findings each pull request holds across runs and how they settle. `crates/foundryd/src/factory/council/comments.rs` writes the record, shadow and merged comments. `crates/foundryd/src/factory/council/merge_rule.rs` decides merge, fail, wait or gate gone from the pull request's facts and its protected paths. |
| `crates/foundryd/src/factory/director.rs` | The Director's text work, with no I/O: the session's first message and the body file that fences what is unverified, the answer or person line read from its last message, its citations checked against the learnings and the worktree's files, and the answer and retry comments with their marker read back. |
| `crates/foundryd/src/api/director.rs` | One director session on a fleet machine, in a registry of its own: the body file written into the worktree's `.factory`, the read-only `fable` session started with the Director's first message and looked at every 10s until its time limit, the answer checked against the learnings and the worktree, and the result file that the director state route reads back. |
| `crates/foundryd/src/api/diff_facts.rs` | The raw diff facts of a reviewed diff, which a council round records: the private hardened copy of the repository they are read in, the git commands that fill it, and the facts as lowercase hex within their size limit. |
| `crates/foundryd/src/factory/release_manager.rs` | The Release Manager's text work, with no I/O: the session's first message, the body file that lists the waiting pull requests and the ones already being tested with their titles and paths fenced, and the order read from its last message or refused with a reason. |
| `crates/foundryd/src/api/release_manager.rs` | One Release Manager session on a fleet machine, in a registry of its own, one per project: the body file written into the worktree's `.factory`, the read-only `opus` session started and looked at until its time limit, and the result file that the state route reads back. |
| `crates/foundryd/src/api/council_review.rs` | The worker's council review job: its own hardened copy of the repository, the patch and the diff facts taken from it, the council notes at the base commit, the seats and their two turns with their time limits, the result file the state route reads back, and the sweep of copies left behind. |
| `crates/foundryd/src/factory/ledger/public.rs` | The twelve public events of a run, such as `run.claimed`, and their fixed payload. `TABLE` maps ledger events to them, and `payloads` reads a run's events and writes nothing. No payload holds text a session, an issue or a person wrote. |
| `crates/foundryd/src/factory/director_records.rs` | The Director's record of each stopped run, one per run and generation beside the ledger: write, move from a named state, the one decision it keeps, and the reads by run, issue and project. Its texts pass through `secrets::hide_known`. |
| `crates/foundryd/src/factory/queue_records.rs` | What a person asked of a project's merge queue, one record per project and lease generation: the presses with the hold keys each waives, the Merge next marks in the order they were made, and Try again, which is read once. It also keeps the Release Manager's last order, which the coordinator writes. What stopped the queue of an older build still parses and is read by nothing. A new coordinator copies the last record into its own before it writes. |
| `crates/foundryd/src/factory/director_thread.rs` | The Director thread's writer: gives each event, message, reply and summary its place (a count one past both the last count this machine used and any thread stamp it holds, and this machine's id), hides secrets in its text and stores it as this machine's own record. The records are in `crates/foundry-proto/src/director_thread.rs`. |
| `crates/foundryd/src/factory/director_thread/body.rs` | What the Director's conversation session is given before each turn, with no I/O: the body file (the message being answered, every project's open work, the newest summaries and turns, and what changed since the last turn, cut in a fixed order until it is under half of Compact at) and `projects.md`, the full project list. |
| `crates/foundryd/src/factory/director_thread/acts.rs` | What the Director's reply asks for: reads the action list at its end, refuses what the Director may never do, and does one action at a time on the acting coordinator. Each is a record written before it is tried. One found begun is looked at first, and is never done twice. |
| `crates/foundryd/src/factory/director_thread/press.rs` | Presses a card's button for the Director: posts to the daemon's own API over loopback, and reads an issue's labels. |
| `crates/foundryd/src/factory/director_thread/hand_off.rs` | The Director thread's hand-off: once Days kept has passed since the newest summary, a session of its own reads the events past Days kept, in parts of 100,000 tokens, and one summary is stored with the stamps it covers and up to three proposed learnings a project. `tick` runs it and `stop` ends the part under way; the Director's driver calls both. |
| `crates/foundryd/src/factory/director_thread/conversation.rs` | The Director's driver, which the daemon starts and which acts only on the acting coordinator: it keeps the standing conversation session, gives it one waiting message at a time with its files, stores the reply and its actions or why there is none, gives one more turn when an action was not done, and rebuilds the session past Compact at, after a move, a restart, a compaction or a pause. Beside it, once a minute, it runs the hand-off. |
| `crates/foundryd/src/factory/director_thread/tokens.rs` | The size of a text in tokens, counted at four characters each. |
| `crates/foundryd/src/factory/director_thread/sessions.rs` | The calls of a Director session that belongs to no project: the `ThreadSessions` trait that places, starts, messages, reads and ends one, its types, and a scripted fake. `FleetThreads` in `crates/foundryd/src/factory/fleet.rs` makes the calls over the fleet and gives a hand-off's gate slot back. |
| `crates/foundryd/src/api/director_job.rs` | Those calls on the machine that answers them: the conversation's folder and a new folder for each hand-off part under `director/` in the data directory, the files written into them, the last finished turn, and the transcript's path, size and whether it was compacted. |
| `crates/foundryd/src/api/director_save.rs` | Saves a learning a summary proposed, once: carried to the acting coordinator, which adds it to the project's numbered learnings and writes its record that the proposal was saved. |
| `crates/foundryd/src/factory/gate_spend.rs` | What one gate event spends, `gate_retries` or `review_rounds`, and the stuck reason it ends with, such as `review-rounds-spent`, `review-no-progress` or `gate-no-change`. |
| `crates/foundryd/src/factory/job_failure.rs` | Why an arbiter's or a Director's job failed, and the code each reason has on the wire and in the result file. The machine that runs the job writes it and the coordinator reads it. |
| `crates/foundryd/src/factory/pressure.rs` | Whether a ready issue waits for the model pool. |
| `crates/foundryd/src/factory/queue/drive.rs` | The merge queue's pass over a project: reads its pull requests, takes them in the order the rules give, and merges each one or sends it back for a conflict. `crates/foundryd/src/factory/queue/drive/merge.rs` sends the merge, and `crates/foundryd/src/factory/queue/candidate.rs` deletes the branches an older build made. |
| `crates/foundryd/src/factory/queue/rules.rs` | The merge queue's order, with no I/O: from one snapshot of the queue, which pull request comes after which. |
| `crates/foundryd/src/factory/queue/entry.rs` | Whether a pull request may be in the merge queue: in, out with a reason, or held until a person presses for the head. Reads GitHub and the config at the tip of the default branch; the caller passes in the run's ledger events. `judge` does no I/O. It also reads whether the project can run a queue at all, for the queue and for Settings, and words the machines the queue waits for. |
| `crates/foundryd/src/factory/queue/orders.rs` | What the queue remembers of the Release Manager's orders, with no I/O: whether what waits has changed since the last question, and what the session is given about each pull request. |
| `crates/foundryd/src/factory/queue/drive/ordering.rs` | The queue's calls to the Release Manager: asks for an order when at least 2 wait, applies the answer, and keeps it in the queue record and each run's ledger. Off, it stops the session. |
| `crates/foundryd/src/factory/runs/directing.rs` | Which needs-info stop the Director may answer: each pass's verdict on a finished stop (left for a person, or waiting with the first reason it cannot go on yet), the first `waiting` or `left_for_person` record with the issue's digests and approval, the `dead` record once the issue leaves `factory:needs-info` or a newer run of it starts, and the draft a held-up run shows. `crates/foundryd/src/factory/runs/directing/drafter.rs` starts and reads the session that drafts an answer, and `crates/foundryd/src/factory/runs/directing/desk.rs` checks a draft again and posts it. |
| `crates/foundryd/src/factory/runs/merging.rs` | The factory's own merge of a pull request under `autonomy: merge`, when the project merges through no queue. |
| `crates/foundryd/src/factory/runs/shadow.rs` | The council review that runs beside review-gate under `review: shadow`. |
| `crates/foundryd/src/factory/runs/release_managing.rs` | The coordinator's side of the Release Manager: it takes a gate slot, places and starts the one session a project may have, reads its answer, and on every end gives the slot back and tries to remove the workspace. Each pass that holds the lease and does not fail first sweeps any Release Manager workspace that is not the one asked, whether a restart left it or an end could not remove it, and one whose config does not load ends the one asked too. |
| `crates/foundryd/src/factory/receipt.rs` | The gate session's acceptance receipt: the criteria read from the issue body, the check of each block against them and the commit's git tree, and whether the session wrote outside `.factory/`. |
| `crates/foundryd/src/factory/review.rs` | Reads review-gate's result file and decides what the round means for a run: pass, findings, a stop, or a review that could not run. |
| `crates/foundryd/src/factory/stuck_rounds.rs` | Whether a ready issue is held for its stuck endings in the window. |
| `crates/foundryd/src/factory/vims/mod.rs` | A project's Vims host: the `vims` command line behind a trait, the worker that makes a run's workspace there, and the relay (`crates/foundryd/src/factory/vims/relay/`) that owns each of its sessions. `crates/foundryd/src/factory/vims/relay/manual.rs` starts a manual task there. `crates/foundryd/src/factory/vims/skills.rs` unpacks the skills tar there. |
| `crates/foundryd/src/file_stamp.rs` | A file's device, inode, length and change times, to tell when a cached read of it is stale. |
| `crates/foundryd/src/gateway.rs` | Gateway health and account cooldown, whether the pool is spent, and the gateway URL and key a session or a review round is given, or why a half-set gateway refuses. |
| `crates/foundryd/src/git_auth.rs` | A login's token for one git call, with credential helpers and hooks off, and the isolated git call and plain diff flags for a worktree a session can write. |
| `crates/foundryd/src/github_http.rs` | GitHub's REST API over HTTP: one request with a bearer and GitHub's headers, and its answer, behind the `Http` trait. The App token minter, the GitHub sign-in and a factory session's commit identity read GitHub through it. |
| `crates/foundryd/src/github_sign_in.rs` | A GitHub sign-in on this machine: its private folder under `$FOUNDRY_HOME/github-sign-ins/`, the held `gh auth login` terminal, the token it stores under the login GitHub confirms, which projects' repos that account cannot push to, and the sweep of left folders at daemon start. `crates/foundryd/src/api/github_sign_in.rs` serves its routes. |
| `crates/foundryd/src/grok_auth.rs` | Grok's sign-in, told from the details of `auth.json` in an account's folder and never its content: whether `grok login` made a new one, and whether an account is signed out. And the version of `grok` on this machine, read from `grok --version` within 30 seconds, with the oldest version Foundry accepts (GK3 and GK9 of `docs/specs/grok.md`). The command and its environment come from the caller. |
| `crates/foundryd/src/home.rs` | The data directory: `FOUNDRY_HOME`, else `~/.local/share/foundry`, and the port the daemon listens on: `FOUNDRY_PORT`, else 7433. |
| `crates/foundryd/src/join.rs` | One-time join codes and each machine's identity and keys. |
| `crates/foundryd/src/lessons.rs` | Skill field lessons: the lessons files a session is given, the harvest of what it appends, and the queue that adds them. |
| `crates/foundryd/src/lister.rs` | Lists a machine that joined, through the acting coordinator. |
| `crates/foundryd/src/link_walk.rs` | Follows a path one part at a time and gives each link it passed and where it ends, or no end past 40 links. The read check of a session, the profile of a Codex build and the council's look for changed instruction files use it. |
| `crates/foundryd/src/lock.rs` | Takes a mutex's lock, also after a panic poisoned it. |
| `crates/foundryd/src/machine.rs` | Load, memory and disk samples, and the machine limits. |
| `crates/foundryd/src/placement.rs` | Picks a machine for a workspace, or says why none fits, and holds requests that wait. |
| `crates/foundryd/src/plain_file.rs` | Reads a file from a worktree without following a link. The daemon and `foundryd review-round` read what a factory session leaves through it. |
| `crates/foundryd/src/private_folder.rs` | Makes a folder only this user can open, and closes one that was open to others. Every module that keeps a private folder makes it here. |
| `crates/foundryd/src/removal.rs` | Says that removing a file or folder that was not there is no error. |
| `crates/foundryd/src/process.rs` | Runs a child process with a time bound and kills its process group when the bound passes. It also probes a program for what it prints or for its exit code alone, and says why a probe failed. |
| `crates/foundryd/src/raise.rs` | The attention item and the `Source` port a module raises items through, so the gateway, placement and skills raise theirs without naming what decides the list. |
| `crates/foundryd/src/sandbox.rs` | Whether this machine can start the sandbox a factory session's commands run in: the `bwrap` and `socat` check, and the reason a machine that fails it gives. `crates/foundryd/src/factory/held.rs` runs it on a timer, and a session start runs it again. |
| `crates/foundryd/src/schedule.rs` | When a scheduled task runs, and the loop that starts it. |
| `crates/foundryd/src/secrets.rs` | Secrets in a 0600 file. |
| `crates/foundryd/src/service.rs` | `foundryd install` and `uninstall`: the launchd agent and the systemd unit. |
| `crates/foundryd/src/session_keys.rs` | Session keys from the gateway's issuer: signed requests, the cache per session, renewal and revokes. |
| `crates/foundryd/src/sessions/mod.rs` | Launches Claude Code (`crates/foundryd/src/sessions/claude.rs`), Codex (`crates/foundryd/src/sessions/codex.rs`), Antigravity (`crates/foundryd/src/sessions/antigravity.rs`, which also makes and removes its session folder) or Grok (`crates/foundryd/src/sessions/grok.rs`, which also writes the hooks files in its account's folder and runs `grok --version` in a folder of Foundry's own) in a terminal, receives its hooks (`crates/foundryd/src/sessions/hooks.rs`), keeps each session's state (`crates/foundryd/src/sessions/state.rs`). `crates/foundryd/src/sessions/account_choice.rs` picks and checks the account a start uses. `crates/foundryd/src/sessions/antigravity_events.rs` is the reporter that Antigravity's hooks and status line run, and the reader of the journal it writes. `crates/foundryd/src/sessions/grok_events.rs` turns the events Grok's hooks send into the ones a session's state is kept from. `crates/foundryd/src/sessions/links.rs` looks for links that lead out of a credential folder, and `crates/foundryd/src/sessions/limit.rs` stops or reports a scheduled session past its time limit. `crates/foundryd/src/sessions/message.rs` is what a session is sent, a typed line and the body file it names, and `crates/foundryd/src/sessions/result_line.rs` reads the result line a factory session's last message ends on. |
| `crates/foundryd/src/skills/mod.rs` | Skill bundles: checking an upload, storing it by digest, fetching it from a peer. |
| `crates/foundryd/src/status.rs` | `foundryd status`: prints the local daemon's machines, sessions and projects. |
| `crates/foundryd/src/storage.rs` | What fills this machine's disk, measured once an hour and kept in the store. `crates/foundryd/src/workspaces/storage.rs` says which folders are live worktrees, build files and unclaimed. |
| `crates/foundryd/src/store/mod.rs` | The SQLite schema, migrations and record upsert. |
| `crates/foundryd/src/sync/mod.rs` | Peer links, record exchange and catch-up. `crates/foundryd/src/sync/relay.rs` carries a terminal of another machine over a link of its own. `crates/foundryd/src/sync/pieces.rs` cuts a large message on a record link into pieces and puts it together again. |
| `crates/foundryd/src/tail.rs` | The last bytes of a text, cut on a character boundary. |
| `crates/foundryd/src/tailscale.rs` | This machine's Tailscale addresses and the entry it lists itself under. |
| `crates/foundryd/src/terminals.rs` | Starts holders, reattaches to them after a restart, relays their bytes. `crates/foundryd/src/redraw.rs` turns the bytes a holder kept into the screen they leave, at a viewer's size. |
| `crates/foundryd/src/update.rs` | Readies newer releases to install and rolls back a trial that does not stay up. |
| `crates/foundryd/src/usage.rs` | This machine's CPU and memory use, one row a minute, kept 90 days. |
| `crates/foundryd/src/wall.rs` | The wall-clock seam (`WallClock`) the coordinator, schedules, sessions and the api judge due times and expiry by, so a session reads the wall clock without naming the coordinator, and the one read of this machine's clock as epoch milliseconds (`system_ms`, `SystemWall`). |
| `crates/foundryd/src/workspaces/mod.rs` | Bare clones, worktrees, setup commands, pull requests and archiving. `crates/foundryd/src/workspaces/tidy.rs` archives a quiet workspace whose pull request merged and deletes the build caches of one quiet for 12 hours. |

## Web areas

One React app in `web/src/`, built with `npm --prefix web run build` and compiled into the daemon. Its end-to-end tests are in `web/e2e/`.

| Area | Where |
|------|-------|
| Shell and routing | `web/src/main.tsx`, `web/src/App.tsx`, `web/src/routing.ts`, `web/src/flow/FlowTopBar.tsx`, `web/src/PhoneNav.tsx` |
| Fleet state and socket | `web/src/useFleet.ts`, `web/src/fleet.ts`, `web/src/socket.ts`, `web/src/api.ts`, `web/src/lanes.ts` |
| Flow board and cards | `web/src/flow/` |
| Jump palette | `web/src/JumpPalette.tsx` |
| Needs you and alerts | `web/src/attention/`, `web/src/AlertsBell.tsx`, `web/src/Away.tsx` |
| Machines | `web/src/Machines.tsx`, `web/src/MachineStorage.tsx`, `web/src/DiskBar.tsx`, `web/src/diskStorage.ts`, `web/src/Utilisation.tsx`, `web/src/VimsPool.tsx`, `web/src/MachineKept.tsx`, `web/src/SignInWithGithub.tsx` |
| Terminal panes and xterm | `web/src/TerminalPane.tsx`, `web/src/TerminalHeader.tsx`, `web/src/TabStrip.tsx`, `web/src/KeyBar.tsx`, `web/src/HostRunCard.tsx` |
| Composer and new task | `web/src/Composer.tsx`, `web/src/composerDraft.tsx`, `web/src/NewTask.tsx`, `web/src/NewSession.tsx`, `web/src/Launchpad.tsx`, `web/src/share.ts` |
| Factory runs | `web/src/FactoryRun.tsx`, `web/src/FactoryStop.tsx`, `web/src/factory.ts` |
| Projects | `web/src/Projects.tsx`, `web/src/ProjectFace.tsx`, `web/src/projectApi.ts` |
| Changes and review | `web/src/ChangesPanel.tsx`, `web/src/ReviewBar.tsx`, `web/src/changes.ts`, `web/src/review.ts` |
| Archive | `web/src/Archive.tsx` |
| Waiting placements | `web/src/placement/` |
| Schedules | `web/src/SettingsSchedules.tsx`, `web/src/ScheduleEdit.tsx`, `web/src/ScheduleFields.tsx`, `web/src/ScheduleWeek.tsx`, `web/src/scheduleApi.ts` |
| Skills and lessons | `web/src/SettingsSkills.tsx`, `web/src/lessonsApi.ts` |
| The Director page and its proposed learnings | `web/src/DirectorPage.tsx`, `web/src/DirectorProposals.tsx`, `web/src/directorApi.ts` |
| AI accounts | `web/src/SettingsAccounts.tsx`, `web/src/AddAccount.tsx`, `web/src/accounts.ts` |
| Settings → Machines | `web/src/SettingsMachines.tsx`, `web/src/SettingsMachine.tsx`, `web/src/MachineRow.tsx`, `web/src/MachineProviders.tsx`, `web/src/MachineNow.tsx`, `web/src/MachineKept.tsx`, `web/src/machineFacts.ts`, `web/src/machineLimits.ts` |
| Settings pages | `web/src/SettingsPage.tsx`, `web/src/settingsNav.ts`, and one `Settings<Category>.tsx` per category |
| Generated types | `web/src/generated/`: `wire.ts`, `rest.ts`, `limits.ts` and `gate-steps.json`, written by Rust tests, never by hand |
| End-to-end | `web/e2e/`, Playwright against a real daemon |

## Tools

| Tool | Use |
|------|-----|
| `perf/run.mjs`, with `crates/foundryd/examples/perf_bench.rs` | Benchmarks a release build of the daemon and the web UI. Run `node perf/run.mjs --baseline perf/baseline-main.json`. `perf/baseline-main.json` was recorded at commit `b88b4e98` on 2026-12-10, so record it again from `main` with `node perf/run.mjs --out perf/baseline-main.json` before comparing against it. |

## Adding a feature that crosses the wire

In build order:

1. Add the wire type or field in `crates/foundry-proto`. A new field is `#[serde(default)]` and skipped when empty. A new message or behavior gets a `*_SINCE` constant set to `PROTOCOL + 1`, and `PROTOCOL` rises to it, in `crates/foundry-proto/src/messages.rs`.
2. Regenerate what the change made stale, with `FOUNDRY_BLESS=1`: `web/src/generated/wire.ts` from `crates/foundry-proto/src/wire_ts.rs`, `web/src/generated/rest.ts` from `crates/foundryd/src/web_types.rs`, `web/src/generated/limits.ts` from `crates/foundryd/src/web_limits.rs`, `web/src/generated/gate-steps.json` from `crates/foundryd/src/web_gate_steps.rs` (commands in `AGENTS.md`).
3. Handle it in `crates/foundryd`. Store a new record in `crates/foundryd/src/store/mod.rs`. Merge a new shared setting in `crates/foundryd/src/coordinator/merge.rs`, and refuse its edit in `crates/foundryd/src/coordinator/edit_rules.rs` while the acting coordinator speaks a protocol before its `*_SINCE`. Send it to peers through `crates/foundryd/src/sync/`, only on a link whose peer speaks its `*_SINCE`.
4. Add the API route in `crates/foundryd/src/api/`. A route that needs only `Api` goes in `routes` in `crates/foundryd/src/api/mod.rs`. A module with its own router is a field of `AppParts`, merged by `app`. `daemon::build` and the API tests both mount `app`. It applies `carry` once to every route but the share routes, merges those beside it, then applies `shares::same_site` once. Hooks and the keyed socket are merged in `crates/foundryd/src/daemon.rs` after `app`, so they stay outside both layers. `router` keeps `carry` and `same_site` for a server that mounts only the core routes. A route that acts on another machine is registered in `crates/foundryd/src/api/carry.rs`. A public `router` that the fleet tests mount alone, as `crates/foundryd/src/api/machine_update.rs` and `crates/foundryd/src/api/machine_settings.rs` do, still applies `carry` on that function. `app` merges the bare routes so the layer is not applied twice. A carried route that only a newer build serves is gated on its `*_SINCE` in `crates/foundryd/src/sync/call.rs`.
5. Call it from the web through `web/src/api.ts` or an area's own API file, and show it in a component.
6. Test each layer: unit tests beside the code, fleet tests in `crates/foundryd/tests/fleet/`, a Vitest `*.test.ts` or `*.test.tsx` beside the web file it tests, and `web/e2e/` for a whole flow.
7. Update the person-facing guide in `docs/guide/`.
8. Record the decision in an ADR in `docs/adr/`, with a `## Code` list naming the files and symbols it governs.
