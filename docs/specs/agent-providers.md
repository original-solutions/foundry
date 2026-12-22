# Agent providers

Product: Foundry, a dark software factory that also runs manual sessions.

Status: draft. See [docs/specs/README.md](README.md) for build status. Written from issue #2097, against `main` at `7dd25e0d3`. This is phase 3 of [onboarding-personas.md](onboarding-personas.md) and step 2 of [optional-gateway.md](optional-gateway.md). Vendor pages were read on 2026-12-22. Tom approves it by merging the pull request.

## Why

Foundry runs one agent, Claude Code. A person with a ChatGPT plan, an OpenAI key or a Gemini plan cannot start a session. A council has three seats from one vendor, and [council.md](council.md) says those seats can share blind spots.

The parts that assume Claude Code are spread over the daemon: `Provider` is `{Claude, Unknown}`, the launch is `claude` with its flags, state comes from its hooks, and a sign-in is read from `claude auth status --json`. If each new agent adds its own exceptions to those places, the fourth will cost as much as the first.

There is a second gap. [ADR 0112](../adr/0112-foundry-never-holds-a-model-credential.md) says Foundry never holds a model credential. That rule protects subscriptions, where the vendor forbids anyone else to hold the token. An API key is different: the vendor issues it to be put in a program. The `gateway` key is one, and Foundry already stores it. OpenAI also points automation at API keys, so factory work on Codex needs one.

## Goal

- One list of what an agent must supply. An agent that fits it can be added without a new design.
- Codex CLI sessions a person starts by hand, on a ChatGPT plan, an API key or an endpoint. Then Codex council seats. Then Codex factory builds.
- An API key, or an endpoint's URL and key, added from Settings and kept on the machine that uses it.
- A ChatGPT plan, a Google plan and a Grok plan used only as the vendor's terms allow.
- Work cut so that sign-in, launch, session state and the web are built at the same time.

## Out

- A design for Antigravity CLI, Gemini CLI or Grok Build. This spec has only the table of what they supply.
- The Director, the arbiter and review-gate on another agent. They stay on Claude: review-gate's reviewers run `claude` ([P2b-review-stage.md](P2b-review-stage.md), R8).
- Codex on Vims. A Vims run stays on Claude, on the model AP5 gives it.
- Pooling accounts, or moving to another account, to get round a limit.
- Foundry calling a model API itself. The vendor's CLI makes every model call.
- Moving a conversation from one agent to another.
- Copying a key from one machine to another. A person adds it on each machine, as with the `gateway` key.
- An Anthropic-compatible endpoint that reads only `X-Api-Key`. Foundry sends a gateway key as a bearer token.
- Keys that Foundry issues per session. [scoped-session-credentials.md](scoped-session-credentials.md) covers those for a Foundry gateway.

## Terms used here

