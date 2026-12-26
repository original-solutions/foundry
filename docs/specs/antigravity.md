# Antigravity sessions

Product: Foundry, a dark software factory that also runs manual sessions.

Status: draft. See [docs/specs/README.md](README.md) for build status. Phase 4 of [onboarding-personas.md](onboarding-personas.md). It fits Antigravity CLI (`agy`) to the shape in [agent-providers.md](agent-providers.md) and rests on the runs in [antigravity-contract.md](../antigravity-contract.md). Tom approves it by merging its pull request.

## Why

A person who has only a Google plan cannot start a session in Foundry. They can open a plain shell and type `agy`, but Foundry then tracks no state: it cannot say that the session needs them, or that it is done. The runs of 2026-12-27 showed that `agy` 1.6.4 gives Foundry what a manual session needs.

## Goal

- A person starts, watches and resumes an Antigravity session from the web, on the Google account that `agy` is signed in to on that machine.
- Foundry says when that session works, waits for the person and is done, as it does for Claude and Codex.
- A person signs in from Settings, through Google's own flow.
- Nothing changes for Claude or Codex.

## Out

- Council seats, factory builds, scheduled tasks and any other start with nobody at the terminal. S7 and S8 of the shape are still `unknown` for `agy`, and AP-Q2 is not confirmed.
- More than one Google account on a machine (AG1).
- A Gemini API key as an account.
- Gemini CLI. Foundry does not support it.
- At limit and Failed for a Google account. `agy` shows its own message in the terminal.
- Foundry choosing the machine. A person names it, as for Codex.
- Antigravity on Vims.
- `agy`'s remote agents, web UI and shared server.

## Terms

- **Session folder** (*new*): `$FOUNDRY_HOME/agy/<session>/`, mode 0700. It holds what Foundry writes for one Antigravity session.
- **Status command** (*new*): the command `agy` runs with its state as JSON, set by `statusLine` in its settings.
- S, AP and A numbers are rows of [agent-providers.md](agent-providers.md) and [ai-accounts.md](ai-accounts.md). Names marked *new* are this spec's. Every other name is on `main` at `109b915a1`.
- A row number, such as "row 2", is a line of "Results" in [antigravity-contract.md](../antigravity-contract.md). G numbers are the contract tests below.

## Decisions

