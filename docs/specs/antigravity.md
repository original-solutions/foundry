# Antigravity sessions

Product: Foundry, a dark software factory that also runs manual sessions.

Status: built. See [docs/specs/README.md](README.md) for build status. Phase 4 of [onboarding-personas.md](onboarding-personas.md). It fits Antigravity CLI (`agy`) to the shape in [agent-providers.md](agent-providers.md) and rests on the runs in [antigravity-contract.md](../antigravity-contract.md). Tom approves it by merging its pull request.

## Why

A person who has only a Google plan cannot start a session in Foundry. They can open a plain shell and type `agy`, but Foundry then tracks no state: it cannot say that the session needs them, or that it is done. The runs of 2026-12-27 showed that `agy` 1.6.4 gives Foundry what a manual session needs.

## Goal

- A person starts, watches and resumes an Antigravity session from the web, on the Google account that `agy` is signed in to on that machine.
- Foundry says when that session works, waits for the person and is done, as it does for Claude and Codex.
- A person signs in from Settings, through Google's own flow.
- Nothing changes for Claude or Codex.

## Out

- Council seats, factory builds, scheduled tasks and any other start that no person makes. S7 and S8 of the shape are still `unknown` for `agy`, and that is what keeps these out. A session that a person starts runs without asking (AG5), so it can go on with nobody at the terminal. That does not open these. AP-Q2, whether Google's words permit `agy` on a personal plan with nobody at the terminal, is not confirmed, and it is a question about both ("Google's terms").
- More than one Google account on a machine (AG1). [antigravity-accounts.md](antigravity-accounts.md) is a draft that adds them.
- A Gemini API key as an account.
- Gemini CLI. Foundry does not support it.
- At limit and Failed for a Google account. `agy` shows its own message in the terminal.
- Foundry choosing the machine. A person names it, as for Codex.
- Antigravity on Vims.
- `agy`'s remote agents, web UI and shared server.

## Terms

- **Session folder** (*new*): `$FOUNDRY_HOME/agy/<session>/`, mode 0700. It holds what Foundry writes for one Antigravity session.
- **Status line command**: the command `agy` runs with its state as JSON, set by `statusLine` in its settings.
- **Reporter** (*new*): `foundryd agy-event`, which `agy` runs for each hook and as its status line command.
- **Journal** (*new*): `events.jsonl` in the session folder, one line for each event the reporter kept.
- S, AP and A numbers are rows of [agent-providers.md](agent-providers.md) and [ai-accounts.md](ai-accounts.md). Names marked *new* are this spec's. Every other name is on `main` at `109b915a1`.
- A row number, such as "row 2", is a line of "Results" in [antigravity-contract.md](../antigravity-contract.md). G numbers are the contract tests below.

## Decisions