- **Agent**: a vendor's own CLI that runs a session, such as Claude Code or Codex CLI.
- **Provider**: the vendor in Foundry's records, `Provider` in `crates/foundry-proto/src/factory.rs`.
- **Account**: one way to pay for an agent on a machine. It is a **subscription** (a plan signed in through the vendor's flow) or an **API key**.
- **Endpoint**: a URL and key, set for one provider on one machine, that every session of that provider there uses. Claude's endpoint is the machine's gateway.
- **Factory work**: a build, a gate session, a council seat, or a scheduled session. Nobody is at the terminal.
- **Seat**: a council seat, as [council.md](council.md) defines it.

New names in this spec, such as `AGENT_PROVIDERS_SINCE`, are marked *new*. Every other name exists on `main` at `7dd25e0d3`.

## What was checked, and how

| Agent | Version | Checked by |
|---|---|---|
| Claude Code | 2.1.355 | `claude --version`, `claude --help`, `claude auth status --help`; the code on `main`; [its authentication page][cc-auth] |
| Codex CLI | 0.179.0, released 2026-12-17 | `codex --help` and each subcommand's `--help`; OpenAI's documentation; offline runs of the official Linux x86_64 binary, signed out |
| Gemini CLI | 0.74.1, released 2026-12-17 | documentation at the tag `v0.74.1`; not run |
| Antigravity CLI (`agy`) | 1.5.30, released 2026-12-12, from [its release list][ag-rel] | documentation only; not run |
| Grok Build | 1.0.116, from [xAI's stable pointer][gk-stable] | documentation only; not run |

- OpenAI's, Google's Antigravity and xAI's pages name no CLI version. They describe the product on the day they were read, and some Antigravity pages describe flags from 1.6.0, which is not yet the released version.
- "Offline run" below means a run of Codex 0.179.0 with no sign-in and no model call. Those runs were on Linux only.
- **`unknown`** means that no page or `--help` says it and no offline run could show it. A contract test settles each Codex one that the design rests on (Testing).

## The shared shape

An agent supplies nine things. "May lack it" says whether Foundry can run the agent without that row.

| # | What the agent supplies | Claude Code today, and where | May lack it? | What Foundry does without it |
|---|---|---|---|---|
| S1 | **Sign-in and a status check.** A command that signs in through the vendor's flow, and one that says whether a sign-in works | `claude auth login` in a terminal (`SignIns`, `crates/foundryd/src/accounts.rs`). `claude auth status --json` (`crates/foundryd/src/claude_auth.rs`), read by `read_auth_status` (`crates/foundry-proto/src/factory.rs`) | Sign-in: yes, if an API key works. Status: no, for a subscription. The account's name in the status: yes | No sign-in: the agent runs on keys and endpoints only. No status: no subscription for that agent. No name: the person types a label (AP7) |
| S2 | **Launch arguments** for the model, the effort, the first message and resume | `--model` and `--effort` in `Inner::launch` (`crates/foundryd/src/sessions/mod.rs`); `--resume` from `resume_args` (`crates/foundryd/src/sessions/claude.rs`); the first message typed by `type_first`. When it opens with a slash command and is long, `first_typed` puts it in a file and types a line that names the file | Model and first message: no. Effort and resume: yes | No effort: the effort control is hidden. No resume: a session that ended cannot be continued, and the web does not offer it |
| S3 | **Settings isolation.** One folder per account, and settings for one session that do not change the person's own | `CLAUDE_CONFIG_DIR` (`CONFIG_DIR_VAR`, `claude_auth.rs`) set to `$FOUNDRY_HOME/accounts/<local id>`; `--settings <file>` written by `write_settings`; `--setting-sources` for factory kinds (`local_factory_args`, `council_factory_args`) | A folder per account: yes. Settings per session: no | No folder: one account per machine user for that agent. No per-session settings: the agent is not added, since Foundry's hooks would land in the person's own settings |
| S4 | **Session state.** Hooks that say a prompt was sent, a tool ran, the agent waits for a person, and the turn ended | `EVENTS` (`claude.rs`) posted to `hooks::hook` (`crates/foundryd/src/sessions/hooks.rs`), read by `Hook::from_payload` and `next_state` (`crates/foundryd/src/sessions/state.rs`). Waiting is `Notification`. Turn ended is `Stop` or `StopFailure` | Waiting and turn ended: no. A failed turn as its own event: yes | Without waiting or turn ended the agent is not added: a session that needs a person would look like one that is working. No failed-turn event: AP12 |
| S5 | **The last message** when a turn ends | `last_assistant_message`, read by `text_of` (`hooks.rs`) | For manual sessions, yes. For factory work, no | Manual: the session shows no last line. Factory: refused, because the build's result line and a seat's verdict are read from it |
| S6 | **The transcript.** Where the agent keeps it | `transcript_path`, read by `prompted_of` (`hooks.rs`), kept in `Session.transcript` (`crates/foundry-proto/src/record.rs`) | Yes | `Session.transcript` stays empty. Foundry never parses another agent's transcript |
| S7 | **The permission bound.** Something that limits what a factory build reads, writes and reaches | [session-permissions.md](session-permissions.md) SP1 to SP8: Claude Code's own sandbox. Approved; on `main` only its contract tests are built. Today a build runs with `--dangerously-skip-permissions` (`factory_args`) and a hook that refuses permission requests (`PERMISSION_REFUSED`) | For manual sessions, yes. For factory work, no | Manual: the agent's own prompts are the bound, as SP10 says. Factory: refused |
| S8 | **A read-only start** for a seat, which reads only its own files | [council.md](council.md) CN2: `--tools Read,Grep,Glob` and `--setting-sources ""` from `council_factory_args`; the read check is `seat_decision` (`hooks.rs`) and `seat_check_command` (`claude.rs`) | Yes | The agent cannot take a seat |
| S9 | **The model list**, with the efforts each model takes | A fixed list: `KNOWN_MODELS` and `EFFORTS` (`crates/foundry-proto/src/settings.rs`), sent to the web by `crates/foundryd/src/web_limits.rs` | Yes | The model is a free-text box, and every effort in `EFFORTS` is offered |

An agent must also run with no Node on the machine ("One binary per machine, with no runtime to install", `AGENTS.md`).

## Decisions: every provider

| # | Decision | Detail |
|---|---|---|
| AP1 | One agent per session | `Provider` gains `Codex` (*new*), written `codex` on the wire. A session's provider is fixed when it starts and is kept on its record. A resume always uses the provider of the session it continues |
| AP2 | One module per agent | An agent's launch lives in its own module beside `sessions/claude.rs`: `sessions/codex.rs` (*new*). It answers the nine rows of the shape. `Inner::launch` asks for argv, environment and session settings by provider, and keeps everything that is the same for all: the terminal, the record, the lessons, the first message file |
| AP3 | One wire change, first | Every field and variant below lands in one issue (A), behind `AGENT_PROVIDERS_SINCE` (*new*), set as `AGENTS.md` says. Until a later issue uses them, the fields do nothing and Codex is refused with "This build cannot run Codex yet." |
| AP4 | An older machine never starts the wrong agent | `Start` (`crates/foundryd/src/api/actions.rs`) is `deny_unknown_fields`, so a machine below `AGENT_PROVIDERS_SINCE` refuses a start that names a provider. The two starts the factory sends to a worker are the same (`Start` in `crates/foundryd/src/api/factory.rs`, and `CouncilSeatStart`), and the coordinator never sends either with a provider to such a machine. The web does not offer Codex on such a machine. When a start is passed on to another machine, a named provider counts as a choice (`chooses`, `crates/foundryd/src/api/carry.rs`), and one that is too old gives "\<machine> runs an older Foundry, which cannot run Codex. Update it first." **A settings edit that adds waits for every machine; one that takes away never does.** An edit that chooses Codex for builds, a seat or a schedule, puts a Codex account's or an API key's identity in the order, enables one, or takes one out of the Removed set is refused until every machine speaks the constant, by the rule `crates/foundryd/src/coordinator/edit_rules.rs` already applies to other settings. Disable, Remove and a change back to Claude are always accepted, so a machine that is old or offline never stops a person from cutting off a leaked key. An older machine never held that key, so it has nothing to delete. If the acting coordinator is itself too old to read the edit, the page says "\<machine> runs an older Foundry. Update it first, or revoke the key with its vendor." **An older machine that joins later cannot undo a choice.** `for_protocol` (`crates/foundry-proto/src/settings.rs`) sends it a copy it can run: where the agent is Codex, the copy has Claude's defaults for the model and effort, and a Codex schedule is `paused`. When a copy or an edit comes back from it, the coordinator keeps what it holds, as `keep_pool` and `pool_kept` do for the pool: the provider, and where that is Codex the model, the effort and a schedule's `paused` too. That covers builds, seats, schedules, the kept and lost values of an overwritten setting, and Codex's part of `accounts`, which an older build drops when it reads a copy (`known_providers`). **A converted copy never wins over the real value.** Keeping what is held is right only when what is held is up to date, so two rules go with it. (1) A machine takes one of these settings out of an older machine's copy only when it has itself seen every edit to that setting that the copy has seen from a machine that speaks the constant, which is the test `keep_directors` (`crates/foundryd/src/coordinator/merge.rs`) makes for a project's Director. Otherwise it leaves the setting and its stamp as they are, and does not count the edit as seen, until a machine that speaks the constant sends the value. (2) One stamp is one edit. So when `merge` finds two values with the same stamp, and only one of them names a provider other than Claude, the other is a converted copy: the one that names the provider wins, whatever `rank` says, and nothing is noted as overwritten. This also puts right a machine that is updated while it still holds a converted copy |
| AP5 | Claude is the default and does not change | A record, start or setting with no provider means Claude. For Claude on a subscription or on the gateway, no launch argument, hook, environment variable or account rule changes. What is new is a Claude account that is an API key (AP19); the rules in AP21 and AP25 that are only for keys apply to that account alone. **Models do not cross agents.** Today a council seat with no model, a gate session, a review session and a Vims run use the fleet's `model` and `effort`. The arbiter and the Director run on `fable` and take only its `effort`. That holds while `FactorySettings.provider` is Claude. When it is Codex, each of these uses Claude's defaults in place of the fleet's values: `opus` and `high`, and for the arbiter and the Director `fable`, as now, and `high`. In the other direction nothing is inherited: a Codex seat needs its own model and effort (AP18). **Changing the agent changes the model.** This holds in both directions, for builds, a seat and a schedule. A save that changes the provider and has no model, no effort, or the model stored for the other agent is refused, and so is any save that leaves the provider on Codex with a model from `KNOWN_MODELS`, whether or not that model was the stored one. The refusal is "Choose a Claude model and an effort for builds.", or "Choose a Codex model …", and for the others "… for this seat." and "… for this schedule." One case needs neither: a seat that goes back to Claude may have no model, and then takes the default above. On the switch the web fills in Claude's `opus` and `high`, or clears the model for Codex. A save that has no provider, such as one from a tab opened before an update, keeps the stored one, as a save with no `pool` does today, and is then checked by the same rule. So when builds are on Codex, an old tab that sends `opus` is refused |
| AP6 | A machine reports its agents | `MachineHeld` gains `agents` (*new*): for each provider but Claude, the CLI's version, its models with their efforts, its endpoint when one is set, with that key's id (AP19) and whether it failed (AP16), and whether the machine can run a read-only seat and a sandboxed build, with the reason when it cannot. A part that a machine does not report yet counts as no. Each part is filled by the issue that builds what it describes. No `codex` on the machine: no entry, and New Session says "Codex is not installed on \<machine>." Claude keeps its own field, `claude: Option<ClaudeCode>` |

### The wire change

All fields are `#[serde(default)]`, skipped when empty and optional in TypeScript.

| Type, file | Field (*new*) | Meaning |
|---|---|---|
| `Provider`, `crates/foundry-proto/src/factory.rs` | variant `Codex` | A build before this one reads it as `Unknown` and leaves the record alone |
| `AccountRecord`, same file | `kind: AccountKind`, `subscription` (default) or `api_key` | Never the key. `email` is required today and stays so. For a Codex sign-in and for any key it holds the label the person typed, so the web shows a name for every account. The vendor did not supply that name |
| `AccountRecord`, same file | `key_id: Option<KeyId>` | A random id, made each time a key is stored (AP19). Not the key, a part of it or a hash. Empty for a subscription |
| `MachineHeld`, same file | `agents: Vec<AgentHeld>` | AP6. An endpoint in it is a `key_id` and `failed` |
| `FactorySettings`, same file | `provider: Provider` | The agent for builds. Used from step 3. AP5 says which models it governs |
| `Session`, `crates/foundry-proto/src/record.rs` | `provider: Provider` | AP1 |
| `Session`, same file | `key_id: Option<KeyId>` | The key that pays for this session, an account's or an endpoint's. A resume sets it again. AP16 and AP25 read it |
| `Session`, same file | `began_on: Option<SessionAccount>` | Codex only: the account whose folder holds the conversation, whatever pays. Empty when that is the endpoint's folder. Set at the first start, and copied by every resume (AP11) |
| `CouncilSeat`, `crates/foundry-proto/src/settings.rs` | `provider: Provider` | Used from step 2. `CouncilSettings::model_and_effort` follows AP5 |
| `Schedule`, same file | `provider: Provider` | Used from step 3 |
| `Edit::ChangeSchedule`, same file | `provider: Option<Provider>` | A missing one keeps the stored provider, as `effort` does |
| `Start`, `crates/foundryd/src/api/actions.rs` | `provider: Provider` | The agent for this start |
| `Start`, `crates/foundryd/src/api/accounts.rs` | `label: Option<String>`, `device_auth: bool` | The body of a sign-in. It has `provider` today and takes only `claude`. The label is AP8's and is required for Codex. `device_auth` is AP7's second button |
| `Create` and `Change`, `crates/foundryd/src/api/schedules.rs` | `provider: Option<Provider>` | The browser's form of the two rows above. On `Create`, a missing one is Claude |
| `Start`, `crates/foundryd/src/api/factory.rs` | `provider: Provider` | The agent for a factory start on a worker. Used from step 3 |
| `CouncilSeatStart`, `crates/foundryd/src/factory/worker.rs` | `provider: Provider` | The agent for one seat on a worker. Used from step 2 |
| `Step`, `crates/foundryd/src/factory/ledger/steps.rs` | variant `LaunchProvider` | The agent a run started on, written after its `LaunchModel` and only when it is not Claude. `Seen` (`crates/foundryd/src/factory/runs/progress.rs`) keeps it and drops it at each new `LaunchModel`, so a run started again on Claude is not read as Codex. A build that does not know it reads `Step::Unknown` |

`SessionDefaults.provider` is already a string and needs no change. `AccountSettings.providers` is already keyed by `Provider`. The three `Start`s and `CouncilSeatStart` are `deny_unknown_fields`. A field added to them after A would be refused by a machine that already speaks `AGENT_PROVIDERS_SINCE`, so A adds every one of them, before the issue that first uses it.

## Decisions: Codex, step 1, manual sessions

This step comes first and ships without the other two. It gives a person a Codex session in a terminal, on a subscription, a key or an endpoint.

| # | Shape | Decision | Detail |
|---|---|---|---|
| AP7 | S1 | **Codex's own sign-in, one folder per account** | Add account opens an ordinary terminal that runs `codex login` with `CODEX_HOME` set to `$FOUNDRY_HOME/accounts/<local id>`, mode 0700, as `SignIns` does for Claude. A second button sends `device_auth` and runs `codex login --device-auth`, for a machine whose browser is not the person's; OpenAI calls it beta, and the person first turns it on in ChatGPT ([auth][cx-auth]). Before the sign-in Foundry writes a `config.toml` there with `cli_auth_credentials_store = "file"` and `forced_login_method = "chatgpt"`. Without the first line Codex may use the system keyring ([auth][cx-auth]), which is not tied to the folder. Foundry never opens, copies or sends the folder's `auth.json` |
| AP8 | S1 | **Status is the exit code; the name is typed** | Foundry runs `codex login status` with the folder's `CODEX_HOME`, at most 10 seconds, as `LOGIN_WITHIN` does. Exit 0 is Ready. Exit 1 with "Not logged in" is Signed out (offline run). Anything else is Unknown, with no text from the CLI kept. There is no JSON form (`codex login status --help`), and whether the text names the account is `unknown`. So the person types a label when adding the account, up to 64 characters, which the sign-in's start carries as `label`, and `IdentityKey` is `chatgpt/<label>`. The form says: "Use the same name on each machine for the same ChatGPT account." Two machines with one label are one account on the person's word. A label is refused as in use when that machine has a Ready account with it. **Signing in again** uses the same label and the same folder: when the account with that label is Signed out, Failed or Unknown, its row has "Sign in again", which sends the label, and `codex login` runs in the folder the account has, so its conversations stay. Exit 0 from the status check then makes it Ready and clears a mark (AP16). A sign-in that is cancelled or fails leaves the account as it was. It is not today's `Duplicate` (`crates/foundryd/src/accounts.rs`), which would throw the new sign-in away. A label that was removed is added again as A14 has it. The label goes in `AccountRecord.email`, and the web shows it as the account's name |
| AP9 | S1 | **The person's own `~/.codex` is left alone** | Foundry does not list it as an account and never writes to it. A person who has already signed in to Codex signs in once more in Foundry. The reason is AP11: Foundry would have to write a file per session into that folder. A session on an endpoint has no account, so it has a folder of its own (AP22) and does not fall back to `~/.codex` |
| AP10 | S2 | **Launch** | `codex -p foundry-<session> -m <model> --no-daemon --dangerously-bypass-hook-trust -- <prompt>`, in the worktree. Resume is `codex resume` with the same flags, then the conversation id, then `-- <prompt>` (`codex resume --help`). With no prompt, `--` is left out too. `--` is needed: in offline runs `codex review` ran the `review` command and `codex -x` was refused as an unknown flag, while after `--` both were taken as the message, for a start and for a resume. There is no effort flag, so the effort goes in the session's profile file as `model_reasoning_effort` (AP11). `--no-daemon` is there because Codex starts a shared background server by default, and a session must be the process in its own terminal (`codex --help`). The first message goes in as the prompt argument when it is one line of at most `LINE_AT_MOST` (`claude.rs`) characters. Any other goes in the 0600 file that a long slash command uses today, and the argument is "Read the file \<path> and follow it." Codex has its own rule, in `sessions/codex.rs`, because `first_typed` does not fit: it leaves a long prompt that is not a slash command as it is, which would put it in the process list, and its line names Claude's Read tool. Later messages are typed into the terminal, as today; whether Codex takes a bracketed paste there is `unknown` |
| AP11 | S3 | **One profile file per session** | `CODEX_HOME` is the account's folder, or the endpoint's (AP22). Foundry writes `$CODEX_HOME/foundry-<session>.config.toml`, mode 0600, and passes its name with `-p`, which layers it over the folder's `config.toml` (`codex --help`). It holds: the effort; the hooks (AP12); the project's trust (AP14); the lessons, as `developer_instructions`, in place of `--append-system-prompt`; the provider and shell environment when a key is used (AP21); and `check_for_update_on_startup = false`. An offline run loaded one file with these tables. Foundry does not use `-c`, which 0.179.0 marks "Deprecated". It never writes a key into the file. The file is removed when the session's record is removed, not when the session ends, because a resume needs it. **A resume** always uses the folder of the session it continues, since the conversation is there. `Session.began_on` names that folder. `Session.account` cannot: it says what paid, and is empty on every session an endpoint paid for, so after one such resume the record would no longer say where the conversation is. What pays follows AP23: the machine's endpoint when it has one now, whatever paid before. The profile file is written again for it. With no endpoint, the account in `began_on` pays, and is refused with the reason when it is gone, as ai-accounts A11 does. When `began_on` is empty the conversation began on the endpoint, so with no endpoint its resume is refused: "This conversation ran on an endpoint that \<machine> no longer has." |
| AP12 | S4 | **State comes from Codex's own hooks** | The profile's `[hooks]` table posts each event to `hooks::hook` with the same command and token as Claude's (`post_command`), and `next_state` gains Codex's names. The map is the table below. `--dangerously-bypass-hook-trust` is needed because Codex otherwise asks the person to trust each hook; OpenAI documents it for "automation that already vets hook sources outside Codex" ([hooks][cx-hooks]). The hook prints nothing: `Stop` reads standard output as JSON |
| AP13 | S5, S6 | **Last message and transcript** | The `Stop` event has `last_assistant_message`, and every event has `transcript_path`, which may be null ([hooks][cx-hooks]). Both go where Claude's go. Foundry keeps the path and never parses the file: OpenAI says "the transcript format isn't a stable interface for hooks and may change over time" |
| AP14 | S7 | **The person's prompts are the bound** | No sandbox or approval setting is written for a manual session, as SP10 leaves Claude's. Codex then runs its default: commands in the workspace sandbox, and a question to the person to go beyond it ([approvals][cx-approve]). The profile marks the worktree `trusted`, as `mark_trusted` does for Claude, so the repo's `AGENTS.md`, `.codex/` settings and hooks load. Whether that also skips Codex's question about the folder is `unknown`. The default sandbox bounds writes and the network, not reads. So a manual session's commands can read `$FOUNDRY_HOME/secrets.json` and the session's given file, as a manual Claude session's can today (Risks) |
| AP15 | S9 | **The model list comes from the CLI** | `codex debug models` prints JSON with each model's `slug`, `visibility` and `supported_reasoning_levels`, and works signed out (offline run). The machine reads it when it reads the version and reports it (AP6), with only the efforts that are also in `EFFORTS`. So Codex's `ultra` and `persistent` are not offered. When the command fails or its JSON does not parse, the list is empty and the model is free text |
| AP16 | S1 | **No At limit for Codex; a refused payer is marked** | No Codex page says how a plan's limit reaches a hook (`unknown`), and there is no `StopFailure`. Foundry never sets At limit for a Codex account. Instead, some failed turns (see below) mark what paid: the account becomes Failed, or the endpoint is marked failed in `agents` (AP6). **What marks it:** at once, a refused key or a billing error; and for builds, retries that run out and three builds in a row that failed (step 3). The machine the session ran on does the marking, because it is the only one that writes its accounts and `agents`. A failure that a later try can pass, such as a lost connection that C4 has shown Foundry how to tell, marks nothing by itself. Nor does an error Foundry cannot name, since it can be the turn's own fault. **Which turns count:** a turn changes only the key it ran on. When the session has a `key_id`, that is the account or endpoint that has that id now; when none has it, because the key was replaced, nothing changes. With no `key_id` it is the subscription with the session's identity, as today. This holds for marking and for clearing. **What clears it:** a turn that completes, a new sign-in, or a new key or endpoint. A status check does not, because the sign-in can be good while the plan or the key is not. **While it is marked:** factory starts on it are held with the reason. A person's own start is refused with "Try again" beside it, which lets that one start through, as A10 does. The refusal is not today's `account_failed`, whose sentence is about a check that did not run. It is `account_turn_failed` (*new*): "\<label>'s last turn failed on \<machine>. Try again, or replace its key in Settings › AI accounts.", with "or sign in again in" for a subscription. For an endpoint it is `endpoint_failed` (*new*): "The Codex endpoint's last turn failed on \<machine>. Try again, or replace its key in that machine's settings." An `Unknown` account keeps `account_failed` and has no "Try again". The person reads Codex's own message in the terminal |
| AP17 | none | **Skills** | Codex reads skills from `.agents/skills` in the repo and in the home folder ([skills][cx-skills]); no page names a folder per start. A manual Codex session therefore sees those, and not the machine's hub stage. New Session says so when the machine has a hub: "Codex reads its own skills folder, not this machine's skills hub." |

### Codex's events

| Codex event | Foundry state | Note |
|---|---|---|
| `SessionStart` | Idle when Starting | Whether it fires before the first prompt is `unknown`. If it does not, the session stays Starting until the first prompt, then moves on |
| `UserPromptSubmit`, `PreModelRequest`, `PreToolUse`, `PostToolUse` | Working | `PreToolUse` covers `Bash`, `apply_patch`, MCP and other local tools, not hosted ones such as web search ([hooks][cx-hooks]) |
| `PermissionRequest` | Waiting for you | It "runs when Codex is about to ask for approval" ([hooks][cx-hooks]). The hook gives no decision, so the person decides. Whether a question that is not an approval fires it is `unknown` |
| `Stop` | Idle, with the last message | After a last model request that failed, it is a failed turn |
| `PostModelRequest` | No change | It runs for each attempt, retries included, and carries `status` and `error` ([hooks][cx-hooks]). One failed attempt is not a failed turn |
| `Interrupt` | Idle | Codex allows it 1 to 3 seconds, so its post has no retries. A person stopped the turn, so it is not a failed one, even after a failed request |
| `SessionEnd` | No change | It can fire after 30 idle minutes while the process still runs, and Finished is final. Only the terminal's exit (`Event::Exited`) finishes a Codex session |
| none for a failed turn | Idle, with the turn's error | See below |

**A failed turn.** Codex has no event for one, so Foundry works it out. A turn has failed when its last `PostModelRequest` said `failed` and then either `Stop` arrives, or two minutes pass with no `PreModelRequest`. The remembered failure and the two-minute wait are both dropped by a `PreModelRequest`, an `Interrupt`, a new `UserPromptSubmit` or the terminal's exit, so an old failure cannot end a later turn. **A restart in between.** Each of the four drops the wait, and so does writing the turn; until then the failure's `api_error`, with no message text, is also in a file beside the session's at-rest file (`at_rest_file`, `crates/foundryd/src/sessions/mod.rs`). A new daemon that takes the session up reads it and waits a full two minutes again, since a hook that could not post while the daemon was down may still arrive. The turn is written with an `api_error` (`crates/foundryd/src/sessions/turns.rs`), as a Claude turn is. The table is read from the top, and the first row that fits is used:

| What Codex's message shows | `api_error` | What follows |
|---|---|---|
| 401 or 403 | `authentication_failed` | The payer is marked (AP16) |
| 402, or a 429 whose message says that the quota is spent | `billing_error` | The payer is marked (AP16) |
| A 5xx status, any other 429, or one of the exact texts that C4 recorded for a lost connection, a failed name lookup or a timeout | `server_error` | A build retries it (step 3). Nothing is marked yet |
| Any other, with or without a status, such as a conversation that is too long | `unknown` | The turn ends with the error. It is not retried, and nothing is marked by this turn alone |

Only a message that shows it can pass is retried. A missing status proves nothing: retrying a conversation that is too long would hold a build slot through all twelve waits. The message itself is not kept, since a vendor can repeat part of a key in it. Its format is `unknown`, and so is whether a spent quota can be told from a short rate limit. C4 records both. Without this rule the session would stay Working and then turn Stuck. A person sees that on a manual session, but the factory does nothing with Stuck, and only the run's time limit would end the build.

`Event::Output`, `Event::Stalled` and `Event::Exited` do not depend on the agent and stay as they are.

## Decisions: Codex, step 2, council seats

This step needs step 1's launcher. It does not need step 3.

| # | Decision | Detail |
|---|---|---|
| AP18 | **A Codex seat is bound by the operating system, not by a tool list** | Codex has no `--tools`. It reads files by running commands, so CN2's list has no equivalent. The seat's profile file instead sets `approval_policy = "never"`, `web_search = "disabled"`, no MCP server, the project `untrusted` (so none of the repo's `.codex/` settings or hooks load), and `default_permissions` naming a profile that denies everything except: read on `:minimal`, on the seat's workspace, on its own message files and on the folder that holds the `codex` program. The network is off for commands. In an offline run this profile read a file inside, could not see one outside ("No such file or directory") and could not write ("Read-only file system"). Without read on the program's folder no command starts |

The rest of CN2 holds as written:

- The seat gets no GitHub token, no skills hub and no lessons.
- `PermissionRequest` answers `deny`, and `PreToolUse` refuses `apply_patch`. These are a second line only: OpenAI says to treat tool hooks "as a useful guardrail, not a complete enforcement boundary", and an error in one can let the tool run ([hooks][cx-hooks]).
- A seat that writes fails, and the check that finds it does not change.
- The verdict block is read from `last_assistant_message`, as CN3 says.
- A machine whose sandbox does not start takes no Codex seat. Foundry finds out by running the seat's profile on a fixed harmless command (`codex sandbox`) when it reads the version, and reports the result in `agents` (AP6). The issue that writes the seat's profile (M) builds this check, so that the machine tests the profile it will run.
- A seat is factory work, so AP24 decides what may pay for it.
- Codex also takes a project's `AGENTS.md` as instructions. A pull request can change that file, so a seat must not follow it. In offline runs (`codex debug prompt-input`) the file was left out of the prompt when the project was `untrusted`, and also when `project_doc_max_bytes = 0`. The seat sets both.

`SettingsCouncil.tsx` gains a provider for each seat. A Codex seat needs its own model and effort, and never takes the fleet's (AP5). A save without them, or with a model from `KNOWN_MODELS`, is refused: "Choose a Codex model and an effort for this seat." AP5 has the rule for a seat that goes back to Claude. The note "One vendor: these seats can share blind spots." shows only when all three seats have one provider.

## Decisions: Codex, step 3, factory builds

This step waits for session-permissions SP1 to SP8 to be built for Claude, so that both agents share one list of roots. Codex keeps its own prompts off with `approval_policy = "never"`, and its sandbox is the bound. A build never passes `--dangerously-bypass-approvals-and-sandbox`.

| session-permissions | Codex |
|---|---|
| SP1, the agent's own sandbox, on and required | A permission profile in the session's file, picked by `default_permissions`. Foundry never also passes `--sandbox`, which makes Codex use its older settings ([permissions][cx-perm]). OpenAI marks these profiles beta. On macOS Codex refuses a command it cannot sandbox ([permissions][cx-perm]); on Linux the machine's check must pass first. It is AP18's check run on the build's profile, and issue O builds it |
| SP2, write roots | `write` on the worktree, the session folder's `gh/` and `tmp/`, and `<home>/cache`. In the clone: `objects/`, `refs/`, `logs/` and `worktrees/<name>/`, minus SP2's exceptions. Codex keeps the git directory read-only by default, and an offline run showed that a commit in a linked worktree fails until these are added, then works. The clone's `config` and the worktree's `.git` file stayed read-only |
| SP3, the tool hook that fails closed | It cannot fail closed on Codex. The hook runs the same check, but the sandbox is what holds. No MCP server is configured, and `web_search` is `disabled`, since neither passes through the sandbox ([permissions][cx-perm]) |
| SP4, the no-read list | `deny` on the same list, plus every folder under `$FOUNDRY_HOME/accounts`, the endpoint's folder (AP22), and so the session's own `CODEX_HOME`. It also covers `$FOUNDRY_HOME/secrets.json` and the sessions' given files, if SP4's list as built does not. An offline run refused a read of a denied folder inside a readable root. `SSH_AUTH_SOCK` and `GPG_AGENT_INFO` are removed from the environment, as session-permissions' issue 2 does for Claude |
| SP5, the network | On, as SP5 has it, but Codex's is off by default, so the profile turns it on. `network.domains` allows every host and denies the fleet's addresses. That needs Codex's network proxy, `features.network_proxy`. The proxy blocks local addresses by default ([permissions][cx-perm]), so the profile also sets `allow_local_binding` for a build's own test servers. Whether a denied address then stays denied by IP is `unknown` |
| SP6, a machine that cannot sandbox | It takes no Codex build. The reason comes from `agents` (AP6) |
| SP7, a denial is a step | The same text and the same `stuck` rule |
| SP8, read-only sessions | AP18 |

Three more differences:

- **The skill.** Claude is started on `/factory-build`. Codex reads no hub stage (AP17), so its first message says to read `<hub stage>/.claude/skills/factory-build/SKILL.md` and follow it, then gives the same arguments. The profile grants read on the stage. The project is `untrusted`, so the repo's own Codex settings and hooks do not load. That also keeps `AGENTS.md` out of the prompt (offline run), so the first message says to read the worktree's `AGENTS.md` too.
- **The choice.** `FactorySettings.provider` picks the agent for builds, beside `model` and `effort`. One value for the fleet. A machine with no Codex that can build takes no run while it says Codex. A save that sets Codex needs a Codex model and an effort with it, and one with a model from `KNOWN_MODELS` is refused: "Choose a Codex model and an effort for builds." A save that goes back to Claude needs a Claude model and an effort in the same way (AP5), so no Claude build starts on a Codex model. The gate session, the review session, council seats with no model and Vims runs then use Claude's defaults (AP5). A run keeps the agent it started on (`Step::LaunchProvider`), as it keeps its model, so a change in Settings reaches the next run only.
- **A failed model call.** A failed turn found by step 1's rule carries an `api_error`, so the factory treats it as a Claude one. `server_error` is retried in the same session with the same growing wait, up to `SERVER_ERROR_RETRIES` times (`crates/foundryd/src/factory/ledger/steps.rs`). Any other kind ends the run with `StuckCode::SessionApiError`. A build marks what paid (AP16) in two more cases, and the machine it runs on decides both, from what it has on its own disk. The coordinator, which may be another machine, sends nothing for this and learns the result from the synced `AccountRecord` or `agents`. (1) **Its retries ran out:** the session's stored turns end with more than `SERVER_ERROR_RETRIES` `server_error` turns in a row. (2) **It is the third build in a row that failed on that key:** the payer's folder has a small file with the key id and the ids of the build sessions that ended on it with at least one failed turn and no completed one. The machine adds a session's id before it writes that the session ended, so a restart in between neither loses it nor counts it twice. At three ids it marks the payer. A completed turn on that key empties the list, and a new key id starts a new one. A build that a person stopped before any turn failed is not added. So a restart, and a run that moves to another coordinator, change neither count. This is a condition for step 3: if C4 shows that no event carries the failure, no Codex build ships.

A scheduled session follows the same rules as a build, because nobody is at the terminal. Schedules run Claude only until this step, and then take a provider, with AP5's rule for a change of agent.

## Decisions: API keys and endpoints

Today a Claude session is paid for by a signed-in account or by the machine's gateway. This adds two things: an API key as an account, for Claude and for Codex, and an endpoint for Codex.

| # | Decision | Detail |
|---|---|---|
| AP19 | **An API key is an account** | It is an `AccountRecord` with `kind: api_key`, in the same preference order, with the same Disable and Remove. Add account gains "API key" beside the sign-in. The person types a label and pastes the key, for each machine they tick. The browser sends it to the new route `POST /api/machines/{id}/accounts/key`, with `provider`, `label`, `key` and, when the identity was removed before, `re_add` (below). That machine makes the account's folder, stores the key and writes the record. The key is kept in the machine's secret store (`FileSecrets`, `crates/foundryd/src/secrets.rs`) under `provider-key:<local id>` (*new*). The identity is `key/<label>`, never the key or a hash of it, and `AccountRecord.email` holds the label. Each time a key is stored, a first one or a replacement, it gets a new random **key id**, which goes in `AccountRecord.key_id` and in each session that runs on the key. Replacing a key changes it on that machine and keeps the row. **Remove is for the identity, on every machine, as A14 has it.** Each machine that holds the identity deletes its stored key when it marks its row removed. An offline machine does both when it next joins, so a person who needs the key dead now revokes it with the vendor, and the dialog says so. Deleting the key differs from a subscription, whose folder keeps its sign-in. A session that is running keeps the key it was given until it ends. **Adding the label again does not bring an old key back.** It needs the key again, and a machine that was offline throughout must still delete the one it has. The settings hold a random id for each re-add, and keep it (`Returned.re_add`, `crates/foundry-proto/src/settings.rs`). The form always sends the id it sees there as `re_add`, for a first key on another machine and for a replacement too. For an identity that is in the Removed set it makes one new id instead, and sends the same one to every ticked machine. A machine first takes the identity out of the Removed set with that id, or finds that another one has, and waits until its own copy of the settings holds the id, as a sign-in waits today (`left_removed`, `crates/foundryd/src/accounts.rs`). Only then does it store the key, with the id in a file beside it. Replacing a key keeps that file. Two requests are refused with "\<label> was removed. Add it again.": one for a removed identity whose id is the one the settings held before the removal, as from a tab opened before it; and one for an identity that is not removed, when the settings hold an id and the request has none or another. The second would otherwise store a good key that the next line deletes. **An add that fails on one machine never removes the identity again.** A sign-in that fails does (`put_back`, `accounts.rs`), but a key's id is shared by every ticked machine, so that would delete the key on a machine where the add worked. The machine that failed deletes what it stored and says so, the identity stays out of the Removed set, and the person adds the key there again with the id the settings now hold. So when the settings hold a re-add id for the identity and the file has another or none, the key is older than the removal: the machine deletes it and marks its row removed |
| AP20 | **A subscription is only ever signed in through the vendor's flow** | Foundry never holds its token, and has no box to paste one into. This holds for `CLAUDE_CODE_OAUTH_TOKEN`, for Codex's access tokens (`codex login --with-access-token`) and for a copied `auth.json`. Foundry does not use `codex login --with-api-key` either: it would put a second copy of the key in the folder, out of reach of Remove |
| AP21 | **The key reaches the agent in its environment only** | **Codex:** the session's profile sets `model_provider = "foundry"` and a provider table with `base_url = "https://api.openai.com/v1"` and `env_key = "FOUNDRY_PROVIDER_KEY"`. The value is only in the environment of the `codex` process. `CODEX_API_KEY` cannot be used, because OpenAI supports it for `codex exec` and not for the terminal app ([environment variables][cx-env]). The profile also drops the variable from every command Codex runs, with `filters = { "FOUNDRY_PROVIDER_KEY" = "exclude" }` under `[shell_environment_policy]`. Codex keeps names with `KEY` or `TOKEN` in them by default ([configuration][cx-ref]). An offline run showed that the filter drops this variable and keeps `GH_TOKEN`, which a build needs to push. `ignore_default_excludes = false` drops both, so it is not used. **Claude:** `ANTHROPIC_API_KEY`, which Anthropic gives for "direct Anthropic API access with a key from the Claude Console" ([authentication][cc-auth]). Claude's own commands can read it, as they can read the gateway key today. **Inherited keys:** the daemon's own environment can hold a model key. A Codex session gets no model credential but its own: `OPENAI_API_KEY`, `CODEX_API_KEY`, `CODEX_ACCESS_TOKEN`, `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN` and `CLAUDE_CODE_OAUTH_TOKEN` are all removed from what it inherits, so a machine that keeps one for Claude does not hand it to Codex's commands. A Claude session on a key account gets that account's `ANTHROPIC_API_KEY`, and neither an inherited one nor an inherited `ANTHROPIC_AUTH_TOKEN`. Claude on a subscription or on the gateway is launched as today (AP5) |
| AP22 | **An endpoint is per machine and per provider** | Claude's is the existing gateway: `gateway-url` and `gateway`. It must speak Anthropic's API and take a bearer token. Codex's is a second pair, `endpoint-url:codex` and `endpoint:codex` (*new*), which fills the same provider table as AP21. It must speak OpenAI's Responses API, because Codex's `wire_api` has `responses` as "the only supported value" ([configuration][cx-ref]). An endpoint that has only Chat Completions cannot serve Codex, and the form says so: "Codex needs an endpoint that speaks OpenAI's Responses API." A URL with no key refuses the start, as the gateway does. A key with no URL cannot be saved. Each saved key gets a key id, as in AP19, which goes in `agents`. The page repeats `MachineGateway.tsx`'s warning for its own vendor: the endpoint is for upstreams the person is permitted to call, and never one that routes calls through a subscription. **Its folder:** a Codex session on the endpoint has `CODEX_HOME` set to `$FOUNDRY_HOME/endpoints/codex` (*new*), mode 0700, one for the machine, so it works with no account at all. Foundry makes it when the endpoint is saved, and again at a start if it is missing, with a `config.toml` that has `cli_auth_credentials_store = "file"`. Nobody signs in there. It stays when the endpoint is removed, because it holds the conversations |
| AP23 | **How a session picks** | In this order. (1) The machine has an endpoint for the session's provider: it is used, and the account list does not apply there (ai-accounts, A12). This is so for a resume too, in the folder the conversation is in (AP11), as a resumed Claude session goes through the gateway today. (2) The person picked an account: that one. A resume without an endpoint has its account already, the one in `began_on` (AP11), and no other is picked. (3) Otherwise the first account of that provider in the preference order that is not Disabled and is on the machine (A6). The chosen account must be Ready, or the start is refused with the reason. There are two exceptions, and both need a person: "Try again", for an account that is At limit (A10) or Failed (AP16, AP25), and the one session that approves a Claude key (AP25). "Try again" never lets a start through on an `Unknown` account. An endpoint marked failed is refused in the same way, with the same "Try again". Foundry never goes on to the next one, so a subscription at its limit never turns into spending on a key. The start dialog names what pays: "Subscription", "API key" or "Endpoint" |
| AP24 | **What may pay for factory work** | **Claude:** no change (A8). A key is one more kind of account in the order. **Codex:** an endpoint or an API key only. In step 3 of AP23 a ChatGPT subscription is not a candidate, wherever it is in the order. With neither, the run is held with "Codex factory work needs an OpenAI API key or an endpoint on \<machine>." The Codex sign-in form says: "A ChatGPT plan runs the sessions you start. Factory work needs an OpenAI API key." The reason is in Vendor terms. A later agent's spec sets its own line here |
| AP25 | **Is the key good?** | Foundry does not call the vendor to find out. A Codex key is Ready once stored. A Claude key needs one more step: in the terminal app Claude Code asks once whether to use the key and remembers the answer ([authentication][cc-auth]). An unattended session would stop at that question. So adding a Claude key opens an ordinary session in that account's folder, and the account is `Unknown` until a turn completes there. That session is the one start allowed on an `Unknown` account. New Session and the factory are refused on it as today. The completed turn makes the account Ready when the session's `key_id` is still the account's. A session on a key that has since been replaced does not approve the new one. That a turn does this is new: today `after_turn` (`claude.rs`) only clears At limit. It costs one short model call, and the form says so. Replacing a Claude key starts this again. **No status check for a key.** `claude auth status` and `codex login status` answer about a sign-in, and a key's folder has none, so they would mark a good key Signed out. An `api_key` account skips them at a start, at a resume and in the five-minute round. **When a key stops working:** a Codex key follows AP16. A Claude key is marked Failed when a turn ends with `authentication_failed` or `billing_error`, and At limit on `rate_limit` as today. Only a turn on the key the account has now does this (AP16). It leaves Failed when the key is replaced and approved, or when a turn completes after "Try again", which New Session offers with AP16's sentence |

### How a key stays out of logs, records and answers

| Where it could leak | What stops it |
|---|---|
| The request | The key is in the JSON body, never in a URL. The route is relayed between machines as the gateway's is, and the relay logs no body |
| The daemon's store | `secrets.json`, mode 0600, as today. The new names go in `storable` and in `is_hidden_name` (`secrets.rs`), in one change. A name in the first and not the second would be stored and not hidden |
| Log lines, errors, a session's trail and briefs | `hide_known` and `redact` hide every value under a hidden name. The session's own value goes in its given file through `given_json` (`claude.rs`), so it stays hidden after the key is replaced |
| Debug output | The type that holds an endpoint or key prints `<redacted>`, as `Gateway` does (`crates/foundryd/src/gateway.rs`) |
| Records and sync | `AccountRecord` has the label, the kind and the key id. `Session` has the key id. `MachineHeld` has an endpoint's key id and whether it failed. None has the value, a part of it or a hash. The key id is random, so it says nothing about the key |
| Answers | No route returns a key. The new route answers with the record. Settings shows "Set" and a Replace button |
| The profile file | It names the variable and never holds the value |
| The process list | The value is never an argument |
| The agent's environment | Codex: the variable is dropped from every command, and no other vendor's key is inherited from the daemon (AP21). Claude: its commands can read it, as they can read the gateway key today |
| The machine's files, read by the agent's commands | **Manual sessions: nothing stops it, for either agent.** A command runs as the same user and can read `secrets.json` and the given file, and so this key and every other secret there. It is so today, and it is in Risks. Factory builds: SP4's no-read list. Codex seats: the seat's profile (AP18) |

### The exact change to ADR 0112

The issue that builds AP19 makes this change (issue F). The file keeps its name, so links to it hold.

1. The title becomes `# 112. Foundry never holds a subscription's credential`.
2. The status line becomes `Status: accepted, 2026-12-16; amended <the day it lands>`.
3. In Context, this paragraph is added at the end:

   > An API key is not a subscription. The vendor issues it to be put in a program, and OpenAI names it as the way to authenticate automation. Foundry already kept one kind, the `gateway` key, as a machine secret. `docs/specs/agent-providers.md` extends that to a provider's own key.

4. In Decision, the first bullet's opening, "Claude Code holds the credential (A2).", becomes "The vendor's CLI holds a subscription's credential (A2)." The rest of the bullet is unchanged.
5. In Decision, these two bullets are added at the end:

   > - An API key may be kept as a machine secret, as the `gateway` key is: in the secret store of the machine that uses it, added there by a person, and given to a session in its environment only. No record, log line, error or API response holds it. It is an account of kind `api_key` or a provider's endpoint key. A subscription's token, a `CLAUDE_CODE_OAUTH_TOKEN`, a Codex access token and an `auth.json` are never kept this way.
   > - A start never moves from a subscription to a key by itself.

6. In Code, `crates/foundryd/src/secrets.rs`: `storable`, `is_hidden_name` is added, and `AccountKind` joins the names under `crates/foundry-proto/src/factory.rs`.
7. In `docs/adr/README.md`, the entry for 112 takes the new title.

The issue that builds Codex's sign-in (B) adds one more bullet to Decision:

> - Codex holds its own credential in the same way. Each sign-in is a folder with `CODEX_HOME` set to it, made by the unmodified `codex login`. Foundry reads only the exit code of `codex login status`, and never opens `auth.json`.

## Antigravity, Gemini CLI and Grok

No design follows from this table. It says where each agent stands against the shape today. Versions are in "What was checked". `missing` means that the vendor's own reference lists the commands, flags or events of that kind and this is not among them.

| Shape | Antigravity CLI (`agy`) | Gemini CLI | Grok Build |
|---|---|---|---|
| S1 sign-in | supported: `agy login`, `--no-browser` ([reference][ag-ref]) | supported, in the terminal app only, for an enterprise licence ([authentication][gm-auth]) | supported: `grok login`, `--device-auth` ([reference][gk-ref]) |
| S1 status check | supported: `agy login --status` exits 0 or 1 ([reference][ag-ref]) | missing ([reference][gm-ref]) | missing ([reference][gk-ref]) |
| S2 model | supported: `--model` ([reference][ag-ref]) | supported: `--model` ([reference][gm-ref]) | supported: `--model` ([reference][gk-ref]) |
| S2 effort | supported: `--effort` ([reference][ag-ref]) | missing as an argument; a thinking level is in settings ([configuration][gm-conf]) | supported: `--effort` ([reference][gk-ref]) |
| S2 first message | supported: `--prompt-interactive` ([reference][ag-ref]) | supported: `--prompt-interactive` ([reference][gm-ref]) | unknown: the reference lists one for headless runs only ([reference][gk-ref]) |
| S2 resume | supported: `--conversation <id>` ([reference][ag-ref]) | supported: `--resume` ([reference][gm-ref]) | supported: `--resume <id>` ([reference][gk-ref]) |
| S3 a folder per account | missing: the sign-in is in the system keyring ([troubleshooting][ag-trouble]) and no page names a folder setting | supported: `GEMINI_CLI_HOME` ([enterprise][gm-ent]) | supported: `GROK_HOME` ([settings][gk-set]) |
| S3 settings for one session | missing for hooks: `--settings` covers `settings.json` ([reference][ag-ref]), and hooks are read from a workspace, global or plugin `hooks.json` ([hooks][ag-hooks]) | supported: `GEMINI_CLI_SYSTEM_SETTINGS_PATH` ([configuration][gm-conf]) | unknown: hooks are read from the home folder or the project ([hooks][gk-hooks]), and no page names a file for one session |
| S4 waiting for a person | missing: no such event ([hooks][ag-hooks]) | supported: `Notification` with `ToolPermission` ([hooks][gm-hooks]) | unknown: `Notification` is "The agent sends a notification", and the page does not say when ([hooks][gk-hooks]) |
| S4 turn ended | supported: `Stop` ([hooks][ag-hooks]) | supported: `AfterAgent` ([hooks][gm-hooks]) | supported: `Stop`, and `StopFailure` for a failed turn ([hooks][gk-hooks]) |
| S5 last message | missing from the `Stop` event ([hooks][ag-hooks]) | supported: `prompt_response` ([hooks][gm-hooks]) | unknown: the fields of `Stop` are not listed ([hooks][gk-hooks]) |
| S6 transcript | supported: `transcriptPath` ([hooks][ag-hooks]) | supported: `transcript_path` ([hooks][gm-hooks]) | unknown: no path is listed ([hooks][gk-hooks]) |
| S7 permission bound | unknown: there is a sandbox, but `--sandbox` has "no effect" where the machine cannot run one ([sandbox][ag-sand]), and no page gives a way to require it | unknown: Seatbelt on macOS, but a container tool on Linux ([sandbox][gm-sand]) | unknown: sandbox profiles on both systems, but a command's network is held on Linux only ([sandbox][gk-sand]) |
| S8 read-only start | unknown: `--mode plan` "outlines a plan before making edits" ([settings][ag-agent]); no page says it cannot write or read outside | unknown: plan mode allows writes to `.md` plan files, and no page says that it bounds reads ([plan mode][gm-plan]) | unknown: `--tools` and a `strict` sandbox profile exist ([reference][gk-ref], [sandbox][gk-sand]); whether they give a seat's bound was not tested |
| S9 model list | supported: `agy models` ([reference][ag-ref]) | missing ([reference][gm-ref]) | supported: `grok models` ([reference][gk-ref]) |
| Runs with no Node | unknown: no page says | missing: the npm package needs Node 20 or later ([package][gm-npm]) | supported: the installer fetches a native binary ([installer][gk-inst]) |
| API key | supported: `GEMINI_API_KEY` with `modelProvider: "gemini"` ([reference][ag-ref]) | supported: `GEMINI_API_KEY` ([authentication][gm-auth]) | supported: `XAI_API_KEY` ([enterprise][gk-ent]) |
| **What blocks it** | No event for a session that waits for a person. No last message. One sign-in per machine user. Hooks cannot be set for one session | It needs Node on the machine. A Google AI Pro, Ultra or free plan no longer works in it: "Free individual access and Google AI Pro / Ultra (Google One) moved to Antigravity CLI" ([README][gm-readme]) | The four `unknown` rows for hooks: one session's settings, waiting, last message and transcript. An offline and a signed-in test of 1.0.116 would settle them |

So Grok Build is the closest to the shape. Gemini CLI has the hooks and fails on Node and on plans. Antigravity CLI is the only one that takes a Google plan, and it fails on hooks. Phase 4 of onboarding-personas.md stays blocked.

## Vendor terms

Read on 2026-12-22. The question for each is whether a subscription may run with nobody at the terminal. This is a reading by an engineer, not legal advice.

### OpenAI

- [CI guide][oa-ci]: "The right way to authenticate automation is with an API key. Use this guide only if you specifically need to run the workflow as your Codex account." It calls that an "advanced workflow for enterprise and other trusted private automation", and says "Do not use this workflow for public or open-source repositories." and "Do not share the same file across concurrent jobs or multiple machines."
- [Authentication][cx-auth]: "Use API key authentication for programmatic Codex CLI workflows, such as CI/CD jobs."
- [Non-interactive mode][cx-exec]: "API keys are the right default for automation because they are simpler to provision and rotate."
- [Terms of Use][oa-tou], effective 2026-01-01, under "What you cannot do": "Automatically or programmatically extract data or Output", and "circumvent any rate limits or restrictions".

**Factory work on a ChatGPT plan: no.** The terms do not forbid it in one sentence. OpenAI's guidance points automation at a key, and its one exception is narrow: trusted, private, one job at a time for each sign-in. A factory runs several sessions at once, and may build public repositories. Whether to use the exception is AP-Q1. Manual sessions on a plan are the product's ordinary use.

### Google

- [Antigravity Additional Terms][ag-terms] forbid "using entitlements or credentials (such as OAuth tokens) provided by the Antigravity service directly within third-party software, tools, or services outside the official Antigravity runtime" and "sharing, pooling, or reselling individual entitlements across multiple users". They then say: "However, running the unmodified Antigravity harness through its supported interfaces—such as wrapping it with a third-party user interface (e.g., via agent client protocol), calling it as a tool or subagent from another harness, using the Antigravity CLI in headless mode, or configuring it through supported customization and extension mechanisms (such as custom agents, MCP servers, skills, rules, hooks, plugins, or supported prompt extensions)—is permitted."
- [Gemini CLI's terms page][gm-tos]: "Directly accessing the services powering Gemini CLI (for example, the Gemini Code Assist service) using third-party software, tools, or services (for example, using OpenClaw with Gemini CLI OAuth) is a violation of applicable terms and policies."

**Factory work on a Google plan: probably allowed through the unmodified `agy`, not through Gemini CLI.** Headless use of `agy` is permitted in those words. They do not say "unattended", so it is AP-Q2. Gemini CLI no longer takes a personal plan.

### xAI

- [Terms of Service, consumer][xa-tos], last updated 2026-10-27: "You may not share your account credentials or make your account available to anyone else".
- [Acceptable Use Policy][xa-aup], effective 2026-08-14, forbids "Accessing the Services through unauthorized automated or non-human means, whether through a bot, script, or otherwise".
- [Grok Build, enterprise][gk-ent] gives browser sign-in for "Interactive terminals with a browser" and an API key for "Scripts, CI/CD, headless automation".

**Factory work on a Grok plan: the terms do not say.** The policy forbids "unauthorized" automation and does not say whether xAI's own CLI on a plan is authorized. It is AP-Q3. Until it is answered, the answer is no.

## Testing

Tests first, as `AGENTS.md` says. No test but the contract tests makes a model call.

**Fake agent.** `crates/foundry-fake-agent` gains a Codex mode: it takes AP10's arguments, reads the profile file, and posts Codex's events. Without it no fleet test can run a Codex session.

**Unit and API tests**

- The wire: a record, a start and a settings copy with no provider mean Claude; an unknown one is `Unknown`; each new field is absent when empty. A sign-in for Codex with no label is refused.
- AP4: a copy, and an edit, from a machine below `AGENT_PROVIDERS_SINCE` leaves the held provider, model and effort of builds, of each seat and of a schedule as they were, and Codex's part of `accounts` and the overwritten values too. The copy sent to that machine has Claude's defaults and a paused schedule. A Codex start passed on to it is refused with AP4's sentence.
- AP4, a converted copy: machine A sets Codex, older machine B gets the converted copy, and machine C, which has not seen the edit, gets B's copy first and A's second, and then the other way round. All that speak the constant end on Codex, with nothing noted as overwritten. The same when B changes another field of that setting in between, and when B is updated while it holds the converted copy. For builds, a seat, a schedule and an overwritten value.
- AP4, taking away: with an older machine in the fleet, and with one that is offline, a key and a Codex sign-in can be disabled and removed, and builds can go back to Claude. Enabling one, adding one back and choosing Codex are refused. The older machine's copy does not undo a removal.
- An unchanged Claude launch: argv, environment and settings file are the same as before, for each kind of session on a subscription and on the gateway, with a model key in the daemon's environment too. A session on a key account gets only that account's key.
- Codex's argv, profile file and environment for a start, a resume, a first message that is short, long, of several lines, starts with `-`, or is the word `review`, and each of a subscription, a key and an endpoint. With every variable that AP21 names set in the daemon's environment, a Codex session has none of them. An endpoint on a machine with no account starts in the endpoint's folder, and nothing is written to `~/.codex`.
- A resume, for each of a conversation that began on a subscription, a key and the endpoint: it stays in its folder; with an endpoint set, the endpoint pays and `key_id` is the endpoint's; with none, its own account pays; with neither, it is refused with the reason. A conversation that began on an account, was resumed once on the endpoint and is resumed again stays in the account's folder, with the endpoint still set and with it removed.
- Signing in again: a Failed, a Signed out and an Unknown Codex account each go back to Ready in the same folder, with their conversations. A cancelled sign-in changes nothing. A Ready account's label is refused.
- Each row of "Codex's events", from a recorded payload. A prompt sent after an idle `SessionEnd` shows Working, then Waiting or Idle. A failed attempt that is retried is not a failed turn. A failed turn is found with `Stop` and without it, and its message is in no record or log. A failed request and then `Interrupt` is Idle with no error, and a prompt sent within the two minutes that then completes has no error either. The terminal's exit drops the wait. After a daemon restart within the two minutes the failed turn is still written, and is not when a `PreModelRequest` then arrives. One test for each row of the `api_error` table: a 429 for a spent quota is `billing_error`, and a too-long conversation with no status is `unknown` and is not retried.
- AP16: `authentication_failed` and `billing_error` mark the account or the endpoint at once, and hold factory starts with the reason. One `server_error` and one `unknown` mark nothing. "Try again" lets a person's start through, and is not offered on an `Unknown` account. A completed turn, a new sign-in or a new key clears the mark, and a status check does not. The refusal has AP16's exact sentence, for a key, a subscription and an endpoint.
- The key id: a session on a key that was then replaced fails, and completes, and the new key's status does not change, for an account and for an endpoint. A completed turn on a replaced Claude key does not approve the new one.
- AP25: a Claude key account is `Unknown`, takes only the approving session, and is Ready after its turn. No status check runs for a key, at a start, a resume or the round. On a Ready key, `authentication_failed` and `billing_error` each make it Failed and hold factory starts, and `rate_limit` makes it At limit. A completed turn after "Try again", or an approved replacement, makes it Ready again. The same three errors on a Claude subscription do what they do today: only `rate_limit` changes its status.
- AP5's models, both ways: with builds on Codex, a default seat, the gate session, the review session and a Vims run start on `opus` and `high`, and the arbiter and the Director on `fable` and `high`; a Codex seat with no model or effort is refused.
- AP5's change of agent, in both directions, for builds, a seat and a schedule: a save with no model, or with the stored model of the other agent, is refused with its sentence. A save that names Codex with any model from `KNOWN_MODELS` is refused, also when another model was stored: `sonnet` where `opus` was. A seat may go back to Claude with no model. A save with no provider keeps the stored one, and is refused when that is Codex and the save has `opus`. The web fills in or clears the model on the switch.
- Step 3, a run: it keeps its agent when Settings change, and a run started again on Claude after a Codex one reads as Claude. A `server_error` is retried up to `SERVER_ERROR_RETRIES` times and then marks the payer. Any other kind ends the run with `SessionApiError`. Three builds in a row that failed mark the payer, a completed turn starts the count again, and a build stopped with no failed turn does not count. With coordinator A and a build on worker B, the mark is on B's record and A holds the next start; the same after B restarts between two of the builds, and after the lease moves to another machine. A machine that reports no build sandbox takes no Codex run.
- Step 2, a seat: a machine that reports no read-only seat takes no Codex seat, and says why. A seat's environment has no GitHub token, and it gets no skills hub and no lessons. `PermissionRequest` answers `deny`, and `PreToolUse` refuses `apply_patch`. The seat's profile has `approval_policy = "never"`, `web_search = "disabled"`, no MCP server, the project `untrusted`, `project_doc_max_bytes = 0`, the network off, and read on AP18's four places and nothing else.
- The build's profile denies `$FOUNDRY_HOME/secrets.json`, the sessions' given files, every folder under `$FOUNDRY_HOME/accounts` and the endpoint's folder. The seat's profile grants none of them.
- AP23's order, with one test for each refusal. A subscription at the top of the order is never used for Codex factory work (AP24), and a subscription that is not Ready never falls to a key.
- AP19's re-add id: a key sent with an id from before the removal is refused, and so is one with no id or another id when the settings hold one. After a re-add, a machine added later sends the id it sees and keeps its key at the next settings change, and so does a machine whose key is replaced. A removed label is added on A and B with one id and A fails to store it: B keeps its key, the identity stays out of the Removed set, and A takes the key at a second try.
- Each row of "How a key stays out": a marker value is stored, used, replaced and removed, and is then looked for in the log, the records, every answer, the trail and the profile file.
- A schedule changed with no provider keeps the one it had.
- `codex login status` read by exit code, with a time limit, and its text never kept.

**Fleet tests.** A two-machine fleet starts a Codex session on the other machine. A machine below `AGENT_PROVIDERS_SINCE` refuses it and starts nothing. A key added on both machines and then removed is gone from both. With one machine offline at the removal, its key is gone after it joins again. It is gone too when the label was added again on the other machine before it joined, and the other machine keeps its new key. A label added again on both machines at once keeps both keys, and so does a second removal and re-add.

**Contract tests.** A new file, `crates/foundryd/tests/codex_contract.rs`, `#[ignore]`, run by hand with `FOUNDRY_CODEX_CONTRACT=1` (*new*) on a Mac and a Linux machine. Each settles an `unknown` above. If one fails, the last column is what the issue that needs it does.

| # | Question | If the answer is no |
|---|---|---|
| C1 | With AP10 and AP11, does Codex start with no question about the folder, the hooks or the sign-in, and take a first message of `review` and one that starts with `-` as a prompt, at a start and at a resume? | The session shows Waiting for you, and the person answers once. Factory work waits for a fix |
| C2 | Does a hook from the profile file reach the daemon on localhost? | Step 1 does not ship: there is no session state |
| C3 | Does `SessionStart` fire before the first prompt? | The session is Idle when its terminal first goes quiet |
| C4 | After a failed model call, does `PostModelRequest` say `failed`, does `Stop` follow, and what does `error` say for a 5xx, a refused connection, a failed name lookup, a timeout, a 429, a spent quota, a refused key, a conversation that is too long and a plan's limit? | No `Stop`: the two-minute rule finds the failure. No `failed` either: a manual session turns Stuck, and no Codex seat or build ships. No status in any message: only the exact texts recorded here are `server_error`. Every other failure is `unknown`, so it ends the build at once, and the third such build in a row marks the payer. A spent quota that looks like any other 429 is `server_error`, so the payer is marked when the retries run out |
| C5 | Does a question that is not an approval fire `PermissionRequest`? | It stays Working, and the guide says so |
| C6 | Does a pasted message of several lines arrive as one prompt? | A later message of several lines goes in a 0600 file, and the line that names it is typed, as AP10 does for the first |
| C7 | Does the provider table in AP21 work with only the variable, on a folder with no sign-in? Does it also work, and does the variable pay, for a resume in a folder that has a ChatGPT sign-in and a conversation that began on it? | For the first: the folder's `forced_login_method` is `api` and the person signs in with the key themselves. AP20 is then revisited. For the second: while the machine has an endpoint, a resume of a conversation that began on an account is refused: "This conversation began on \<label>. Start a new session." It never goes round the endpoint |
| C8 | Does `codex login status` name the account? | Nothing changes: the label stays typed |
| C9 | On both systems, does the seat's profile hold, with a real `cat` of `secrets.json`, a given file, a file in an account's folder and one in the endpoint's folder each refused, and is `apply_patch` refused? | That system takes no Codex seat |
| C10 | Do the build's profile and network rules hold, on both systems, with a real `cat` of the same four files each refused, and does a denied fleet address stay denied by IP? | That system takes no Codex build |
| C11 | Is a seat's prompt free of the workspace's `AGENTS.md`? | No Codex seat ships |

One Claude contract test is added to `claude_contract.rs`: a key approved once in a `CLAUDE_CONFIG_DIR` is not asked about again in that folder. If it is asked again, Claude keys are for manual sessions only.

**On a real fleet**, before step 1 is called done: journey J6 of onboarding-personas.md on one Mac, by hand.

## Risks

- **Codex changes under us.** It released 0.179.0 five days before this was written, and marks permission profiles beta. An update can rename a key, and Codex may ignore a key it does not know. The contract tests are run by hand, so they notice only when someone runs them. The machine reports the CLI's version, so a person can see that it moved.
- **`--dangerously-bypass-hook-trust` with a trusted project runs the repo's own Codex hooks with no review.** Manual sessions have this. It matches Claude today, where `mark_trusted` lets a repo's hooks run. A person who opens a repo they do not trust should not start a session on it. Factory work marks the project `untrusted`.
- **More prompts in a manual Codex session.** A worktree's git folder is in the clone, outside Codex's workspace, so Codex asks before each `git commit`. The person can allow it for the session. AP-Q7 is whether Foundry should.
- **A manual session's commands can read every secret Foundry keeps on that machine.** They run as the same user, so `cat` on `secrets.json` or a session's given file works, for Codex and for Claude. This is so today for the gateway key and the GitHub tokens, and a provider key joins them. Dropping the variable (AP21) closes only the environment. A person who minds uses a key with a spending limit. Factory builds are closed by SP4's list, and seats by their profile.
- **A dead key can use up some runs, and a good one can be held.** Foundry marks a key at once only for a refusal or a billing error (AP16). A key that fails in a way Foundry cannot name costs up to three builds before it is held, and one behind a long outage costs twelve retries. An outage that Codex reports in words C4 did not record ends each build at its first failure, so it holds the key after three builds. The other way, three builds that each fail for their own reason hold a good key. The hold says why, and one start clears it.
- **A key spends money with no plan limit to stop it.** Foundry never picks one by itself after a refusal (AP23), but a key that is first in the order pays for every run. The vendor's own spending limit is the stop.
- **A typed label can be wrong.** Two accounts with one label look like one across machines. The effect is on what the page shows and on the order, not on which folder a session uses.
- **Tool hooks do not bound Codex.** They can be missed or fail open. AP18 and step 3 rest on the operating system's sandbox, and a machine without it takes no Codex factory work.
- **Terms change.** The quotes are from one day. Each later step reads them again before it ships.

## Changes to other documents

Made by the build issues, not by this spec. This pull request changes only [README.md](README.md).

| Document | Change | Issue |
|---|---|---|
| [ADR 0112](../adr/0112-foundry-never-holds-a-model-credential.md) | As written above, with its entry in `docs/adr/README.md` | F, B |
| `AGENTS.md`, the session invariant | "Its state comes from Claude Code's hooks, never from reading the screen, and every model call it makes goes through the gateway when the machine has one (`ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` are set on the session), and on the account its start chose (ai-accounts.md) when the machine has no gateway." becomes "Its state comes from its agent's own hooks, never from reading the screen (`docs/specs/agent-providers.md`, AP12), and every model call it makes goes through the machine's endpoint for its provider when there is one (for Claude, the gateway: `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` are set on the session), and on the account its start chose (ai-accounts.md) when there is none." | D |
| `AGENTS.md`, the area table | A row, "Agent providers", with this spec and `crates/foundryd/src/sessions/codex.rs` | C |
| [onboarding-personas.md](onboarding-personas.md) | Phase 3 points here. OP-Q2 is answered: manual sessions on a plan, factory work on a key. In Out, "Foundry holding any model credential or API key (ADR 0112)" becomes "Foundry holding a subscription's credential (ADR 0112)". OP6's "Foundry holds no key" gains "for a sign-in". Phase 4's blockers point to the table above | Q |
| [optional-gateway.md](optional-gateway.md) | Step 2 points here. The Out line on "A provider added as a raw API key" is replaced by a pointer to AP19. Its last sentence, that Foundry never calls a model API itself, stays | Q |
| [ai-accounts.md](ai-accounts.md) | A1, A2 and A3 gain Codex and keys (AP7, AP8, AP19). A8 gains AP24. A10 gains a Failed account (AP16). A11 gains a resume on an endpoint (AP11). A12 becomes per provider (AP22). A14 gains the removal of a stored key and the re-add id (AP19). A18's rail shows Codex. In Out, the line on Codex points here, and Grok and Gemini stay | Q |
| [council.md](council.md) | CN1 gains a provider for each seat. CN2 gains the Codex bound (AP18). In Out, "Seats that are not sessions" loses Codex, and "holding a model credential" becomes "holding a subscription's credential" | M |
| [session-permissions.md](session-permissions.md) | A pointer from SP1 to the Codex table | O |
| `docs/guide/`, `docs/install.md`, `docs/feature-map/settings-accounts.md` | How to add a key, an endpoint and a Codex sign-in; that Codex must be installed | Q |

## Open questions for Tom

Each has a recommended answer, and the spec is written to it.

- **AP-Q1. Should factory work ever run on a ChatGPT plan, under OpenAI's exception for trusted private automation?** Recommended: no. A key is what OpenAI recommends, and the exception needs one job at a time and no public repository.
- **AP-Q2. Do Google's words permit `agy` on a personal plan with nobody at the terminal?** Recommended: read them as yes for the unmodified CLI, and confirm it when Antigravity's own spec is written. It is blocked today for other reasons.
- **AP-Q3. May a Grok plan run unattended?** The terms do not say. Recommended: no. Take an API key only, unless xAI says otherwise in writing.
- **AP-Q4. Should Foundry check a key with the vendor when it is added?** Recommended: no. Foundry calls no model API, and a wrong key shows itself in the first session.
- **AP-Q5. Is a typed label good enough to say that two sign-ins are one account?** Recommended: yes, for keys and for Codex. The other way is to read `auth.json`, which ADR 0112 forbids.
- **AP-Q6. Should the person's existing `~/.codex` sign-in be listed, as Claude's default login is (A13)?** Recommended: no. Foundry would write files into it, and one more sign-in is cheap.
- **AP-Q7. Should a manual Codex session be allowed to write the clone's git folders, so that a commit does not ask?** Recommended: not in step 1. It would replace the person's own permission settings.
- **AP-Q8. One agent for all builds, or one for each project?** Recommended: one for the fleet, as `model` and `effort` are. A project's own value can be added later without a new shape.
- **AP-Q9. Should a Claude key be allowed for factory work?** Recommended: yes. Anthropic's documentation gives a key for direct API access, and a person with no plan has no other way to run the factory.

## The cut

"Waits for" lists only what the issue's code needs. Issue A is the one wire change. After it, B to K run side by side. An issue that also raises `PROTOCOL` does not make another wait: each takes the next number when it lands. Every issue brings its own tests.

| Issue | Content | Files | Waits for |
|---|---|---|---|
| A | The wire change (AP1, AP3, AP4, AP5): every row of the wire table, `AGENT_PROVIDERS_SINCE`, what a copy or an edit from an older machine keeps, `merge`'s rule for a converted copy, and which edits wait for every machine (AP4), AP5's rule in `model_and_effort`, and AP5's rules for a save; every use of Codex refused | `crates/foundry-proto/src/messages.rs`, `crates/foundry-proto/src/factory.rs`, `crates/foundry-proto/src/record.rs`, `crates/foundry-proto/src/settings.rs`, `crates/foundryd/src/api/actions.rs`, `crates/foundryd/src/api/accounts.rs`, `crates/foundryd/src/api/carry.rs` (`chooses`), `crates/foundryd/src/api/schedules.rs`, `crates/foundryd/src/api/factory.rs`, `crates/foundryd/src/api/council_settings.rs`, `crates/foundryd/src/factory/worker.rs`, `crates/foundryd/src/factory/ledger/steps.rs`, `crates/foundryd/src/factory/runs/progress.rs`, `crates/foundryd/src/factory/runs/gating.rs`, `crates/foundryd/src/factory/runs/activity.rs`, `crates/foundryd/src/coordinator.rs`, `crates/foundryd/src/coordinator/merge.rs`, `crates/foundryd/src/coordinator/edit_rules.rs`, `web/src/generated/wire.ts`, `web/src/generated/rest.ts` | none |
| B | Codex sign-in, signing in again, status and label (AP7, AP8, AP9), and the status check in the five-minute round (`Login::round`); the Failed mark on an account, set and cleared by key id or identity (AP16); its bullet in ADR 0112 | `crates/foundryd/src/codex_auth.rs` (*new*), `crates/foundryd/src/lib.rs`, `docs/code-map.md`, `crates/foundryd/src/accounts.rs`, `crates/foundryd/src/api/accounts.rs`, `crates/foundryd/src/sessions/claude.rs`, `docs/adr/0112-foundry-never-holds-a-model-credential.md` | A |
| C | Codex launch, resume and profile file (AP2, AP10, AP11, AP14), with `began_on` set and copied; the account's folder, key and endpoint are inputs to it | `crates/foundryd/src/sessions/codex.rs` (*new*), `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/daemon.rs`, `AGENTS.md` | A |
| D | Codex session state, the failed turn and its two-minute wait, kept over a restart, last message and transcript (AP12, AP13) | `crates/foundryd/src/sessions/mod.rs` (beside `watch_for_stuck`), `crates/foundryd/src/sessions/hooks.rs`, `crates/foundryd/src/sessions/claude.rs` (`TurnEnd`), `crates/foundryd/src/sessions/state.rs`, `crates/foundryd/src/sessions/turns.rs`, `AGENTS.md` | A |
| E | What a machine reports: version and models (AP6, AP15) | `crates/foundryd/src/codex_models.rs` (*new*), `crates/foundryd/src/lib.rs`, `docs/code-map.md`, `crates/foundryd/src/factory/held.rs` | A |
| F | API keys as accounts, for Claude and Codex: store with a key id, hide, route, remove, the re-add id, and the Claude environment (AP19, AP20, AP21, AP25). In `judged`, `account_turn_failed`, and "Try again" for a Failed account and not for an `Unknown` one (AP16). ADR 0112 | `crates/foundryd/src/secrets.rs`, `crates/foundryd/src/api/accounts.rs`, `crates/foundryd/src/api/carry.rs` (the key route), `crates/foundryd/src/accounts.rs`, `crates/foundryd/src/sessions/claude.rs`, `crates/foundryd/src/sessions/hooks.rs`, `crates/foundryd/src/sync/call.rs`, `docs/adr/0112-foundry-never-holds-a-model-credential.md`, `docs/adr/README.md` | A |
| G | Codex's endpoint: store, hide, route, its folder (AP22); its key id and whether it failed (AP6, AP16) | `crates/foundryd/src/endpoint.rs` (*new*), `crates/foundryd/src/lib.rs`, `docs/code-map.md`, `crates/foundryd/src/factory/held.rs`, `crates/foundryd/src/secrets.rs`, `crates/foundryd/src/api/machine_settings.rs` | A |
| H | Web, accounts: the Codex sign-in and "Sign in again" (AP8), the API key form with its re-add id (AP19), the endpoint form | `web/src/AddAccount.tsx`, `web/src/SettingsAccounts.tsx`, `web/src/accounts.ts`, `web/src/accountIcons.tsx`, `web/src/MachineGateway.tsx` | A |
| I | Web, starting: the provider rail, models, efforts, what pays, "not installed", "Try again" on any account a failed turn marked, Claude keys included, and on a failed endpoint, with AP16's sentences, the skills notice (AP17) | `web/src/NewSession.tsx`, `web/src/ModelPicker.tsx`, `web/src/EffortPicker.tsx`, `web/src/launch.ts`, `web/src/api.ts` (`startSession`, which builds the body field by field) | A |
| J | The fake agent's Codex mode | `crates/foundry-fake-agent/src/main.rs` | none |
| K | The Codex contract tests C1 to C11, and the Claude one, run and recorded on a Mac and a Linux machine | `crates/foundryd/tests/codex_contract.rs` (*new*), `crates/foundryd/tests/claude_contract.rs` | none |
| L | The pick (AP23) joined to B, C, F and G; a failed turn from D joined to B's and G's marks by key id; `endpoint_failed` (AP16); the fleet tests; Codex no longer refused for manual sessions. **Step 1 ships here** | `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/sessions/claude.rs`, `crates/foundryd/tests/fleet/accounts.rs` | B, C, D, E, F, G, H, I, J |
| M | Codex council seats (AP18, AP24), the machine's seat check (AP6) and the save rule | `crates/foundryd/src/factory/council.rs`, `crates/foundryd/src/factory/worker.rs`, `crates/foundryd/src/factory/fleet.rs`, `crates/foundryd/src/factory/held.rs`, `crates/foundryd/src/factory/runs/gating/reviewing.rs`, `crates/foundryd/src/api/council_review.rs`, `crates/foundryd/src/api/council_settings.rs`, `crates/foundryd/src/sessions/factory.rs`, `crates/foundryd/src/sessions/codex.rs`, `crates/foundryd/src/sessions/hooks.rs`, `docs/specs/council.md` | L |
| N | Web, council: a provider for each seat, and the model on a switch (AP5) | `web/src/SettingsCouncil.tsx` | A |
| O | Codex factory builds (step 3, AP24), the machine's build check (AP6), `LaunchProvider` written and read for each session of a run, a failed turn in a build with its retries, and the two counts that mark the payer, kept on the machine the build runs on, and Claude's defaults for what stays on Claude (AP5) | `crates/foundryd/src/sessions/codex.rs`, `crates/foundryd/src/sessions/factory.rs`, `crates/foundryd/src/sessions/turns.rs`, `crates/foundryd/src/sessions/mod.rs` (where a session's end is written), `crates/foundryd/src/api/factory.rs`, `crates/foundryd/src/factory/worker.rs`, `crates/foundryd/src/factory/fleet.rs`, `crates/foundryd/src/factory/held.rs`, `crates/foundryd/src/factory/placing.rs`, `crates/foundryd/src/factory/runs/start.rs`, `crates/foundryd/src/factory/runs/round.rs`, `crates/foundryd/src/factory/runs/building.rs`, `crates/foundryd/src/factory/runs/ruling.rs`, `crates/foundryd/src/factory/pass.rs`, `crates/foundryd/src/factory/runs/gating/ci.rs`, `crates/foundryd/src/factory/runs/gating/reviewing.rs`, `docs/specs/session-permissions.md` | L, session-permissions issues 2, 3 and 4 |
| P | Codex for schedules, on this machine and passed on to another, and the web's choice of agent for builds and schedules, with the model on a switch (AP5) | `crates/foundryd/src/schedule.rs`, `crates/foundryd/src/placement.rs` (`Want` and `Makes::start_on`, which carry a schedule's start), `crates/foundryd/src/api/placements.rs`, `crates/foundryd/src/api/schedules.rs`, `crates/foundryd/src/api/actions.rs` (`start_on`), `crates/foundryd/src/api/carry.rs` (`start_body`), `web/src/SettingsFactory.tsx`, `web/src/ScheduleFields.tsx`, `web/src/SettingsSchedules.tsx` (what a schedule shows, and the start that "Run now" builds) | O |
| Q | The other documents and the guide | `docs/specs/onboarding-personas.md`, `docs/specs/optional-gateway.md`, `docs/specs/ai-accounts.md`, `docs/guide/settings.md`, `docs/install.md`, `docs/feature-map/settings-accounts.md` | L |

Issues that touch one file at the same time stay in separate functions, as `AGENTS.md` asks:

| File | Issues |
|---|---|
| `crates/foundryd/src/lib.rs` and `docs/code-map.md`, one line each for a new module; a test fails without the second | B, E, G |
| `crates/foundryd/src/accounts.rs`, `crates/foundryd/src/api/accounts.rs`, ADR 0112 | B, F |
| `crates/foundryd/src/sessions/claude.rs` | B, D, F |
| `crates/foundryd/src/sessions/hooks.rs` | D, F |
| `crates/foundryd/src/sessions/mod.rs` | C, D |
| `crates/foundryd/src/secrets.rs` | F, G |
| `crates/foundryd/src/factory/held.rs` | E, G; later M, O |
| `AGENTS.md` | C, D |
| `crates/foundryd/src/sessions/codex.rs`, `crates/foundryd/src/sessions/factory.rs`, `crates/foundryd/src/factory/worker.rs`, `crates/foundryd/src/factory/fleet.rs`, `crates/foundryd/src/factory/runs/gating/reviewing.rs` | M, O |

K is not needed to build any issue. Its results decide whether L, M and O ship, so those three do not turn Codex on until the rows they rest on have passed.

[cc-auth]: https://code.claude.com/docs/en/authentication
[cx-auth]: https://learn.chatgpt.com/docs/auth
[cx-hooks]: https://learn.chatgpt.com/docs/hooks
[cx-approve]: https://learn.chatgpt.com/docs/agent-approvals-security
[cx-skills]: https://learn.chatgpt.com/docs/build-skills
[cx-perm]: https://learn.chatgpt.com/docs/permissions
[cx-ref]: https://learn.chatgpt.com/docs/config-file/config-reference
[cx-env]: https://learn.chatgpt.com/docs/config-file/environment-variables
[cx-exec]: https://learn.chatgpt.com/docs/non-interactive-mode
[oa-ci]: https://learn.chatgpt.com/docs/auth/ci-cd-auth
[oa-tou]: https://openai.com/policies/row-terms-of-use/
[ag-rel]: https://antigravity.google/api/releases.json
[ag-ref]: https://antigravity.google/docs/cli/reference/
[ag-trouble]: https://antigravity.google/docs/cli/troubleshooting/
[ag-hooks]: https://antigravity.google/docs/hooks/
[ag-sand]: https://antigravity.google/docs/sandbox/
[ag-agent]: https://antigravity.google/docs/agent-settings/
[ag-terms]: https://antigravity.google/terms/
[gm-readme]: https://github.com/google-gemini/gemini-cli/blob/v0.74.1/README.md
[gm-ref]: https://github.com/google-gemini/gemini-cli/blob/v0.74.1/docs/cli/cli-reference.md
[gm-conf]: https://github.com/google-gemini/gemini-cli/blob/v0.74.1/docs/reference/configuration.md
[gm-ent]: https://github.com/google-gemini/gemini-cli/blob/v0.74.1/docs/cli/enterprise.md
[gm-hooks]: https://github.com/google-gemini/gemini-cli/blob/v0.74.1/docs/hooks/reference.md
[gm-sand]: https://github.com/google-gemini/gemini-cli/blob/v0.74.1/docs/cli/sandbox.md
[gm-plan]: https://github.com/google-gemini/gemini-cli/blob/v0.74.1/docs/cli/plan-mode.md
[gm-tos]: https://github.com/google-gemini/gemini-cli/blob/v0.74.1/docs/resources/tos-privacy.md
[gm-auth]: https://geminicli.com/docs/get-started/authentication/
[gm-npm]: https://registry.npmjs.org/@google%2fgemini-cli/0.74.1
[gk-stable]: https://x.ai/cli/stable
[gk-inst]: https://x.ai/cli/unified/install.sh
[gk-ref]: https://docs.grok.com/build/cli/reference
[gk-hooks]: https://docs.grok.com/build/features/hooks
[gk-sand]: https://docs.grok.com/build/features/sandbox
[gk-set]: https://docs.grok.com/build/settings
[gk-ent]: https://docs.grok.com/build/enterprise
[xa-tos]: https://spacexsi.com/legal/terms-of-service
[xa-aup]: https://spacexsi.com/legal/acceptable-use-policy