| # | Shape | Decision | Detail |
|---|---|---|---|
| AG1 | S1, S3 | **One Google account for each machine: the one `agy` is signed in to** | `agy` has no setting for a folder per account. A second account needs a second `HOME`, which also moves Git, SSH and every tool the session runs, and two accounts at once were never tested (rows 13 to 15). So Foundry runs `agy` in the person's own `HOME`. It makes no `AccountRecord`, order, Disable or Remove for it. A session's record has `provider: antigravity` and no `account`. A sign-in the person already has works at once |
| AG2 | S1 | **Sign-in is `agy` itself, in a terminal** | "Sign in" opens an ordinary terminal on the machine that runs `agy --no-server` in an empty folder that its `--settings` trusts. A signed-out `agy` asks for the sign-in first, and then shows its first-run setup: a colour scheme, Google's Terms of Service and a choice about data use. `agy login` leaves that setup for the first session, where it would stop the person's first prompt. The person answers all of it. Foundry never answers, skips or copies it, and never opens a file that holds the sign-in. When the terminal ends, the machine reads its status again (AG3) |
| AG3 | S1 | **Status is an exit code** | Foundry runs `agy login --status`, at most 10 seconds, and reads only the exit code: 0 is signed in, 1 is signed out, and any other code or no answer leaves the status as it was. The text has the person's email address, so Foundry does not keep it. **On Linux,** when the first try says 1, Foundry tries once more with `SSH_CONNECTION=1`. With no keyring, `agy` reads its sign-in file only when that variable is set, and no page says so. When the second try says 0, the machine is signed in and every `agy` that Foundry starts there gets `SSH_CONNECTION=1`. When the first try says 0, none does. The sign-in terminal on Linux always gets it, so that `agy` prints a link instead of opening a browser on the server. A variable of that name that the daemon already has is left as it is |
| AG4 | S2, S9 | **What a machine reports** | Its entry in `MachineHeld.agents` (AP6) has the version, the models and `signed_in` (*new*). The models are the first column of `agy models`, which prints an id, a tab and a name. An id already names its effort, such as `gemini-4-neon-low`, so no efforts are reported and the web hides the effort control, as S2 allows. When the command fails, the list is empty and the model is free text. **The oldest version is 1.6.4,** the one that was tested. `agy` updates itself, so a newer one is accepted |
| AG5 | S2, S3 | **Launch** | `agy --no-server --model <model> --settings <session folder>/settings.json --add-dir <session folder> -i <prompt>`, in the worktree. Resume adds `--conversation <id>` (row 17). `--no-server` keeps the session in its own terminal's process. Foundry passes no `--mode` and no permission rule, so the person's own settings decide what `agy` asks about. The first message follows Codex's rule (`first_message`, `sessions/codex.rs`): one short line goes in the arguments, and any other goes in a 0600 file with the line "Read the file \<path> and follow it." That file is in the session folder, which `agy` may read without asking. The names in `REMOVED` (`sessions/codex.rs`) and `GEMINI_API_KEY` are taken out of the environment, so a key that the daemon happens to hold never pays for a session the web says is on the Google account |
| AG6 | S3 | **The session folder** | `settings.json` has only `trustedWorkspaces`, naming the worktree and the session folder, and `statusLine`, with `stack_with_default: true` so that `agy`'s own line stays. Without the trust, `agy` stops at a question before its first turn. `.agents/hooks.json` has the hooks, and `lessons.json` the lessons. The curl settings with the session's token stay where Claude's and Codex's are. A resume gets a new folder of its own. The folder is removed when the session's record is removed, and a sweep at daemon start removes one that has no record, with the same care as `codex::sweep`. A start that fails leaves no folder. The person's own `hooks.json` and `settings.json` are never written |
| AG7 | S4 | **State comes from the hooks and the status command** | No hook marks an approval prompt (row 1). The status command does, with `tool_confirmation_pending` (row 2), and it is the only sign of a cancelled turn (row 7). It is a documented interface that `agy` runs with JSON on its input, so this is not reading the screen. AP12 and the invariant in `AGENTS.md` gain it, for Antigravity only. The map is below |
| AG8 | S4 | **One translator** | `sessions/antigravity_events.rs` (*new*) turns each payload into the event form Foundry reads today (`hook_event_name`, `session_id`, `prompt`, `tool_name`, `tool_input`, `transcript_path`, `last_assistant_message`). The brief, the turns and the conversation id then need no rule of their own. From the status command it takes `agent_state` and `tool_confirmation_pending` and drops the rest unread, before anything is logged or kept: the input has the person's email address, plan and quota |
| AG9 | S5, S6 | **The last message is read from the transcript, and nothing else is** | `Stop` does not carry it, but it is on the transcript's last line when `Stop` fires (rows 5 and 6). S6 says that Foundry never parses another agent's transcript. This is the one exception. On `Stop`, Foundry reads the last line of the file at `transcriptPath`, and takes `content` when `type` is `PLANNER_RESPONSE`, `source` is `MODEL` and `status` is `DONE`. It reads only a regular file inside `~/.gemini/antigravity-cli/brain/<conversationId>/`, and at most its last 256 KB. Anything else, such as a new format, means no last message, which S5 allows for a manual session. The state never depends on it |
| AG10 | S3 | **Lessons come through `SessionStart`** | The hook posts the event and then prints `lessons.json`, which holds one `injectSteps` entry with a `systemMessage`. A run on 2026-12-27 followed one. With no lessons it prints `{}` |
| AG11 | none | **Skills** | `agy` reads its own skills folders, not the machine's hub stage. New Session says so when the machine has a hub: "Antigravity reads its own skills folder, not this machine's skills hub." |
| AG12 | none | **The gateway is not used** | An Antigravity session never uses it, as a Codex session does not (AP23) |