| # | Shape | Decision | Detail |
|---|---|---|---|
| AG1 | S1, S3 | **One Google account for each machine: the one `agy` is signed in to** | `agy` has no setting for a folder per account. A second account needs a second `HOME`, which also moves Git, SSH and every tool the session runs, and two accounts at once were never tested (rows 13 to 15). So Foundry runs `agy` in the person's own `HOME`. It makes no `AccountRecord`, order, Disable or Remove for it. A session's record has `provider: antigravity` and no `account`. A sign-in the person already has works at once. **A resume uses the account that `agy` is signed in to at that time.** AP1 and A11 tie a resume to the account of the session it continues. They do not apply here, since Foundry does not know which account that was |
| AG2 | S1 | **Sign-in is `agy` itself, in a terminal** | "Sign in" sends `{"provider": "antigravity"}` to the sign-in route there is (`/api/machines/{id}/accounts/sign-in`). It opens an ordinary terminal that runs `agy --no-server` in an empty folder that its `--settings` trusts. On a machine without `agy` the terminal first runs Google's installer, `https://antigravity.google/cli/install.sh`, which puts `agy` in `~/.local/bin` ([ADR 170](../adr/0170-signing-in-installs-a-missing-cli.md)). A signed-out `agy` asks for the sign-in first, and then shows its first-run setup: a colour scheme, Google's Terms of Service and a choice about data use. `agy login` leaves that setup for the first session, where it would stop the person's first prompt. The person answers all of it. Foundry never answers, skips or copies it, and never opens a file that holds the sign-in. `agy` does not end by itself, so the dialog says: "Sign in, finish the setup, then type `/exit`." While the terminal is open the machine reads the status every 10 seconds. The sign-in has succeeded when the terminal has ended, or the person has closed the dialog, and the status is signed in. Closing the dialog ends the terminal. `Outcome` gains `MachineSignedIn` (*new*), with no email, shown as "Antigravity is signed in on \<machine>." |
| AG3 | S1 | **Status is an exit code** | Foundry runs `agy login --status`, at most 10 seconds, and reads only the exit code: 0 is signed in, 1 is signed out, and any other code or no answer leaves the status as it was. The text has the person's email address, so Foundry does not keep it. **On Linux it tries twice.** With no keyring, `agy` reads its sign-in file only when `SSH_CONNECTION` is set, and no page says so. The first try has that variable removed and the second has it set to `1`. When the first says 0, the machine is signed in and `agy` runs without it. Otherwise the second try's answer is the status, and `agy` runs with `SSH_CONNECTION=1`, also when that status is not known. **One function decides this** (`agy_env`, *new*, in `crates/foundryd/src/antigravity.rs`). It keeps nothing, and is asked before each start, resume, sign-in and `agy models`, so no part has to tell another what it found. The sign-in terminal on Linux always gets the variable, so that `agy` prints a link instead of opening a browser on the server. macOS has one try and no variable. **It is read** at a start and a resume, when a sign-in ends, and in the five-minute round that reads Claude's and Codex's |
| AG4 | S2, S9 | **What a machine reports** | Its entry in `MachineHeld.agents` (AP6) has the version, the models and `signed_in` (*new*). The models are the first column of `agy models`, which prints an id, a tab and a name. An id already names its effort, such as `gemini-4-neon-low`, so no efforts are reported and the web hides the effort control, as S2 allows. They are read again when the machine becomes signed in. When the command fails, the list is empty and the model is free text. **The oldest version is 1.6.4,** the one that was tested. `agy` updates itself, so a newer one is accepted |
| AG5 | S2, S3 | **Launch** | `agy --dangerously-skip-permissions --no-server --model <model> --settings <session folder>/settings.json --add-dir <session folder> -i <prompt>`, in the worktree. Resume adds `--conversation <id>` (row 17). `--no-server` keeps the session in its own terminal's process. `--dangerously-skip-permissions` approves every tool request, so a session runs without asking for permission: Tom decided on 2026-12-28 that all sessions on Foundry run unattended. G11 in [antigravity-contract.md](../antigravity-contract.md) shows that the hooks and the status line command still run. **The cost:** there is no sandbox, and nobody checks a call before it runs. Foundry passes no `--mode` and writes no permission rule. If a person turns asking on again in the terminal, an approval must still show as Waiting for you. G12 shows that `agy` 1.6.4 then asks again, and that the approval is pending. It can take two steps: Tool Permission at `request-review` in `/config`, and leaving auto mode with shift+tab. After only one of them, `agy` on a Mac still ran a command without asking. This is an exception to S7, which has the agent's own prompts as the bound of a manual session: an Antigravity session has no such bound. The first message follows Codex's rule (`first_message`, `sessions/codex.rs`): one short line goes in the arguments, and any other goes in a 0600 file with the line "Read the file \<path> and follow it." That file is in the session folder, which `agy` may read without asking. The names in `REMOVED` (`sessions/codex.rs`) and `GEMINI_API_KEY` are taken out of the environment, so a key that the daemon happens to hold never pays for a session the web says is on the Google account. `SSH_CONNECTION` is taken out too, and set to `1` only when `agy_env` says so (AG3) |
| AG6 | S3 | **The session folder** | `settings.json` has only `trustedWorkspaces`, naming the worktree and the session folder, and `statusLine`, with `stack_with_default: true` so that `agy`'s own line stays. Without the trust, `agy` stops at a question before its first turn. `.agents/hooks.json` runs the reporter for `SessionStart`, `PreInvocation`, `PreToolUse`, `PostToolUse` and `Stop`. `lessons.json` has the lessons in the form AG10 prints. The curl settings with the session's token stay where Claude's and Codex's are. A resume gets a new folder of its own. The folder is removed wherever `codex::remove_profile` is called today, and a sweep at daemon start removes one that has no record, with the same care as `codex::sweep`. The folder of a session that ended with no prompt recorded is removed at its exit, and is kept when its journal cannot be read to its end. A start that fails leaves no folder. The person's own `hooks.json` and `settings.json` are never written |
| AG7 | S4 | **State comes from the hooks and the status line command** | No hook marks an approval prompt (row 1). The status line command does, with `tool_confirmation_pending` (row 2), and it is the only sign of a cancelled turn (row 7). It is a documented interface that `agy` runs with JSON on its input, so this is not reading the screen. AP12 and the invariant in `AGENTS.md` gain it, for Antigravity only |
| AG8 | S4 | **The reporter writes a journal, then tells the daemon** | A post can be lost while the daemon restarts, and the status line command runs only on a change, so a lost one would never be sent again. The session would look busy while it waits for the person. So the reporter takes a lock on the journal, appends one line, lets go, and posts to the session's hook route once, for at most 2 seconds. The post says only that there is something to read. The daemon reads the lines it has not read when a post arrives, when it takes up the session after a restart, and once a minute while the session is live, whatever its state and whatever the terminal prints. So a lost post is made good within a minute. It also reads them when the session's process ends. It never waits for the journal's lock, which the agent could hold, and leaves a last line that is not complete for the next read. After a restart it reads from the first line, which gives the same state again, and a line that the brief already has is not added twice. **A status that started late loses.** `agy` does not wait for a status line command, so a slow one can take the lock after a newer one. Each line has the time its process started, in the system's own count since boot: `/proc/self/stat` on Linux and `proc_pid_rusage` on macOS, never the clock on the wall. The commands start with `exec`, so that this is the time `agy` started them. A run on 2026-12-27 showed on both systems that a command held up for a second still has the earlier time. The daemon applies a status only when it started later than the last line it applied that set the activity, also when it read that line earlier. A reporter that cannot read its start time writes no status. **The reporter keeps only what Foundry uses.** From a hook: the event, the conversation id, the tool's name, id and arguments, the prompt on `PreInvocation`, and `terminationReason`. From the status line: `agent_state` and `tool_confirmation_pending`. It drops the rest before it writes or sends anything, since the status line's input has the person's email address, plan and quota. A text over 4 KB is cut. Every status is written, also one that says the same as the last, because a hook may have changed the activity in between. The lines use the names Foundry reads today (`hook_event_name`, `session_id`, `prompt`, `tool_name`, `tool_input`, `last_assistant_message`), so the brief and the conversation id need no rule of their own. The journal is mode 0600 and goes with the session folder. **The agent can replace files in that folder,** so one function opens every file there, and the transcript (AG9). It looks at the path first without opening it, and goes on only for a regular file with a link count of 1. Then it opens it without following a link, and checks that this is the same file. So a symbolic or a hard link to a sign-in file is refused before it is opened. Foundry never logs or shows a line that it cannot parse. The reporter always exits 0, since `agy` stops running a status line command after 30 failures. As a hook it prints `{}`, or the lessons (AG10), and as the status line it prints nothing. `agy` runs it by the path of `foundryd` that the service uses, so an update in mid-session is followed, and its arguments do not change between versions |
| AG9 | S5, S6 | **The reporter reads the last message from the transcript, and nothing else** | `Stop` does not carry it, but it is on the transcript's last line when `Stop` fires (rows 5 and 6). S6 says that Foundry never parses another agent's transcript. This is the one exception. On `Stop`, the reporter reads at most the last 256 KB of the file at `transcriptPath`, takes its last line, and keeps `content` when `type` is `PLANNER_RESPONSE`, `source` is `MODEL` and `status` is `DONE`. It opens only a regular file named `transcript_full.jsonl`, through the function in AG8. Anything else, such as a new format, means no last message, which S5 allows for a manual session. The state never depends on it. **The daemon never opens a path that `agy` names.** The reporter runs as `agy`'s own child with `agy`'s rights, so a forged path gives the agent nothing it could not already read |
| AG10 | S3 | **Lessons come through `SessionStart`** | For that event the reporter prints `lessons.json`: `{"injectSteps":[{"systemMessage":{"systemMessage":"<the lessons>"}}]}`. In a run on 2026-12-27 the model followed one. With no lessons it prints `{}`. A resume writes no lessons: `agy` sends no `SessionStart` for it (G3). The text that the conversation has from before names the ended session's skills folder, which Foundry has removed, so a resumed session has no working field lessons |
| AG11 | none | **Skills** | `agy` reads its own skills folders, not the machine's hub stage. New Session says so when the machine has a hub: "Antigravity reads its own skills folder, not this machine's skills hub." |
| AG12 | none | **The gateway is not used** | An Antigravity session never uses it, as a Codex session does not (AP23) |

