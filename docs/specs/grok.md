# Grok sessions

Product: Foundry, a dark software factory that also runs manual sessions.

Status: draft. See [docs/specs/README.md](README.md) for build status. This is step 3 of [optional-gateway.md](optional-gateway.md). It fits Grok Build (`grok`) to the shape in [agent-providers.md](agent-providers.md). It rests on the user guide that ships with Grok Build 1.0.116, read on 2026-12-27. **Nothing here has been run.** The contract tests below settle what the guide leaves open, before Grok opens to anyone. Tom approves this spec by merging its pull request.

## Why

A person with a Grok plan or an xAI API key cannot start a session in Foundry. They can open a plain shell and type `grok`, but Foundry then tracks no state: it cannot say that the session needs them, or that it is done.

agent-providers.md left Grok out because four things were `unknown` in xAI's web pages. The guide installed with the CLI answers three of them and gives a way to do the fourth:

| Was `unknown` | What the guide says | Where |
|---|---|---|
| S4, waiting for a person | `Notification` with `permission_prompt` "fires only when a permission UI is actually waiting" | `10-hooks.md`, Key Fields |
| S5, the last message | `Stop` carries `last_assistant_message`, cut at 32,768 characters | `10-hooks.md`, Stop Decision Control |
| S6, the transcript | Events carry `transcript_path` | `10-hooks.md`, the notes on Claude compatibility |
| S3, settings for one session | No file for one session: `GROK_CONFIG_PATH` drops hooks. But hooks load from `$GROK_HOME/hooks/`, and `GROK_HOME` can be a folder that Foundry owns (GK5) | `05-configuration.md`, `10-hooks.md` |

## Goal

- A person adds a Grok account in Settings: a plan, through xAI's own sign-in, or an API key.
- A person starts, watches and resumes a Grok session from the web on an account they pick.
- Foundry says when that session works, waits for the person and is done, as it does for Claude and Codex.
- Nothing changes for Claude, Codex or the person's own `~/.grok`.

## Out

- Council seats, factory builds, scheduled tasks and any other start with nobody at the terminal. AP-Q3 answers that a Grok plan may not pay for them. An API key may, and `--tools`, `--sandbox strict` and `failClosed` hooks look like enough for a seat, but that needs its own runs and its own spec.
- A shared order, Disable, or one account across machines (GK1).
- An endpoint, a company sign-in (OIDC) and Grok's external sign-in command.
- At limit for a Grok account (GK4).
- Foundry choosing the machine. A person names it, as for Codex.
- Grok on Vims, `grok clone`, worktrees that Grok makes, and Grok's shared background service.

## Terms

- **Account folder**: `$FOUNDRY_HOME/accounts/<local id>`, mode 0700, as for Claude and Codex. For Grok it is the session's `GROK_HOME`.
- **Hook script** (*new*): `hooks/foundry.sh` in the account folder. It posts an event to the daemon.
- S, AP and A numbers are rows of [agent-providers.md](agent-providers.md) and [ai-accounts.md](ai-accounts.md). Names marked *new* are this spec's. Every other Foundry name is on `main` at `109b915a1`. R numbers are the contract tests below.

## Decisions