### State

The status command runs when `agy`'s state changes, at most once every 300 ms. A post can be lost, or arrive after a later one of the other kind. So each row says what is true now, not what changed, and a question is remembered until something closes it.

| What arrives | Foundry state |
|---|---|
| Status `authenticating` or `initializing` | No change |
| Status with `tool_confirmation_pending: true` | Waiting for you |
| Status `working` | Working, unless a question is open |
| Status `tool_use` with nothing pending, `reviewing`, `error`, or a value this build does not know | No change |
| Status `idle` | Idle. It closes a question and the turn |
| `SessionStart` | Idle when Starting |
| `PreInvocation` | Working. The first one while no turn is open opens a turn: it is the `UserPromptSubmit`, with `lastUserInput` as its prompt and `conversationId` as the conversation |
| `PreToolUse` for `ask_question` | Waiting for you. It opens a question |
| `PreToolUse` for any other tool | Working |
| `PostToolUse` | Working. It closes a question |
| `Stop` | Idle, with the last message (AG9). It closes a question and the turn |
| `Stop` with `terminationReason: "ERROR"` | Idle. The turn is written with `api_error` `unknown`. The text in `error` is dropped, since it can name addresses |

- **A turn that `agy` retries stays Working.** With the network gone it retried for about 2 minutes 45 seconds before `Stop` (row 9).
- **A turn that fails at the start** sends no `Stop` (row 8). `idle` ends it, and the person reads the reason in the terminal.
- **Late posts.** A status `working` that arrives after `Stop` would leave the session Working. `agy` sends `idle` after `Stop`, and that one corrects it.
- **The status command posts once, gives up after 2 seconds, prints nothing and always exits 0.** After 30 failures in a row `agy` stops running it, so a stopped daemon must not count as a failure. The hooks retry as Claude's do (`post_command`), and print `{}`.
- `Event::Output`, `Event::Stalled` and `Event::Exited` stay as they are.

### The wire change

One issue (A) lands all of it, behind `ANTIGRAVITY_SINCE` (*new*), set as `AGENTS.md` says.

| Type | Change (*new*) |
|---|---|
| `Provider`, `crates/foundry-proto/src/factory.rs` | variant `Antigravity`, written `antigravity`. An older build reads it as `Unknown` |
| `AgentHeld`, same file | `signed_in: Option<bool>`. Absent means not known |
| `ANTIGRAVITY_OPEN`, same file | A constant like `CODEX_OPEN`, `false` until issue H. While it is `false` the web shows nothing new, and a start or a sign-in is refused with "This build cannot run Antigravity yet." |

- **An older machine.** A start or a sign-in for a machine below `ANTIGRAVITY_SINCE` is not sent: "\<machine> runs an older Foundry, which cannot run Antigravity. Update it first." No setting names Antigravity, so AP4's rules on edits and on listing a machine are not needed.
- **Every place that takes only some providers says so.** The account order, defaults, Disable, Remove and the key route refuse `antigravity` with "Antigravity uses the Google account signed in on each machine." Council seats and builds have no field that could name it.

### What the web shows

**New Session** offers Antigravity on a named machine, with the models, no effort, and "Google account on \<machine>" as what pays. A start is refused, in the web and by the machine, with the first of these that holds:

| When | Words |
|---|---|
| No `agy` | "Antigravity is not installed on \<machine>." |
| Below 1.6.4 | "Antigravity CLI on \<machine> is \<version>. Foundry needs 1.6.4 or later. Run `agy update` there." |
| Signed out | "Antigravity is not signed in on \<machine>." with "Sign in" beside it |