### State

From the journal the daemon keeps two facts for each session: the **activity** and the **open questions**. The state follows from them, in this order:

1. The activity is `asking`, or a question is open: Waiting for you.
2. The activity is `idle`: Idle.
3. The activity is `working`: Working.

With no activity yet, the session stays Starting.

| Line in the journal | Activity | Open questions |
|---|---|---|
| Status with `tool_confirmation_pending: true` | `asking` | |
| Status `working` | `working` | |
| Status `idle` | `idle` | none |
| Status `reviewing`: a plan waits for the person (G6) | `asking` | |
| Any other status: `authenticating`, `initializing`, `tool_use` with nothing pending, `error`, or one this build does not know | no change | |
| `SessionStart` | `idle` when there is none yet | |
| `PreInvocation` | `working` | |
| `PreToolUse` for `ask_question` | no change | adds this call's id |
| `PostToolUse` for `ask_question` | no change | removes this call's id |
| `PreToolUse` or `PostToolUse` for any other tool | no change | |
| `Stop`, whatever its `terminationReason` | `idle`, with the last message (AG9) | none |

- **Tools do not change the activity,** because `agy` can run several at once: one that ends must not hide another that asks. They still go to the brief.
- **A prompt.** A `PreInvocation` is the `UserPromptSubmit`, with `lastUserInput` as its prompt, when there has been none since the session began, the last `Stop` or the last status `idle`. The activity does not decide it: a session opens with the status `working`, then `SessionStart`, then `PreInvocation`.
- **Order.** `agy` waits for a hook before it goes on, so what it does next is written later. It does not wait for a status line command, and AG8 skips one that comes late. `agy` starts them at least 300 ms apart, so their start times differ.
- **A turn that `agy` retries stays Working.** With the network gone it retried for about 2 minutes 45 seconds before `Stop` (row 9). The text in `error` is dropped, since it can name addresses. The person reads the reason in the terminal.
- **A turn that is cancelled** sends no `Stop` (row 7). The status `idle` ends it. A turn that fails at the start sent none on 2026-12-27 and sent one with `ERROR` on 2026-12-28 (row 8). Either ends it.
- **Work that goes on after a turn ends is not marked** (G5). `agy` moves a long command to the background after about 10 seconds and ends the turn, and it can end a turn while a sub-agent still works. The session goes to Idle at that `Stop`. The guide lists both cases. When the command ends, `agy` begins a turn by itself and the session shows Working again. Its `PreInvocation` has the `lastUserInput` of the turn before and is the first since a `Stop`, so by the rule above it counts as a prompt: the brief shows the person's last prompt a second time. This is a known limit.
- `Event::Output`, `Event::Stalled` and `Event::Exited` stay as they are. A session that is Stuck takes the state above when a new line is read. The first read after a daemon restart does not take a Stuck session to Working, because its lines are not new. The next new line does.

