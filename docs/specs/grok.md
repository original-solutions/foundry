# Grok sessions

Product: Foundry, a dark software factory that also runs manual sessions.

Status: built. See [docs/specs/README.md](README.md) for build status. This is step 3 of [optional-gateway.md](optional-gateway.md). It fits Grok Build (`grok`) to the shape in [agent-providers.md](agent-providers.md). It rests on the user guide that ships with Grok Build 1.0.116, read on 2026-12-27. The contract tests below settled what the guide leaves open. They were run on 2026-12-28 with 1.0.116, on macOS and Linux, and [grok-contract.md](../grok-contract.md) has every result. Tom approves this spec by merging its pull request. On 2026-12-28 he decided that a Grok session starts without asking for permission (GK6).

## Why

A person with a Grok plan cannot start a session in Foundry. They can open a plain shell and type `grok`, but Foundry then tracks no state: it cannot say that the session needs them, or that it is done.

agent-providers.md left Grok out because four things were `unknown` in xAI's web pages. The guide installed with the CLI answers three of them and gives a way to do the fourth:

| Was `unknown` | What the guide says | Where |
|---|---|---|
| S4, waiting for a person | `Notification` with `permission_prompt` "fires only when a permission UI is actually waiting" | `10-hooks.md`, Key Fields |
| S5, the last message | `Stop` carries `last_assistant_message`, cut at 32,768 characters | `10-hooks.md`, Stop Decision Control |
| S6, the transcript | Events carry `transcript_path` | `10-hooks.md`, the notes on Claude compatibility |
| S3, settings for one session | No file for one session: `GROK_CONFIG_PATH` drops hooks. But hooks load from `$GROK_HOME/hooks/`, `GROK_HOME` can be a folder that Foundry owns (GK4), and an environment variable sets each option Foundry needs (GK5) | `05-configuration.md`, `10-hooks.md` |

## Goal

- A person adds a Grok plan in Settings, through xAI's own sign-in.
- A person starts, watches and resumes a Grok session from the web on an account they pick.
- Foundry says when that session works, waits for the person and is done, as it does for Claude and Codex.
- Nothing changes for Claude, Codex or the person's own `~/.grok`, with one exception: installing a missing `grok` runs xAI's installer, which writes there ([ADR 172](../adr/0172-signing-in-to-grok-installs-a-missing-grok.md)).

## Out