| # | Shape | Decision | Detail |
|---|---|---|---|
| GK1 | S1 | **A Grok account belongs to one machine** | It is an `AccountRecord` with `provider: grok` and `kind` `subscription` or `api_key`, written by the machine that holds it and synced as every record is. The person types a label, up to 64 characters, kept in `email` as AP8 has it. The identity is `grok/<local id>`, so the same label on two machines is two accounts. **No shared setting names a Grok account:** there is no order, Disabled set or Removed set for it. Those exist so that the factory can choose an account and the fleet can agree on it. Here a person picks every time. So AP4's rules on edits, on copies for older machines and on listing a machine are not needed. The spec that adds Grok seats adds the order |
| GK2 | S1 | **Sign-in is `grok login`, in a terminal** | "Sign in" opens an ordinary terminal that runs `grok login --oauth` with `GROK_HOME` set to the account folder. A second button runs `grok login --device-auth`, for a machine whose browser is not the person's. `--oauth` is named because a bare `grok login` can open Cursor's page instead. A second sign-in from an account's row runs in the same folder, so its conversations stay, and a cancelled one deletes nothing. Foundry never opens, copies or sends `auth.json` |
| GK3 | S1 | **An API key is an account too** | The key route (AP19) takes `provider: grok`. The key is kept as Codex's is and reaches the session as `XAI_API_KEY` in its environment only. Its account folder has no sign-in, because a sign-in outranks the key. `config.toml` there excludes `XAI_API_KEY` from the commands the model runs. As AP19 has it, a removed key is deleted from the machine. A `url` is refused: "Foundry does not run Grok on an endpoint." |
| GK4 | S1 | **Status comes from the sign-in file and from turns** | Grok has no command that says whether a sign-in works, and S1 allows no subscription without a status. This is the exception. **Ready:** the sign-in terminal ended and `auth.json` is there and is new or changed (`login_file`, `codex_auth.rs`, which reads the file's details and never its content). A key is Ready once stored. **Signed out:** `auth.json` is missing, checked at each start and in the five-minute round. **Failed:** a turn ended with `authentication_failed`. The next completed turn or a new sign-in makes it Ready. While it is Failed, a start is refused with `account_turn_failed` and "Try again", as AP16 has it, and a sign-in's row also has "Sign in again". **Never At limit.** Grok reports a busy server as `rate_limit` too, so that class says nothing about the plan. The person reads Grok's message in the terminal |
| GK5 | S3 | **One hooks file for each account, and the session is told apart by its environment** | Foundry writes the account folder's `config.toml`, `hooks/foundry.json` and `hooks/foundry.sh` before each start, only when they differ from what this build writes, and replaces each in one rename. The hooks file is the same for every session. The script posts with the curl settings file named by `FOUNDRY_HOOK_CONFIG` (*new*), which each session has in its environment, and it does nothing when that is unset. So there is no file per session to write, sweep or remove. The curl settings file, with the session's token, stays where Claude's and Codex's are |
| GK6 | S3 | **What `config.toml` sets** | `cli.auto_update = false`, so a session does not replace the machine's `grok`. `cli.use_leader = false` and `features.shared_daemon = false`, so each session is its own process and keeps its own environment. `features.resume_cut_off_turn = false`, so a resume does nothing until the person asks. `toolset.ask_user_question.timeout_enabled = false`, because Grok otherwise stops waiting for the person after 30 minutes. `compat.claude.hooks = false` and `compat.cursor.hooks = false`, because Grok otherwise runs hooks written for another agent. `shell_environment_policy.exclude` names `XAI_API_KEY` and `FOUNDRY_HOOK_CONFIG`. Anything the person changes with `/settings` in these keys is put back at the next start. Every other key in the file is left as it is |
| GK7 | S2 | **Launch** | `grok --trust --permission-mode default -m <model> --effort <effort> --rules <lessons> <prompt>`, in the worktree. Resume adds `--resume <conversation>`, where the conversation is the `session_id` of the hooks. `--trust` is needed: Grok runs no hook, not even the account folder's, in a folder that is not trusted. It is recorded in the account folder and not in the person's own. `--permission-mode default` asks before each edit and command. Without it, a `bypassPermissions` in the person's `~/.claude/settings.json` turns every question off. The person can change the mode in the terminal. No effort or no lessons: that flag is left out |
| GK8 | S2 | **The first message** | It goes in the arguments when it is one line of at most `LINE_AT_MOST` characters, has a space in it and does not start with `-`. Any other goes in a 0600 file, with the line "Read the file \<path> and follow it.", as for Codex (`first_message`, `sessions/codex.rs`). The last two conditions keep Grok from reading a message as a flag or as a command such as `models` |
| GK9 | S2 | **The environment** | `GROK_HOME`, `FOUNDRY_HOOK_CONFIG` and, for a key, `XAI_API_KEY` are set. Removed with `/usr/bin/env -u`, as AP10 has it: `REMOVED` (`sessions/codex.rs`), `GROK_CODE_XAI_API_KEY`, `GROK_AUTH`, `GROK_AUTH_PATH`, `GROK_AUTH_PROVIDER_COMMAND`, `GROK_CONFIG`, `GROK_CONFIG_PATH`, `GROK_FOLDER_TRUST`, `CURSOR_API_KEY`, `CURSOR_AUTH_TOKEN`, and `XAI_API_KEY` when the account is a plan. So nothing the daemon happens to hold pays for a session that the web says is on another account |
| GK10 | S4 | **State comes from the hooks alone** | Grok sends Claude's event names and Claude's spelling of the main fields. `Hook::from_grok_payload` (*new*, `sessions/state.rs`) maps them as the table below says, and everything after it is shared with Claude |
| GK11 | S5, S6 | **Last message and transcript** | `last_assistant_message` and `transcript_path` go where Claude's go. Foundry never parses the transcript |
| GK12 | S9 | **What a machine reports** | Its entry in `MachineHeld.agents` (AP6) has the version from `grok --version` and the models from `grok models`. The guide does not show what `grok models` prints, so R7 records it. Until a parser rests on that, or when the command fails, the list is empty, the model is free text and every effort in `EFFORTS` is offered. **The oldest version is the one the contract tests pass on.** A newer one is accepted |
| GK13 | none | **Remove** | Remove on an account's row marks the record removed, as A14 does, and deletes a stored key. The folder stays, with its sign-in and conversations, and running sessions are not touched. It is sent to the account's own machine, by the route *new* `POST /api/machines/{id}/accounts/{account}/remove`, so it needs that machine online: "\<machine> is offline. Remove the account when it is back." |
| GK14 | none | **Skills and the repo's own files** | Grok reads `AGENTS.md`, its own skills folders and Claude's (`~/.claude/skills`, `.claude/skills`), not the machine's hub stage. New Session says so when the machine has a hub: "Grok reads its own skills folders, not this machine's skills hub." |
| GK15 | none | **The gateway is not used** | A Grok session never uses it, as a Codex session does not (AP23) |

### State

| Grok's event | Foundry state |
|---|---|
| `SessionStart` | Idle when Starting |
| `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `PostToolUseFailure` | Working |
| `PreToolUse` for `ask_user_question` or `AskQuestion` | Waiting for you. Its `PostToolUse` makes it Working again |
| `Notification` with `permission_prompt` | Waiting for you |
| `Notification` with `idle_prompt` | Idle, from any running state. Grok sends it about a minute after a session settles, however the turn ended, and it is the only sign of a turn that sent none of the three reports below. Claude's `IdleNotice` changes no state, so this is a hook of its own (*new*) |
| Any other `Notification` | No change |
| `Stop` with `reason: "end_turn"` | Idle, with the last message. When `backgroundTasks` lists a running subagent, it is `StopAwaitingBackground`, as for Claude |
| `Stop` with any other `reason` | No change. Grok sends one as the session closes |
| `StopFailure` | Idle. The turn is written with `error` as its `api_error`, or `unknown` when Foundry has no such class. `authentication_failed` also sets the account to Failed (GK4) |
| `StopCancelled` | Idle. A person or Grok stopped the turn, so it is not a failed one |
| `SessionEnd`, and any event this build does not know | No change. The terminal's exit finishes the session |

- **A subagent's events never end the turn.** `Stop`, `StopFailure` and `StopCancelled` with a `subagentType` change nothing.
- **A late report is dropped.** Grok can send a turn's report after the next prompt. So `Stop`, `StopFailure` and `StopCancelled` count only when their `promptId` is that of the newest `UserPromptSubmit`, or when either has none.
- **The hook prints nothing and exits 0**, because `Stop` and `PreToolUse` read its output. It retries as Claude's does (`post_command`), within a `timeout` of 15 seconds that the hooks file sets, since Grok's own default is 5.
- `Event::Output`, `Event::Stalled` and `Event::Exited` stay as they are.

### The wire change

One issue (A) lands all of it, behind `GROK_SINCE` (*new*), set as `AGENTS.md` says.

| Type | Change (*new*) |
|---|---|
| `Provider`, `crates/foundry-proto/src/factory.rs` | variant `Grok`, written `grok`. An older build reads it as `Unknown` and leaves the record alone |
| `GROK_OPEN`, same file | A constant like `CODEX_OPEN`, `false` until issue G. While it is `false` the web shows nothing new, and a start, a sign-in or a key is refused with "This build cannot run Grok yet." |

- **An older machine.** A start, a sign-in or a key for a machine below `GROK_SINCE` is not sent: "\<machine> runs an older Foundry, which cannot run Grok. Update it first."
- **Every place that takes only some providers says so.** The account order, Disable, Enable, the defaults and the fleet-wide Remove refuse `grok` with "A Grok account belongs to one machine." Council seats and builds have no field that could name it.

### What the web shows

**New Session** offers Grok on a named machine, with the model, the effort and the account. The account is always shown, with "Subscription" or "API key" beside it. When the machine has one, it is picked. When it has more, the one its last Grok session used is picked, or the first by label. A start is refused, in the web and by the machine, with the first of these that holds:

| When | Words |
|---|---|
| No `grok` | "Grok is not installed on \<machine>." |
| Below the oldest version | "Grok on \<machine> is \<version>. Foundry needs \<oldest> or later. Run `grok update` there." |
| No account | "No Grok account on \<machine>." with "Add account" beside it |
| The account is Signed out | "\<label> is signed out on \<machine>." with "Sign in again" |
| The account is Failed | `account_turn_failed`'s sentence, with "Try again" |

A resume uses the account of the session it continues, and is refused when that account was removed.

**Settings, AI accounts** has a Grok section with one row for each account: its label, machine, kind and status, with "Sign in again" and "Remove". There are no arrows and no Disable. The form's help reads: "A Grok plan runs the sessions you start on this machine. Use your own plan: xAI does not allow an account to be shared."

## xAI's terms

Read on 2026-12-22 and quoted in agent-providers.md under "xAI". They forbid sharing an account and "unauthorized automated or non-human means". This spec runs the unmodified `grok` with a person at the terminal, through its own flags and hooks, and Foundry never reads the sign-in. A fleet that several people share must not run Grok on one person's plan. `docs/guide/` says so.

## Tests

- **Unit:** every row of the state table; a late report of each of the three kinds; a turn that only `idle_prompt` ends; a subagent's `Stop`; a payload with only Grok's spelling of a field; the arguments for a start and a resume; each condition of GK8; the environment for a plan and for a key, and that no argument, log line or record holds the key; GK6 keeps the other keys of a `config.toml` and puts its own back; GK4 for each pair of file and turn; that `rate_limit` never sets At limit.
- **Fake agent:** a Grok mode that reads `GROK_HOME`, runs the hooks file and writes a transcript.
- **Fleet:** one session that starts, waits for an approval, waits on a question, ends a turn, is cancelled and is resumed; two sessions at once on one account; and a start for an older machine that is refused.
- **Contract:** `crates/foundryd/tests/grok_contract.rs` (*new*), `#[ignore]`, run by hand with `FOUNDRY_GROK_CONTRACT=1` on a Mac and a Linux machine, on a plan and on a key. `docs/grok-contract.md` (*new*) records the version, the payloads and these answers:

| # | Question | If the answer is no |
|---|---|---|
| R1 | Do two sessions at once on one account each post with their own `FOUNDRY_HOOK_CONFIG`? | The script finds the session by the event's `sessionId`, which Foundry sets with `--session-id`. If that fails too, the spec is blocked |
| R2 | Do the hooks in the account folder run in a worktree that was never trusted, with `--trust` and no question first? | The spec is blocked until another way is found |
| R3 | Does `permission_prompt` arrive for an approval of a command, an edit and an MCP tool, and inside a subagent? | That case is listed in the guide as not marked. If a command's or an edit's does not arrive, the spec is blocked |
| R4 | Does a question to the person send `PreToolUse`, and its answer `PostToolUse`? Under which tool name? | The question is listed in the guide as not marked |
| R5 | Does `--resume` with the hooks' `session_id` keep that id, the hooks and the conversation? | Resume is not offered |
| R6 | After `grok login --oauth` and `--device-auth`, is there an `auth.json` in the account folder? Is it gone after `grok logout`? Is the person's own sign-in unchanged? | The row says "Not known" and a start is not refused for it |
| R7 | What do `grok models` and `grok --version` print, signed in and signed out? | The model stays free text |
| R8 | Does `XAI_API_KEY` alone pay for a session, with no sign-in screen, and is it absent from a command's environment? | Keys wait for a later issue |
| R9 | What does a first start in a new `GROK_HOME` ask? | Nothing: the person answers it. The guide names it |
| R10 | Do a key that is refused, a spent plan and a lost connection send `StopFailure`, and with which `error`? | The classes in GK4 change to what arrived |
| R11 | Does `/clear` or `/new` keep the hooks, with a new `session_id`? | The guide says to start a new session instead |

**Issue B, these runs, comes first.** R1, R2 and R3 can block the spec, so the build issues wait for them.

## Risks

| Risk | What limits it |
|---|---|
| The guide is wrong, or 1.0.116's behaviour differs from it | Nothing is built on it before issue B's runs |
| Grok changes weekly, and a new version changes a field | An unknown event changes no state. The contract page records the version, and the tests are run again when a session's state looks wrong |
| The session can edit the hooks in its account folder, and other sessions share them | A manual session only, with a person at it. The files are written again at the next start. The harm is wrong state, not new rights. This is one reason why builds are out |
| The repo's own `.grok/` hooks and MCP servers run, since the worktree is trusted | The same as Claude's and Codex's in a manual session (AP14). They can read `XAI_API_KEY` if they take it from the process's environment |
| Grok loads MCP servers and permission rules from the person's `~/.claude` | It is what `grok` does outside Foundry. GK7 names the mode, so those files cannot turn the questions off by default. An allow rule there still applies |
| `account_turn_failed` for a sign-in that Grok could have refreshed | "Try again" is one press |

## Changes to other documents

| Document | Change | Issue |
|---|---|---|
| [agent-providers.md](agent-providers.md) | The Grok column takes the results of the runs. Out loses Grok Build and points here. S1 names GK4 as its exception | B |
| `AGENTS.md`, the area table and the contract test rule | This spec beside agent-providers.md, and the Grok contract test file | B |
| [ADR 0112](../adr/0112-foundry-never-holds-a-model-credential.md) | A bullet: Grok holds its own sign-in, and Foundry reads only whether the file is there and when it changed | D |
| [optional-gateway.md](optional-gateway.md), [ai-accounts.md](ai-accounts.md) | Step 3 and the Out line on Grok point here | H |
| `docs/guide/`, `docs/install.md`, `docs/feature-map/` | How to add an account, what a session can do, and one plan for one person | H |

## What merging this accepts

1. A Grok account belongs to one machine, with no order and no Disable (GK1).
2. A plan's status is judged from its sign-in file and its turns, since Grok has no check (GK4).
3. Sessions on one account share one hooks file (GK5).
4. A person runs the contract tests before anything is built, and they can block the spec (R1 to R3).

## The cut

| Issue | Content | Files | Waits for |
|---|---|---|---|
| A | The wire change, the refusals and the older machine | `crates/foundry-proto/src/factory.rs`, `crates/foundry-proto/src/messages.rs`, `crates/foundryd/src/api/accounts.rs`, `crates/foundryd/src/api/actions.rs`, `crates/foundryd/src/api/carry.rs`, `crates/foundryd/src/web_limits.rs`, `web/src/generated/` | B, #2157 |
| B | The contract tests and their page. A person runs them | `crates/foundryd/tests/grok_contract.rs` (*new*), `docs/grok-contract.md` (*new*) | none |
| C | Launch, resume, the account folder's files and the state table (GK5 to GK11) | `crates/foundryd/src/sessions/grok.rs` (*new*), `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/sessions/state.rs`, `crates/foundryd/src/sessions/hooks.rs` | A |
| D | Sign-in, keys, status, Remove and what a machine reports (GK1 to GK4, GK12, GK13) | `crates/foundryd/src/grok_auth.rs` (*new*), `crates/foundryd/src/accounts.rs`, `crates/foundryd/src/api/accounts.rs`, `crates/foundryd/src/sessions/claude.rs`, `crates/foundryd/src/factory/held.rs` | A |
| E | The web: New Session, and the section in Settings | `web/src/NewSession.tsx`, `web/src/Composer.tsx`, `web/src/ModelPicker.tsx`, `web/src/launch.ts`, `web/src/accounts.ts`, `web/src/SettingsAccounts.tsx`, `web/src/AddAccount.tsx` | A |
| F | The fake agent's Grok mode | `crates/foundry-fake-agent/src/main.rs` | B |
| G | Joins C, D and E, checks the start's refusals on the machine, adds the fleet tests and sets `GROK_OPEN` | `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/api/actions.rs`, `crates/foundry-proto/src/factory.rs`, `crates/foundryd/tests/fleet/` | C, D, E, F |
| H | The guide, the feature map and the other specs | `docs/` | G |

The Antigravity spec, a draft on 2026-12-27, changes the same files in its wire, web and join issues. When both are approved, Grok's A, E and G also wait for Antigravity's.