### The wire change

Issue A lands all of it, behind `ANTIGRAVITY_SINCE` (*new*), set as `AGENTS.md` says.

| Type | Change (*new*) |
|---|---|
| `Provider`, `crates/foundry-proto/src/factory.rs` | variant `Antigravity`, written `antigravity`. An older build reads it as `Unknown` |
| `AgentHeld`, same file | `signed_in: Option<bool>`. Absent means not known |
| `Outcome`, `crates/foundryd/src/accounts.rs` | `MachineSignedIn` (AG2) |
| `ANTIGRAVITY_OPEN`, `crates/foundry-proto/src/factory.rs` | A constant like `CODEX_OPEN` was, now gone as that one is. It was `false` until issue H shipped Antigravity. While it was `false` the web showed nothing new, and a start or a sign-in was refused with "This build cannot run Antigravity yet." |

- **An older machine.** A start or a sign-in for a machine below `ANTIGRAVITY_SINCE` is not sent: "\<machine> runs an older Foundry, which cannot run Antigravity. Update it first." The web gets `ANTIGRAVITY_SINCE` in its generated limits, so that it says this and not "not installed". One setting can name Antigravity, a council seat's `agent` ([council.md](council.md), CN1), and `MULTI_PROVIDER_SEATS_SINCE` gives it AP4's rules on edits and on listing a machine.
- **Every place that takes only some providers says so.** Defaults, Remove on the coordinator and the key route refuse `antigravity` with "Antigravity uses the Google account signed in on each machine." The account order, Enable and Disable refuse it with "An added Antigravity account belongs to one machine." ([antigravity-accounts.md](antigravity-accounts.md)). A start that names it with an `account`, `try_again` or an `effort`, or from a schedule, is refused. A council seat's `agent` can name it, with a model and no effort of its own, because the model carries it; a save that sets it, and a seat that starts on it, are refused with "This build cannot run Antigravity seats yet." while `ANTIGRAVITY_SEATS_OPEN` is `false`. Builds have no field that could name it. Code that asks whether a session is "not Codex" to mean Claude, such as `take_up` in `sessions/mod.rs`, asks for Claude instead.