- **API keys and endpoints.** A key is what factory work needs (AP-Q3), so it comes with the spec that adds that. A person with only a key keeps using a plain shell until then. It would also need care that a plan does not: Grok's background service hands a key to the commands it runs, and a sign-in made in a session outranks the key.
- Factory builds, scheduled tasks and any other start with nobody at the terminal, except a council seat. A council seat can run on Grok since 2026-12-30 (#2500). [council.md](council.md) CN2 has it.
- A shared order, Disable, or one account across machines (GK1).
- At limit for a Grok account (GK3).
- Foundry choosing the machine. A person names it, as for Codex.
- Grok on Vims, company sign-in (OIDC), and Grok's shared background service.

## Terms

- **Account folder**: `$FOUNDRY_HOME/accounts/<local id>`, mode 0700, as for Claude and Codex. For Grok it is the session's `GROK_HOME`.
- **Hook script** (*new*): `hooks/foundry.sh` in the account folder. It posts an event to the daemon.
- **Lessons**: the text `prepare_lessons` (`sessions/mod.rs`) makes for a manual session today. Claude gets it with `--append-system-prompt`.
- S, AP and A numbers are rows of [agent-providers.md](agent-providers.md) and [ai-accounts.md](ai-accounts.md). Names marked *new* are this spec's. Every other Foundry name is on `main` at `109b915a1`. R numbers are the contract tests below.

## Decisions

| # | Shape | Decision | Detail |
|---|---|---|---|
| GK1 | S1 | **A Grok account belongs to one machine** | It is an `AccountRecord` with `provider: grok` and `kind: subscription`, written by the machine that holds it and synced as every record is. The person types a label, kept in `email` as AP8 has it. The identity is `grok/<local id>`. A label is used once on a machine; on two machines it is two accounts. **No shared setting names a Grok account:** there is no order, Disabled set or Removed set for it. Those let the factory choose an account and the fleet agree on it. Here a person picks every time, except a council seat ([council.md](council.md), CN2). So a Grok account needs none of AP4's rules on edits, on copies for older machines and on listing a machine. One setting can name Grok, a council seat's `agent` ([council.md](council.md), CN1), and `GROK_SEATS_OPEN_SINCE` gives it AP4's rules on edits and on listing a machine, because a build before it reads the setting and refuses the seat. `grok` is not added to `PROVIDERS` (`accounts.rs`), and the checks and the choice of an account for Claude and Codex skip it. Grok has a check of its own (GK3) |
| GK2 | S1 | **Sign-in is `grok login`, in a terminal** | "Sign in" opens an ordinary terminal that runs `grok login --oauth` in the environment of GK5. A second button runs `grok login --device-auth`, for a machine whose browser is not the person's. `--oauth` is named because a bare `grok login` can open Cursor's page instead. **A machine without `grok` installs it first**, in the same terminal, from `https://x.ai/cli/install.sh`, and then runs the same command ([ADR 172](../adr/0172-signing-in-to-grok-installs-a-missing-grok.md)). The installer gets none of the names GK5 sets, and it gets `GROK_BIN_DIR` set to `$HOME/.local/bin`, where the daemon looks. A failed or cancelled install leaves no folder and no record, and changes nothing for an account already there. **A label the machine already has signs in again** in that account's folder, as AP8 has it: "Sign in again" on a row sends its label, its conversations stay, and a cancelled one changes nothing in Foundry. When Grok had already written a new sign-in to that folder, and the sign-in then ended without exit code 0 or was ended at its deadline, the account's status does not change and the outcome says that Grok wrote a new login it did not confirm (`GROK_AGAIN_NOT_CONFIRMED`, `accounts.rs`). When the folder held a sign-in and holds none at the end, the outcome says that the old login is gone (`GROK_AGAIN_LOGIN_GONE`), and the next check makes the account Signed out (GK3). **A new label** gets a new folder. Its record is written when the sign-in is Ready (GK3), and a cancelled one leaves no folder and no record. **A removed label** comes back with its old folder, as A15 has it. Foundry never opens, copies or sends `auth.json` |
| GK3 | S1 | **Status comes from the sign-in file and from turns** | Grok has no command that says whether a sign-in works, and S1 allows no subscription without one. This is the exception. **Ready:** `grok login` ended with exit code 0, and `auth.json` is there and is not the file that was there when it opened (`login_file`, `codex_auth.rs`, which reads the file's details and never its content). A cancelled one ended with 130 in the runs. **Signed out:** `auth.json` is not there or is at most 2 bytes long, checked at each start and by Grok's own check, every five minutes. A check that fails for another reason changes nothing, and finding the file never changes a status. The size counts because a cancelled `grok login --oauth` leaves an `auth.json` of 2 bytes in a new folder, which holds no sign-in. **Failed:** a turn ended with `authentication_failed`. The runs could not produce that turn: a running Grok kept answering after `grok logout` and with `auth.json` gone (R10). So the rule rests on Grok's guide. The next completed turn or a new sign-in makes it Ready. While it is Failed, a start is refused with `account_turn_failed` and "Try again", as AP16 has it. **Any other failed turn changes no account.** Grok reports a busy server as `rate_limit` too, so that class says nothing about the plan, and a Grok account is never At limit. The person reads Grok's message in the terminal |
| GK4 | S3 | **One hooks file for each account, and the session is told apart by its environment** | Foundry writes `hooks/foundry.json` and `hooks/foundry.sh` in the account folder when it makes the folder, and again before a start when they differ from what this build writes, each in one rename. They are the same for every session. The script posts with the curl settings file named by `FOUNDRY_HOOK_CONFIG` (*new*), which each session has in its environment, and it does nothing when that is unset. A sign-in never has it. Each entry in the hooks file has a `timeout` of 3 seconds, since Grok's own for `Stop` is 600. So there is no file per session to write, sweep or remove. The curl settings file, with the session's token, stays where Claude's and Codex's are. A council seat adds a second pair, `hooks/foundry-seat.json` and `hooks/foundry-seat.sh`, which is also the same for every session and does nothing outside a seat ([council.md](council.md), CN2). It is open since 2026-12-30; until then the constant `GROK_SEATS_OPEN`, now gone, held it back |
| GK5 | S3 | **Foundry's options are environment variables, and nothing else of Grok's is inherited** | **Set**, for a session, a sign-in, `grok models` and `grok --version`: `GROK_HOME`, which is the account folder, and for `grok --version` an empty folder of Foundry's own, since a machine may have no account yet; `GROK_SHARED_DAEMON=0`, so each session keeps its own environment; `GROK_DISABLE_AUTOUPDATER=1`, so a session does not replace the machine's `grok`; `GROK_RESUME_CUT_OFF_TURN=0`, so a resume does nothing until the person asks; `GROK_ASK_USER_QUESTION_TIMEOUT_ENABLED=0`, because Grok otherwise stops waiting for the person after 30 minutes; and `GROK_CLAUDE_HOOKS_ENABLED=0` and `GROK_CURSOR_HOOKS_ENABLED=0`, because Grok otherwise runs hooks written for another agent. The guide says that each outranks the config file. **Removed**, with `/usr/bin/env -u` as AP10 has it: `REMOVED` (`sessions/codex.rs`), and every name in the daemon's environment that starts with `GROK_`, `XAI_` or `CURSOR_`, or is `FOUNDRY_HOOK_CONFIG` or `FOUNDRY_SEAT`. A council seat also loses `GH_TOKEN` and `GITHUB_TOKEN` ([council.md](council.md), CN2). A name that this row or GK4 sets is never passed to `-u`, which would take Foundry's own value away. That covers a key, a sign-in file elsewhere, a company sign-in and any option that a later version adds. So nothing the daemon happens to hold pays for a session or takes its sign-in. **Foundry writes no `config.toml`.** The one in the account folder is Grok's and the person's: `/settings` and themes last there. So what Foundry answers for is which account folder a session gets, and that nothing of the daemon's reaches it. A person who writes a key or another sign-in command into that `config.toml` has changed what pays, as they could in `~/.codex` or `~/.claude`. `docs/guide/` says so |
| GK6 | S2 | **Launch** | `grok --trust --permission-mode bypassPermissions -m <model> --effort <effort> --rules <lessons> <prompt>`, in the worktree. A resume has `--resume <conversation>`, where the conversation is the `session_id` of the hooks, on the account of the session it continues and on that session's machine. It is refused when that account was removed (`account_removed`) or is Signed out, and allowed when it is Failed, as AP16 has it. `--trust` is needed: Grok runs no hook, not even the account folder's, in a folder that is not trusted. Every session's worktree is trusted, as AP14 has it for Codex. **`--permission-mode bypassPermissions` makes Grok edit and run commands without asking.** Tom decided on 2026-12-28 that sessions on Foundry do not stop to ask. Every Grok session is one that a person starts (Out), except a council seat ([council.md](council.md), CN2). The cost: there is no sandbox, and nobody checks a call before it runs. Grok still asks the person questions of its own (R8). **A resume always starts without asking too**, also when the person had turned asking on before the session ended. When a person turns asking on in the terminal, an approval shows as Waiting for you. **Three things were not tested, so nobody should rely on them:** that a subagent also runs without asking under this command, that a `deny` rule still applies, as Grok's guide says, and that turning asking on in the terminal makes Grok ask. One run speaks against the last: with `bypassPermissions` in `~/.claude/settings.json`, Grok edited without asking on macOS even when it was started with `--permission-mode default` ([grok-contract.md](../grok-contract.md)). `--rules` is Grok's `--append-system-prompt`. With no model, effort, lessons or prompt, that part is left out. **A council seat has another command**, with a list of read tools and a sandbox profile ([council.md](council.md), CN2). It is open since 2026-12-30; until then the constant `GROK_SEATS_OPEN`, now gone, held it back |
| GK7 | S2 | **The first message** | It goes in the arguments when it is one line of at most `LINE_AT_MOST` characters, has a space in it and does not start with `-`. Any other goes in a 0600 file, with the line "Read the file \<path> and follow it.", as for Codex (`first_message`, `sessions/codex.rs`). The last two conditions keep Grok from reading a message as a flag or as a command such as `models` |
| GK8 | S4 to S6 | **State comes from the hooks alone, through one translator** | `sessions/grok_events.rs` (*new*) runs before anything else in `hooks::hook` reads a Grok session's payload. It gives the hook that the table below names, with the payload in the form Foundry reads today, or drops both. `Hook::from_payload` is not used for Grok: it would read a running subagent as `StopAwaitingBackground`. A dropped event reaches nothing: not the state, the brief, the turns, the conversation or the account. So those need no rule of their own for Grok. `backgroundTasks` and `sessionCrons` are kept, in Claude's spelling, for one use: whether a session is at rest (`at_rest_after`, `sessions/state.rs`). They never choose the state. The last message comes only from a `Stop` that the table takes. `transcript_path` goes where Claude's goes. A `SessionStart` can come without it, as it did on Linux, and then a later event gives it. Foundry never parses the transcript |
| GK9 | S9 | **What a machine reports** | Its entry in `MachineHeld.agents` (AP6) has the version from `grok --version`, and the models of the Grok accounts signed in on that machine. Foundry reads them with `grok models` (R7), once for each account, as that account: `GROK_HOME` is the account's own folder and the rest is as GK5 has it. It reports each model once, from all of them, and never which account offers it. The names are the lines under `Available models:`, without the mark and without ` (default)`. Output that says `You are not authenticated.` gives no models, although it lists some and ends with exit code 0. An account is read again when `grok` changes, when its sign-in file changes, and every five minutes. A signed-out or removed account's models leave the list. A failed read gives no models for that account alone, is logged once without the account's label or folder, and is tried again after a minute. It changes no account's status. The person picks a model from the list, and a stored one that is not in it is still shown and kept. When no machine reports any, the model is free text. Empty means Grok's own default, except in a council seat, which needs a model. Every effort in `EFFORTS` is offered for each model. **The oldest version is 1.0.116, the one the contract tests ran on.** A newer one is accepted |
| GK10 | none | **Remove** | Remove on an account's row marks the record removed. The folder stays, with its sign-in and conversations, and running sessions are not touched, as A14 has it. The account's own machine does it, by the route *new* `POST /api/machines/{id}/accounts/{account}/remove`, which is carried to that machine as a sign-in is |
| GK11 | none | **Skills and the repo's own files** | Grok reads `AGENTS.md`, its own skills folders and Claude's (`~/.claude/skills`, `.claude/skills`), not the machine's hub stage. New Session says so when the machine has a hub: "Grok reads its own skills folders, not this machine's skills hub." |
| GK12 | none | **The gateway is not used** | A Grok session never uses it, as a Codex session does not (AP23). Code on `main` that says "not Codex" and means "Claude" says Claude instead: the gateway's recovery and the wait for a first prompt (`sessions/mod.rs`) |

### State

| Grok's event | Foundry state |
|---|---|
| `SessionStart` | Idle when Starting |
| `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `PostToolUseFailure` | Working |
| `PreToolUse` for the question tool (`ask_user_question` or `AskQuestion`) | Waiting for you. The main agent's question does this from any live state, Idle too, since it shows that a turn runs. A subagent's does it from Starting, Working or Stuck only. Its `PostToolUse` makes it Working again. No question is kept in a file, as a factory session's is: no Grok session is a factory session (Out), except a council seat ([council.md](council.md), CN2) |
| `Notification` with `permission_prompt` | Waiting for you, from Starting, Working or Stuck, as for Claude |
| `Notification` with `idle_prompt` | Idle, from Working or Stuck only, and it completes no turn. It is the only sign of a turn that sent none of the three reports below. Claude's `IdleNotice` changes no state, so this is a hook of its own (*new*) |
| `Stop` with `reason: "end_turn"` | Idle, with the last message |
| `StopFailure` | Idle, as a failed turn, with `error` as its class, or `unknown` for one Foundry does not have. The class reaches the account (GK3), in a manual session too. The error's text is dropped, in `errorDetails` and in `lastAssistantMessage`, which holds it here |
| `StopCancelled` | Idle. A person or Grok stopped the turn, so it is neither completed nor failed |
| Everything else: any other `Notification`, such as the `elicitation_dialog` that Grok sends beside a question's `PreToolUse`, a `Stop` with another `reason`, `SessionEnd`, an event this build does not know | Dropped. Grok sends the last `Stop` and `SessionEnd` as the session closes, and the terminal's exit finishes it |

- **A subagent's events are dropped**, which are those with a `subagentType`, except for its question, which acts as the session's own. They have the subagent's own `session_id` and no `subagentId`. Its other events do one thing: they end a wait of its own, which makes the session Working when no other wait is open. They never count as the newest `session_id` or `promptId` of the session. When the main turn is already Idle, a subagent's question does not show, as with Claude today.
- **A subagent's request for approval looks like the main agent's.** Its `permission_prompt` has the main `session_id` and nothing that names a subagent (R3), so Foundry cannot drop it and treats it as the main agent's. That has three limits, and `docs/guide/` says them. After the person answers, the session stays Waiting for you until the main agent's next event. When the main agent sends an event or ends its turn before the person answers, the session stops showing Waiting for you while the subagent still waits. When the main turn is already Idle, the request does not show. These limits exist only when Grok asks. Turning asking on is meant to make it ask, and GK6's command is meant to keep a subagent from asking, but neither was tested (GK6). When Grok was started with `--permission-mode default`, it also asked before it started a subagent, and that request is the main agent's own.
- **A wait belongs to the one who asked**, the main agent or one subagent (its own `session_id`). A tool event of another leaves it alone. It ends with a later event of the one who asked, or with a main turn that starts or ends. When a request does not say who asked, it is the main agent's.
- **A turn that ends with a subagent still running is Idle.** When the subagent wakes the session, the next event makes it Working. Holding it at Working could fight `idle_prompt`, and nobody is needed in the meantime.
- **A late report is dropped.** Grok can send a turn's report after the next prompt. Foundry keeps the `promptId` of each `UserPromptSubmit` in memory while the session runs, and forgets them when the `session_id` changes, as `/new` and `/clear` change it. A `Stop`, `StopFailure` or `StopCancelled` is dropped when its `promptId` is one of those and not the newest. One with an id never seen counts, as the guide says it should: an interrupted shell command sends one with no prompt before it. One with no id counts too. A report whose `session_id` is not that of the newest `SessionStart` or `UserPromptSubmit` belongs to a conversation that was replaced, and is dropped first.
- **The hook prints nothing and exits 0**, because `Stop` and `PreToolUse` read its output. It posts as Codex's short hooks do (`one_try`, `sessions/codex.rs`), once and for at most 2 seconds, since Grok's turn waits for it. When a `Stop` is lost, a later `idle_prompt` makes the session Idle. It does not bring back the last message.
- **A repo's own hook can keep a turn going after `Stop`.** The session then shows Idle until its next tool event, as a Claude session does.
- `Event::Output`, `Event::Stalled` and `Event::Exited` stay as they are.

### The wire change

One issue (A) lands all of it, behind `GROK_SINCE` (*new*), set as `AGENTS.md` says.

| Type | Change (*new*) |
|---|---|
| `Provider`, `crates/foundry-proto/src/factory.rs` | variant `Grok`, written `grok`. An older build reads it as `Unknown` and leaves the record alone |
| `GROK_OPEN`, same file | One `bool` constant, now gone. It was `false` until issue G shipped Grok. While it was `false` the web showed nothing new, and a start, a resume or a sign-in was refused with "This build cannot run Grok yet." |
| `GROK_SEATS_OPEN`, same file | One `bool` constant, now gone. It was `false` until Grok seats shipped on 2026-12-30. While it was `false`, a council seat on Grok was refused with "This build cannot run Grok seats yet." ([council.md](council.md), CN2) |

- **An older machine.** A start, a resume, a sign-in or a Remove for a machine below `GROK_SINCE` is not sent: "\<machine> runs an older Foundry, which cannot run Grok. Update it first." A machine below `INSTALL_GROK_SINCE` cannot install `grok`, so the web offers it for a sign-in only when it already has `grok`.
- **Every place that takes only some providers says so, at the daemon and not only in the web.** The account order, Disable, Enable, the defaults and the fleet-wide Remove refuse `grok` with "A Grok account belongs to one machine.", both where they are asked and where the coordinator judges an edit. The key route refuses it with "Foundry runs Grok on a plan only." A council seat's `agent` can name it, with a model and an effort ([council.md](council.md), CN1); a save that sets it, and a seat that starts on it, are taken since 2026-12-30, when the constant that held them back, `GROK_SEATS_OPEN`, turned `true`; it is gone since. Builds have no field that could name it, and a scheduled task runs Claude.

### What the web shows

**New Session** offers Grok on a named machine, with the model, the effort and the account. The first account by label is picked, and the person can pick another. When that machine has no Claude account and no gateway, the first one by label that can start is picked instead, and the form can start on Grok ([new-task.md](../feature-map/new-task.md)). A start always names its account. It is refused, in the web and by the machine, with the first of these that holds:

| When | Words |
|---|---|
| No `grok` | "Grok is not installed on \<machine>." |
| Below the oldest version | "Grok on \<machine> is \<version>. Foundry needs \<oldest> or later. Run `grok update` there." |
| No account, or it was removed | "No Grok account on \<machine>." with "Add account" beside it |
| The account is Signed out | "\<label> is signed out on \<machine>." with "Sign in again" |
| The account is Failed | `account_turn_failed`'s sentence, with "Try again" |

This is for a start. A resume follows GK6.

**Settings, AI accounts** has a Grok section with one row for each account: its label, machine and status, with "Sign in again" and "Remove". There are no arrows and no Disable. Add account shows a machine without `grok` as `online, installs Grok`, or as `Grok not installed` when it is at least `GROK_SINCE` and below `INSTALL_GROK_SINCE`. A machine below `GROK_SINCE` is shown as `older Foundry`. Neither of the last two can be picked. The form's help reads: "A Grok plan runs the sessions you start on this machine, and council seats set to Grok, which start on their own. Use your own plan: xAI does not allow an account to be shared."

## xAI's terms

Read on 2026-12-22 and quoted in agent-providers.md under "xAI". They forbid sharing an account and "unauthorized automated or non-human means". This spec runs the unmodified `grok` with a person at the terminal, through its own flags and hooks, and Foundry never reads the sign-in. A council seat is the exception: it starts with nobody at the terminal. xAI has not said that this is allowed, and the risk is to the plan of the person whose account it runs on (Risks, and AP-Q3 in agent-providers.md). A fleet that several people share must not run Grok on one person's plan. `docs/guide/` says so.

## Tests

- **Unit:** every row of the state table and every bullet under it; that a dropped event changes no state, brief, turn, conversation or account; the arguments for a start and a resume, each with `--permission-mode bypassPermissions` once; each condition of GK7; the environment, with a daemon that holds `XAI_API_KEY`, `GROK_AUTH_PATH`, `GROK_OIDC_ISSUER` and a `GROK_` name nobody has heard of; GK3 for each pair of file and turn, and that `rate_limit` changes no account; each refusal under "The wire change".
- **Fake agent:** a Grok mode that reads `GROK_HOME`, runs the hooks file, writes a transcript and sends payloads of the shape recorded in `docs/grok-contract.md`, with values of its own.
- **Fleet:** one session that starts and runs a command with no approval, waits on a question, waits for an approval as it does when the person has turned asking on, ends a turn, is cancelled and is resumed; two sessions at once on one account; and a start for an older machine that is refused.
- **Contract:** `crates/foundryd/tests/grok_contract.rs` (*new*), `#[ignore]`, run by hand with `FOUNDRY_GROK_CONTRACT=1` on a Mac and a Linux machine, on a plan. Each run uses GK5's environment and GK6's exact command, except that R3 starts with `--permission-mode default`, because it needs a request for approval, and that R3 and R4 have a home whose Claude settings allow nothing. `docs/grok-contract.md` (*new*) records the version, the payloads with personal details removed, and these answers:

| # | Question | If the answer is no |
|---|---|---|
| R1 | Do two sessions at once on one account each post with their own `FOUNDRY_HOOK_CONFIG`? | **Blocked** |
| R2 | Does GK6's command, in a worktree that was never trusted, open the terminal app, send the prompt as the first turn and run the hooks from `SessionStart` on, with no question about trust? The account has had its first start already (R12) | **Blocked** |
| R3 | Started with `--permission-mode default` and a home whose Claude settings allow nothing, does `permission_prompt` arrive for an approval of a command and of an edit? For a subagent's, do the request and the subagent's later tool events carry the same `subagentId`, while another subagent works? | **Blocked** for the main agent's, which passed. A subagent's was a no: its request does not name it. It shows as the main agent's, as "State" says, and `docs/guide/` says so |
| R4 | Started with GK6's command, does Grok edit and run a command without asking, and do the hooks still run from `SessionStart` on? Until 2026-12-28 this row asked the opposite, and the answer was a no ([grok-contract.md](../grok-contract.md)) | **Blocked** |
| R5 | After `grok login --oauth`, and after `--device-auth`, is `auth.json` in the account folder, and are the person's `~/.grok` and its sign-in unchanged? Does a cancelled `grok login` end with another exit code than 0? Is the trust recorded in the account folder too? | **Blocked** |
| R6 | Does a completed turn send `Stop` with `reason: "end_turn"`, and a cancelled one `StopCancelled`, each with the prompt's `promptId`? | **Blocked** |
| R7 | What do `grok --version` and `grok models` print? | The version is needed for GK9: **blocked** without it. Without the models, or when they cannot be read, the model is free text |
| R8 | Does a question to the person send `PreToolUse` and its answer `PostToolUse`? Under which tool name? | The run is made again with `GROK_ASK_USER_QUESTION=0`, which the guide says turns the tool off. If Grok then asks in its message and ends its turn, GK5 sets that too. If not: **blocked** |
| R9 | Does `--resume` with the hooks' `session_id` continue that conversation, with the hooks? | Resume is not offered |
| R10 | Does an ended sign-in give `StopFailure` with `authentication_failed`? | Failed is never set. The person reads Grok's message |
| R11 | Do `/new` and `/clear` keep the hooks, and does the next prompt carry the new `session_id`? | The guide says to start a new session instead |
| R12 | After a sign-in, does the first start in a new `GROK_HOME` send the prompt and run the hooks, once the person has answered whatever it asks? | The sign-in's terminal is made to go on to `grok` itself, where the person answers, and the first start is run again. If the prompt is then sent and the hooks run from `SessionStart` on, GK2 says so. If not: **blocked** |

**The answers, from 2026-12-28, are the same on both systems.** Every row passed, except R3's part on a subagent, which is a no, and R10, which was not produced. No row is blocked. The second tries of R8 and R12 passed too, but their first tries did, so nothing changes.

**Issue B, these runs, comes first, and every other issue waits for it.** Blocked means that this spec stops and comes back to Tom with the result. Any other "no" is written into this spec, with the fallback named above, in issue B's own pull request. The issues that build it are filed after that merges, so no builder picks a fallback.

## Risks

| Risk | What limits it |
|---|---|
| The guide is wrong, or 1.0.116's behaviour differs from it | Issue B's runs come before any build |
| Grok changes weekly, and a new version changes a field | An unknown event changes no state. The contract page records the version, and the tests are run again when a session's state looks wrong |
| The session can edit the hooks in its account folder, and other sessions share them | A manual session, with a person at it. A council seat uses the same folder, but it has no tool that writes, and its sandbox profile grants no write to the hooks. The files are written again at the next start. The harm is wrong state, not new rights. This is one reason why builds are out |
| The repo's own `.grok/` hooks and MCP servers run, since the worktree is trusted | The same as Claude's and Codex's in a manual session (AP14) |
| A command the model runs can read the account folder's `auth.json` | The same as Claude's and Codex's sign-ins today: every one of them is a file of the machine's user |
| **Grok edits files and runs commands without asking.** There is no sandbox, and nobody checks a call before it runs. A wrong command, or one that a file or web page talks the model into, runs with all the rights of the machine's user | Nothing in Foundry stops it. Tom accepted this on 2026-12-28 for sessions that a person starts. Turning asking on in the terminal and a `deny` rule were not tested, so neither counts as a limit (GK6), and a resume starts without asking again. `docs/guide/` tells the person. Builds and scheduled tasks stay out. A council seat has a sandbox and a check before every call ([council.md](council.md), CN2), and those are its limits: it is open since 2026-12-30 |
| xAI's policy forbids "unauthorized automated or non-human means", and a session that never asks can work for a long time with nobody looking | A person starts each session and gives it its prompts, in the unmodified `grok`. This is not xAI's word that it is allowed. A council seat does start on its own. Tom opened it on 2026-12-30 knowing that xAI has not said it is allowed; the risk is to his Grok plan. AP-Q3 is still a no for builds and scheduled tasks |
| Grok loads MCP servers and allow rules from the person's `~/.claude` | It is what `grok` does outside Foundry. A `bypassPermissions` there made Grok edit without asking even with `--permission-mode default`, so a person who turns asking on may still not be asked |

## Changes to other documents

| Document | Change | Issue |
|---|---|---|
| [agent-providers.md](agent-providers.md) | The Grok column takes the results of the runs. Out loses Grok Build and points here. S1 names GK3 as its exception | B |
| `AGENTS.md`, the area table and the contract test rule | This spec beside agent-providers.md, and the Grok contract test file | B |
| agent-providers.md, AP16 | It calls the branches for a Failed subscription dead and asks a follow-up to remove them (`fails_by_turn`, `signInLines`). Grok uses `fails_by_turn`, so that line goes. It does not use `signInLines`: Settings shows a Grok account's status in `GrokRow` (`web/src/SettingsAccounts.tsx`) | D |
| [ADR 0112](../adr/0112-foundry-never-holds-a-model-credential.md) | A bullet: Grok holds its own sign-in, and Foundry reads only the file's details and never its content | D |
| [optional-gateway.md](optional-gateway.md), [ai-accounts.md](ai-accounts.md) | Step 3 and the Out line on Grok point here | H |
| `docs/guide/`, `docs/install.md`, `docs/feature-map/` | How to add an account, what a session can do, and one plan for one person. The guide says: "Grok edits files and runs commands without asking, and there is no sandbox." It also says that a resume always starts without asking, what was not tested (GK6), and the three limits of a subagent's request ("State") | H |

## What merging this accepts

1. Grok runs on a plan only. API keys wait for the spec that adds factory work (Out).
2. A Grok account belongs to one machine, with no order and no Disable (GK1).
3. An account's status is judged from its sign-in file and its turns, since Grok has no check (GK3).
4. Sessions on one account share one hooks file (GK4).
5. A person runs the contract tests before anything is built, and they can block the spec.
6. A Grok session runs without asking for permission, with no sandbox, and so does every resume (GK6). Tom decided this on 2026-12-28.

## The cut

| Issue | Content | Files | Waits for |
|---|---|---|---|
| B | The contract tests, their page, and the results written into this spec. A person runs them | `crates/foundryd/tests/grok_contract.rs` (*new*), `docs/grok-contract.md` (*new*), `docs/specs/grok.md`, `docs/specs/agent-providers.md`, `AGENTS.md` | none |
| A | The wire change, the refusals and the older machine | `crates/foundry-proto/src/factory.rs`, `crates/foundry-proto/src/messages.rs`, `crates/foundryd/src/api/accounts.rs`, `crates/foundryd/src/api/actions.rs`, `crates/foundryd/src/api/carry.rs`, `crates/foundryd/src/coordinator/edit_rules.rs`, `crates/foundryd/src/web_limits.rs`, `web/src/generated/` | B, #2157 |
| C | Launch, resume, the environment, the hooks files and the translator (GK4 to GK8, GK12) | `crates/foundryd/src/sessions/grok.rs` (*new*), `crates/foundryd/src/sessions/grok_events.rs` (*new*), `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/sessions/state.rs`, `crates/foundryd/src/sessions/hooks.rs`, `crates/foundryd/src/sessions/brief.rs` | A |
| D | Sign-in, status, Remove and what a machine reports (GK1 to GK3, GK9, GK10) | `crates/foundryd/src/grok_auth.rs` (*new*), `crates/foundryd/src/lib.rs`, `crates/foundryd/src/accounts.rs`, `crates/foundryd/src/terminals.rs` (the exit code of a sign-in's terminal, which it drops today), `crates/foundryd/src/api/accounts.rs`, `crates/foundryd/src/api/carry.rs`, `crates/foundryd/src/sessions/claude.rs`, `crates/foundryd/src/factory/held.rs`, `crates/foundryd/src/daemon.rs`, `docs/adr/0112-foundry-never-holds-a-model-credential.md`, `docs/specs/agent-providers.md` | A, C |
| E | The web: New Session, and the section in Settings | `web/src/NewSession.tsx`, `web/src/Composer.tsx`, `web/src/ModelPicker.tsx`, `web/src/launch.ts`, `web/src/accounts.ts`, `web/src/SettingsAccounts.tsx`, `web/src/AddAccount.tsx` | A |
| F | The fake agent's Grok mode | `crates/foundry-fake-agent/src/main.rs` | B |
| G | Joins C, D and E, checks the start's refusals on the machine, adds the fleet tests and sets `GROK_OPEN` | `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/api/actions.rs`, `crates/foundryd/src/daemon.rs`, `crates/foundry-proto/src/factory.rs`, `crates/foundryd/tests/fleet/`, `web/src/generated/limits.ts` | C, D, E, F |
| H | The guide, the feature map and the other specs | `docs/` | G |

The Antigravity spec, a draft on 2026-12-27, changes the same files in its wire, web and join issues. When both are approved, Grok's A, E and G also wait for Antigravity's.