A status that is not known does not refuse a start: `agy` asks for the sign-in itself.

**Settings, AI accounts** has an Antigravity section with one row for each machine that has `agy`: "Signed in", "Signed out" with "Sign in", or "Not known yet". Its help reads: "Each machine uses the one Google account that Antigravity is signed in to there. To change it, run `/logout` in an Antigravity session, then sign in again." Foundry has no sign-out button, because signing out would also end the person's own use of `agy`.

## Google's terms

Read on 2026-12-22, and quoted in agent-providers.md under "Google". They forbid using Antigravity's credentials outside its own runtime, and sharing one entitlement between people. They permit "running the unmodified Antigravity harness through its supported interfaces", and name a third-party user interface, hooks and settings among them. This spec uses the unmodified `agy`, its flags, its hooks and its status command, with a person at the terminal. Foundry never reads the sign-in. The person who starts a session uses the account of the machine's user, so a fleet that several people share must not run Antigravity on one person's plan. `docs/guide/` says so.

## Tests

- **Unit:** every row of the state table, including a `working` that arrives while a question is open; the translator on the recorded payloads of antigravity-contract.md; that no output, log line or record holds the `email`, `plan_tier` or `quota` of a status payload; AG9 on a missing file, a link, a path outside the folder, a line over 256 KB and an unknown `type`; the status rule on Linux and macOS for each pair of exit codes; the arguments for a start and a resume.
- **Fake agent:** an Antigravity mode that reads `--settings` and `--add-dir`, runs the status command and the hooks, and writes a transcript.
- **Fleet:** one session that starts, waits for an approval, waits on a question, ends a turn, is cancelled and is resumed; and a start for an older machine that is refused.
- **Contract:** `crates/foundryd/tests/antigravity_contract.rs` (*new*), `#[ignore]`, run by hand with `FOUNDRY_ANTIGRAVITY_CONTRACT=1` on a Mac and a Linux machine that are signed in. It repeats rows 1 to 10 and 17, and answers these:

| # | Question | If the answer is no |
|---|---|---|
| G1 | Does each prompt after the first send a `PreInvocation` before anything else? | The turn opens on the first status `working` instead, with no prompt text |
| G2 | Does a resumed session run its hooks and its status command, and keep its `conversationId`? | Resume is not offered |
| G3 | Does `SessionStart` fire on a resume? If so, are the lessons given twice? | A resume writes no lessons |
| G4 | Does `/clear` keep the hooks and the status command, with a new `conversationId`? | The guide says to start a new session instead |
| G5 | Is a tool that takes a minute shown as `working`, and an approval inside a sub-agent as pending? | That case is listed in the guide as not marked |
| G6 | What does `reviewing` mean, and does it wait for the person? | It stays "No change". If it waits, it becomes Waiting for you |
| G7 | On Linux with no keyring, does a sign-in made with `SSH_CONNECTION=1` and no real SSH connection leave a file that AG3's second try reads? | The guide has the person sign in over SSH |
| G8 | With a keyring on Linux, does AG3's first try find the sign-in? | The second try decides alone |

G1, G2, G5 and G7 pass, or their fallback is built, before issue H opens Antigravity.

## Risks

| Risk | What limits it |
|---|---|
| **The agent can change its own hooks.** `--add-dir` puts the session folder in the workspace, and in a run on 2026-12-27 `agy` edited its `hooks.json` without asking | A manual session only, with a person at it. The commands run as the same user as `agy`, so it gains no new rights. The harm is that session's own state being wrong. This is a reason why builds are out |
| `agy` updates itself, and a new version changes a field | An unknown value changes no state. The contract tests are run again when a session's state looks wrong, and the page records the version |
| `SSH_CONNECTION=1` makes `agy`, and tools it runs, think they are in an SSH session | Only on a Linux machine where nothing else works. It may stop working in a later version, and the row then says "Signed out" |
| The person's own status line does not show in a Foundry session | `agy`'s built-in line stays |
| The repo's own `.agents/hooks.json` runs, since the worktree is trusted | The same as Claude's and Codex's project hooks in a manual session (AP14) |
| `agy` is more permissive by default than Claude Code: its auto mode makes edits and runs commands it finds safe without asking | It is the person's own setting. The guide says where to change it |