### What the web shows

**New Session** offers Antigravity on a named machine, with the models, no effort, and "Google account on \<machine>" as what pays. A start is refused, in the web and by the machine, with the first of these that holds:

| When | Words |
|---|---|
| No `agy` | "Antigravity is not installed on \<machine>." |
| Below 1.6.4 | "Antigravity CLI on \<machine> is \<version>. Foundry needs 1.6.4 or later. Run `agy update` there." |
| Signed out | "Antigravity is not signed in on \<machine>." with "Sign in" beside it |

A status that is not known does not refuse a start: `agy` asks for the sign-in itself.

**Settings, AI accounts** has one `Google account` row under Antigravity, with a cell for each machine, and its second page, Account access (`/settings/accounts/access`), has an Antigravity section with one row for each machine that has `agy`: "Signed in", "Signed out" with "Sign in", or "Not known yet" with "Machine settings →" ([settings-design.md](settings-design.md), "AI accounts"). An online machine without `agy` has a row that reads "Not installed" with "Sign in", which installs it first. An offline machine without `agy`, or one below `INSTALL_CLI_SINCE`, which cannot install it, has "Machine settings →" in place of "Sign in", and so does a signed-out machine whose Foundry is below `ANTIGRAVITY_SINCE`. The section's help reads: "Uses the Google account signed in on each machine." Under the table on AI accounts a note reads: "Antigravity uses one Google login at a time per machine. To switch, run /logout in a session and sign in again." Foundry has no sign-out button, because signing out would also end the person's own use of `agy`.

## Google's terms

Read on 2026-12-22, and quoted in agent-providers.md under "Google". They forbid using Antigravity's credentials outside its own runtime, and sharing one entitlement between people. They permit "running the unmodified Antigravity harness through its supported interfaces", and name a third-party user interface, hooks and settings among them. This spec uses the unmodified `agy`, its flags, its hooks and its status line command. A person starts each session and can open its terminal at any time, but nobody approves its calls and nobody has to be watching (AG5). **The reading still holds without approvals.** The words quoted there permit the harness through its supported interfaces, "using the Antigravity CLI in headless mode" among them, and set no condition that a person approves a call. `--dangerously-skip-permissions` is `agy`'s own flag. The words do not say "unattended". AP-Q2 asks whether they permit `agy` on a personal plan with nobody at the terminal, and nobody has confirmed that they do. A person can start a session and walk away, so an AG5 session can run in just that way. Merging this accepts the unconfirmed reading for sessions that a person starts ("What merging this accepts"). A start that no person makes stays out, on S7 and S8 whatever the answer to AP-Q2 is. This is an engineer's reading, not legal advice. Foundry never reads the sign-in. The person who starts a session uses the account of the machine's user, so a fleet that several people share must not run Antigravity on one person's plan. `docs/guide/` says so.

## Tests

- **Unit:** each row of the state table, and these sequences: an approval while another tool ends; a question while another tool ends; two questions; a cancel; a cancel at an approval; a daemon that restarts before it reads an approval, an `idle` or a `Stop`; a lost post for an approval while the terminal keeps printing, and for an `idle` while the session waits; the opening order `working`, `SessionStart`, `PreInvocation`, which gives one prompt; `idle`, `PreInvocation`, `idle`; pending, `PreInvocation`, pending; and a `working` that started before an `idle`, or before a pending status, and is written after it, read in one go and in two; a status with the same start time as a `Stop`; and a reporter with no start time. The reporter on each recorded payload: no `email`, `plan_tier` or `quota` in the journal, in a post or in a log. The journal and `lessons.json` when each is a symbolic link, a hard link or a pipe. AG9 on a missing file, a symbolic link, a hard link, a pipe, another file name, a line over 256 KB and an unknown `type`. AG3 for each pair of exit codes and for no answer, with this one named: the first try says 1 and the second does not answer, so the status stays as it was and `agy` runs with `SSH_CONNECTION=1`. The arguments of a start and a resume.
- **Fake agent:** an Antigravity mode that reads `--settings` and `--add-dir`, runs the status line command and the hooks, and writes a transcript.
- **Fleet:** one session that starts, waits for an approval, waits on a question, ends a turn, is cancelled and is resumed; one sign-in; and a start for an older machine that is refused.
- **Contract:** `crates/foundryd/tests/antigravity_contract.rs` (*new*), `#[ignore]`, run by hand with `FOUNDRY_ANTIGRAVITY_CONTRACT=1` on a Mac and a Linux machine that are signed in. It repeats rows 1 to 10 and 17, with row 8 started from an idle session, and answers these:

| # | Question | If the answer is no |
|---|---|---|
| G1 | Does each prompt after the first send a `PreInvocation` before anything else? | The activity still comes from the status, and the brief shows no prompt |
| G2 | Does a resumed session run its hooks and its status line command, and keep its `conversationId`? | Resume is not offered |
| G3 | Does `SessionStart` fire on a resume? If so, are the lessons given twice? | A resume writes no lessons |
| G4 | Does `/clear` keep the hooks and the status line command, with a new `conversationId`? | The guide says to start a new session instead |
| G5 | Is a tool that takes a minute shown as `working`, and an approval inside a sub-agent as pending? Does a sub-agent's `PreInvocation` hide an approval that is open? | That case is listed in the guide as not marked |
| G6 | What does `reviewing` mean, and does it wait for the person? | It stays "No change". If it waits, it becomes Waiting for you |
| G7 | On Linux with no keyring, does a sign-in made with `SSH_CONNECTION=1` and no real SSH connection leave a file that AG3's second try reads? | The guide has the person sign in over SSH |
| G8 | With a keyring on Linux, does AG3's first try find the sign-in? | The second try decides alone |
| G9 | Is the state right after Escape during an answer, a tool, an approval and a question, and after No at an approval? Is it still right when the reporter is made to wait 2 seconds before it takes the lock for the status before? | The state table is fixed before H |
| G10 | Does `agy` take AG5's and AG6's exact arguments and settings, `stack_with_default` included? | The setting it refuses is dropped |
| G12 | Does an `agy` that was started with `--dangerously-skip-permissions` ask again after a person turns asking on in the terminal, with AG6's settings and so no ask rule, and is that approval pending? | AG5 and the Risks row say so, and the guide says that a person cannot count on turning asking on, or on seeing that approval as Waiting for you |

The answers are in [antigravity-contract.md](../antigravity-contract.md), from 2026-12-28 and 2026-12-29. G3, G6 and the one-minute tool of G5 are a no, and AG10 and the state table above have their fallbacks. G7 passed. G8, row 9 and the second half of G9 were not produced. G12 passed. G11 is on that page only: it is the question of #2408 that AG5 names.

G1, G2, G3, G10, G12, row 17, and G9 during an answer, during a tool and at a question were run with `--dangerously-skip-permissions` in the command, as AG5 has it, on macOS and on Linux. G2, G3 and row 17 are resumes with it. Rows 1 and 2, the sub-agent cases of G5, and G9 at an approval run without it, since they need an approval prompt.

H builds the fallbacks of G3 and G6, each with a test:

- **G6.** `take_status` in `crates/foundryd/src/sessions/antigravity_events.rs` takes `reviewing` as `asking`. Two tests hold the old rule and change with it: `any_other_status_changes_nothing` in the same file, and `the_state_follows_the_table_of_the_spec` in `crates/foundryd/tests/antigravity_contract.rs`, with its helper `shown`. The new test takes a `Stop` and then a later `reviewing`, which is Waiting for you, and then a `PreInvocation`, which is Working.
- **G3.** The session folder of a resume has no `lessons.json`, also on a machine with a skills hub.

The fallback of G5 is an entry in the guide for each of the two cases under "State" that are not marked. Issue I writes it, and it does not hold H. If G7 is a no, its fallback is an entry in the guide too, and the same holds for it.

G12 passed on both systems, so its fallback is not needed. Turning asking on can still take two steps, so AG5 and the Risks row name them, and issue I writes an entry in the guide that gives both: set Tool Permission to `request-review` in `/config`, and leave auto mode with shift+tab. If a later run is a no, whoever records it changes AG5 and the Risks row in the same pull request, and the entry in the guide becomes the fallback. None of this holds H. `not produced` on a system, also after a second run, takes this fallback as a `failed` does: a person who found no way to turn asking on, or whose turn did not end in time, has not shown that it works.

G1, G2, G3, G9, G10 and row 17 pass, or H builds their fallback, before H opens Antigravity. For these, only a result from a run with `--dangerously-skip-permissions` in the command counts, on macOS and on Linux. The one exception is G9 at an approval, which needs a prompt and so runs without the flag. Those results are in, on both systems: all passed except that a resume sends no `SessionStart` (G3), whose fallback H builds, and that the slow-reporter half of G9 was not produced, which does not hold H. G5, G7 and G12 only need a result before then, since their fallback is text. For G12 that is a result on macOS and one on Linux, and a `not produced` after a second run counts as one.

For G9, `not produced` is neither a pass nor a failure. The cases with a slow reporter that are `not produced` need no fallback and do not hold H, as long as AG8's start-time rule is built and its unit tests pass. Any other G9 case that is `not produced` on a system, also after another run, stops H as `needs-info`, and H names the case and the system. A pass on the other system does not stand in for it.

## Risks

| Risk | What limits it |
|---|---|
| **The agent can change its own hooks and journal.** `--add-dir` puts the session folder in the workspace, and in a run on 2026-12-27 `agy` edited its `hooks.json` without asking | Nothing stops it, and nobody is asked first (AG5). It can happen only in a session that a person started. The commands run as the same user as `agy`, so it gains no new rights. The harm is that session's own state being wrong: it can then fail to show that it waits for the person or is done, and nobody may be watching the terminal to notice. This is a reason why builds are out |
| The agent renames or copies a sign-in file to a name that Foundry opens, or swaps one in between the look and the open (AG8). Foundry would then open it | No check stops this, since `agy` and Foundry run as the same user. The agent can already read that file itself. The daemon and the transcript read keep, log and show nothing from a line that they cannot parse, and the reporter prints `lessons.json` only when it has AG10's form |
| `agy` updates itself, and a new version changes a field | An unknown value changes no state. The contract tests are run again when a session's state looks wrong, and the page records the version |
| `SSH_CONNECTION=1` makes `agy`, and tools it runs, think they are in an SSH session | Only on a Linux machine where nothing else works. It may stop working in a later version, and the row then says "Signed out" |
| The person's own status line does not show in a Foundry session | `agy`'s built-in line stays |
| The repo's own `.agents/hooks.json` runs, since the worktree is trusted | The same as Claude's and Codex's project hooks in a manual session (AP14) |
| **`agy` makes every edit and runs every command without asking** (AG5). There is no sandbox, and nobody checks a call before it runs. Without the flag, its auto mode already makes edits and runs commands it finds safe without asking | Nothing in Foundry limits it. This is the cost of a session that runs unattended. The calls have the rights of the user that `agy` runs as, and no more. Whether a person can turn asking on again in the terminal, in a session that has no ask rule, passed as G12, but it can take two steps, and a person who does only one may not be asked (AG5) |

## Changes to other documents

| Document | Change | Issue |
|---|---|---|
| `AGENTS.md`, the session invariant | "Its state comes from its agent's own hooks, never from reading the screen" becomes "Its state comes from its agent's own hooks, and for Antigravity also from its status line command, never from reading the screen", with a pointer to AG7 | C |
| `AGENTS.md`, the area table and the contract test rule | This spec beside agent-providers.md, and the fourth contract test file | B, G |
| [agent-providers.md](agent-providers.md) | Out loses Antigravity and points here. S6 names AG9 as its exception. AP12 names AG7 | C |
| [agent-providers.md](agent-providers.md) | S7 names AG5 as an exception to the bound of a manual session. AP-Q2 points to what this spec accepts | #2408 |
| [ADR 0112](../adr/0112-foundry-never-holds-a-model-credential.md) | A bullet: Antigravity holds its own credential, and Foundry reads only the exit code of `agy login --status` | D |
| [onboarding-personas.md](onboarding-personas.md) | Phase 4 points here. PE's Interactive session becomes `works` | I |
| `docs/guide/`, `docs/install.md`, `docs/feature-map/` | How to sign in, what a session can do, and one plan for one person | I |

## What merging this accepts