## Changes to other documents

| Document | Change | Issue |
|---|---|---|
| `AGENTS.md`, the session invariant | "Its state comes from its agent's own hooks, never from reading the screen" becomes "Its state comes from its agent's own hooks, and for Antigravity also from its status line command, never from reading the screen", with a pointer to AG7 | C |
| `AGENTS.md`, the area table and the contract test rule | This spec beside agent-providers.md, and the fourth contract test file | B, G |
| [agent-providers.md](agent-providers.md) | Out loses Antigravity and points here. S6 names AG9 as its exception. AP12 names AG7 | C |
| [ADR 0112](../adr/0112-foundry-never-holds-a-model-credential.md) | A bullet: Antigravity holds its own credential, and Foundry reads only the exit code of `agy login --status` | D |
| [onboarding-personas.md](onboarding-personas.md) | Phase 4 points here. PE's Interactive session becomes `works` | I |
| `docs/guide/`, `docs/install.md`, `docs/feature-map/` | How to sign in, what a session can do, and one plan for one person | I |

## What merging this accepts

1. The status command counts as a source of session state, for Antigravity only (AG7).
2. Foundry reads the last line of an Antigravity transcript, and nothing more (AG9).
3. A machine has one Google account, and Foundry cannot disable or remove it (AG1).
4. In a manual session the agent can change its own hooks (Risks).

## The cut

| Issue | Content | Files | Waits for |
|---|---|---|---|
| A | The wire change, the refusals and the older machine | `crates/foundry-proto/src/factory.rs`, `crates/foundry-proto/src/messages.rs`, `crates/foundryd/src/api/accounts.rs`, `crates/foundryd/src/api/actions.rs`, `crates/foundryd/src/api/carry.rs`, `crates/foundryd/src/web_limits.rs`, `web/src/generated/` | #2157 |
| B | Launch, resume, the session folder, lessons and the sweep (AG5, AG6, AG10) | `crates/foundryd/src/sessions/antigravity.rs` (*new*), `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/daemon.rs` | A |
| C | The translator, the state table and the last message (AG7 to AG9) | `crates/foundryd/src/sessions/antigravity_events.rs` (*new*), `crates/foundryd/src/sessions/hooks.rs`, `crates/foundryd/src/sessions/state.rs` | A |
| D | What a machine reports, and the sign-in terminal (AG2 to AG4) | `crates/foundryd/src/antigravity.rs` (*new*), `crates/foundryd/src/factory/held.rs`, `crates/foundryd/src/accounts.rs`, `crates/foundryd/src/api/accounts.rs` | A |
| E | The web: New Session, and the section in Settings | `web/src/NewSession.tsx`, `web/src/launch.ts`, `web/src/accounts.ts`, `web/src/SettingsAccounts.tsx`, `web/src/AddAccount.tsx` | A |
| F | The fake agent's Antigravity mode | `crates/foundry-fake-agent/src/main.rs` | none |
| G | The contract tests. A person runs them | `crates/foundryd/tests/antigravity_contract.rs` (*new*), `docs/antigravity-contract.md` | none |
| H | Joins B to E, checks the start's refusals on the machine, adds the fleet test and sets `ANTIGRAVITY_OPEN` | `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/api/actions.rs`, `crates/foundry-proto/src/factory.rs`, `crates/foundryd/tests/fleet/` | B, C, D, E, F, G's run |
| I | The guide, the feature map and the other specs | `docs/` | H |

A waits for #2157 because both change how a start picks its provider, and Codex opens there. The translator has a file of its own, so that B and C are built side by side.