1. The status line command counts as a source of session state, for Antigravity only (AG7).
2. Foundry's reporter reads the last line of an Antigravity transcript, and nothing more (AG9).
3. A machine has one Google account, and Foundry cannot disable or remove it. A resume uses whichever account is signed in then (AG1). Only the guide says that one person's plan is for that person.
4. In a manual session the agent can change its own hooks, without asking (Risks).
5. Foundry never opens a sign-in file by itself, and refuses a link to one. An agent that renames or copies one into Foundry's path can still make Foundry open it (Risks).
6. An Antigravity session makes every edit and runs every command without asking for approval, with no sandbox and with the rights of the user that `agy` runs as (AG5, Risks). Tom decided this on 2026-12-28.
7. A session that a person starts can run on a personal Google plan with nobody at the terminal, on a reading of Google's words that nobody has confirmed (AP-Q2, "Google's terms"). A start that no person makes stays out, on S7 and S8.

## The cut

| Issue | Content | Files | Waits for |
|---|---|---|---|
| A | The wire change, the refusals and the older machine. `agy_env` with its status check (AG3). The modules that B, C and D fill, declared and empty | `crates/foundry-proto/src/factory.rs`, `crates/foundry-proto/src/messages.rs`, `crates/foundryd/src/antigravity.rs` (*new*), `crates/foundryd/src/lib.rs`, `docs/code-map.md`, `crates/foundryd/src/sessions/mod.rs` (the module lines), `crates/foundryd/src/accounts.rs` (`Outcome`), `crates/foundryd/src/api/accounts.rs`, `crates/foundryd/src/api/actions.rs`, `crates/foundryd/src/api/carry.rs`, `crates/foundryd/src/coordinator/edit_rules.rs`, `crates/foundryd/src/web_limits.rs`, `web/src/generated/` | #2157 |
| B | Launch, resume, the session folder with its hooks and settings, and its removal (AG5, AG6) | `crates/foundryd/src/sessions/antigravity.rs` (*new*), `crates/foundryd/src/sessions/mod.rs` (`prepare` and the launch), `crates/foundryd/src/sessions/unsettle.rs`, `crates/foundryd/src/sessions/expiry.rs` | A |
| C | The reporter, the journal and its reader with its one-minute timer, and the state (AG7 to AG10) | `crates/foundryd/src/sessions/antigravity_events.rs` (*new*), `crates/foundryd/src/main.rs` (`agy-event`), `crates/foundryd/src/sessions/hooks.rs`, `crates/foundryd/src/sessions/mod.rs` (the facts kept on `Live`) | A |
| D | What a machine reports, and the sign-in terminal (AG2, AG4) | `crates/foundryd/src/factory/held.rs`, `crates/foundryd/src/accounts.rs`, `crates/foundryd/src/api/accounts.rs` (`started`) | A |
| E | The web: New Session, and the section in Settings | `web/src/NewSession.tsx`, `web/src/ModelPicker.tsx`, `web/src/api.ts`, `web/src/launch.ts`, `web/src/accounts.ts`, `web/src/SettingsAccounts.tsx`, `web/src/AddAccount.tsx` | A |
| F | The fake agent's Antigravity mode | `crates/foundry-fake-agent/src/main.rs` | none |
| G | The contract tests. A person runs them | `crates/foundryd/tests/antigravity_contract.rs` (*new*), `docs/antigravity-contract.md` | none |
| H | Joins B to E in the daemon, checks the start's refusals on the machine, adds the fleet tests, builds what G's run asks for and sets `ANTIGRAVITY_OPEN` | `crates/foundryd/src/daemon.rs`, `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/api/actions.rs`, `crates/foundry-proto/src/factory.rs`, `web/src/generated/`, `crates/foundryd/tests/fleet/`, and the files a fallback names | B, C, D, E, F, G's run |
| I | The guide, with the two cases of G5 that are not marked and an entry that gives the two steps for turning asking on (G12), the feature map and the other specs | `docs/` | H |

A waits for #2157 because both change how a start picks its provider, and Codex opens there.

**What B and C agree on.** The hooks run `exec foundryd agy-event --session-dir <session folder> --curl <curl settings> hook`, and the status line runs the same with `status` in place of `hook`. The reporter reads the event's name from its input. B writes those lines and the whole of `lessons.json`. C builds the command, which checks that file's form and prints it.

**What D and E agree on.** The sign-in's body and its `MachineSignedIn` outcome, both from A, and `AgentHeld` with `signed_in`.
