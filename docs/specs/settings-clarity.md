# Settings clarity

Product: Foundry. A change to P3's Settings: every setting that shapes a run says what it is, where its value comes from and what its default is. A control the fleet cannot change is disabled with its reason before anyone presses Save.

Status: approved 2026-12-19 by Tom. Written on 2026-12-19 against `main` at `35ce223d9`. See [docs/specs/README.md](README.md) for build status.

Pending amendment: [onboarding-personas.md](onboarding-personas.md) (draft) OP9 proposes a Director model setting, kept by Tom on 2026-12-20, that will change SC4, SC5 and SC7 when it is built. See its phase.

- **Sources.** It weighs 16 ideas taken from the settings of two other agent-control apps, T3 Code (`pingdotgg/t3code`) and Cloudroom (`davidondrej/cloudroom`). Each idea was checked against Foundry's code.
- **Council.** The same day, a council of five models (Claude, Gemini, Grok, Astra, GLMu) settled three calls unanimously over two rounds:
  - model and effort stay fleet-wide, with no override per project;
  - no command guard in this spec, with a session-permissions spec tracked as a follow-up;
  - agent credit is removed from every session Foundry starts, with no switch.
- **Review.** An Opus review against the code then corrected the gating, the placement paths, the effort paths and the config state.
- **Fit with PR #1846.** A cross-spec review the same evening was settled with the session that wrote [one-director.md](one-director.md) and [director-thread.md](director-thread.md). The result is in "Fits with", SC4, SC5, SC8, SC9 and SC13.

Ten changes are in. The ideas left out are listed under "Considered and left out", each with its reason.

## Why

P3 put every control on one page. It did not make the controls explain themselves.

- **Three model pickers, and none says which applies.**
  - Settings → Factory's model and effort start every factory session.
  - Settings → AI accounts' "Defaults for new sessions" only fill the browser's starting values for the Composer and New session. The daemon never reads them to start anything.
  - The Composer sends a model and no effort. A schedule has a model and no effort, so a fired task runs at Claude Code's own effort.
- **Factory model and effort are free text** (`factoryFields.ts`, kind `word`). The daemon checks only that each is one word (`one_word` in `api/factory.rs`), so `hihg` saves and the next run fails. Effort is checked against a list only on the account defaults route (`EFFORTS` in `api/accounts.rs`).
- **No field shows its default.** Runs at once 3, gates at once 2, feedback interval 600 and answers per issue 1 appear nowhere on screen. There is no way back to a default except remembering it.
- **A project's limits are hard to read.**
  - Settings → Projects shows the `.dw/config.yml` text.
  - A `limits` key the file leaves out takes a default that is shown nowhere.
  - Nothing checks a file before it merges. A file a pull request breaks shows only when the project idles.
- **Pausing a machine is a trick.**
  - You set Max sessions to 0, which still lets gates through.
  - You set Max load per core to 0.001 to stop gates too.
  - You note the old values first, because Foundry forgets them (`docs/guide/settings.md`, "Pause a machine").
- **Some saves are refused only after Save.** A field the acting coordinator is too old for is refused by `uncarried` (`coordinator.rs`), although the events state already carries each peer's protocol.
- **The Director offers mode buttons with one choice.** "Run needs info" and "Stuck on a fault that is not the run's" each offer only Off (`NEEDS_INFO_OFFERED`, `STUCK_RETRY_OFFERED`), because the settings route still refuses Draft and Send (`api/director_settings.rs`).
- **Agent credit depends on how a session started.** Factory sessions start with `attribution` emptied (`factory_settings_around`), so their commits carry no co-author trailer. Manual and scheduled sessions keep Claude Code's default, so theirs do.
- **The jump palette finds only some settings.** It finds Factory fields, machine limits, Vims, notifications and the theme (`settingSpots.ts`). The Director and AI accounts are not in it.

## Goal

A person can tell, from the page they are on, which model and effort a session will start with and why. Every Director and Council field with a default shows it and can go back to it. A paused machine takes no new work of any kind and keeps its limits. A control this fleet cannot change is disabled, with its reason, before it is touched. No session Foundry starts credits the agent.

Done when every acceptance criterion below holds and `foundryd factory check` refuses a `.dw/config.yml` that the factory would refuse to load.

## Scope

In:

1. One model picker and one effort picker, wherever a model or effort is chosen. The daemon refuses an unknown effort.
2. Copy that says which model applies where. Schedules and the Composer gain effort.
3. An "In effect" block on each project: the model and effort its runs start with, every `limits` key with its value and whether it is the default, and whether the config loads.
4. `foundryd factory check [<path>]`.
5. A default on every Director and Council field that has one, with "Use default".
6. A machine pause of its own, which stops gates too and keeps the limits.
7. Controls disabled before Save when the acting coordinator is too old for their field.
8. Director modes shown as text while Off is their only choice.
9. No agent credit on any session Foundry starts.
10. Jump palette entries for the Director, the AI accounts defaults and each machine's pause.

Out: see "Considered and left out".

## Decisions

| # | Topic | Decision |
|---|-------|----------|
| SC1 | Lists | `EFFORTS` moves from `api/accounts.rs` to `foundry_proto::settings`, beside a new `KNOWN_MODELS` (the aliases `opus`, `sonnet`, `haiku` and `fable`, then the full ids of the two newest versions of each) and `is_effort(&str) -> bool`. Both lists reach the web through `web/src/generated/limits.ts`. `accounts.ts` imports them and drops its own `MODELS` and `EFFORTS` |
| SC2 | Model picker | `ModelPicker` moves out of `NewSession.tsx` into its own file and is used everywhere a model is chosen: Factory, AI accounts, Settings → Council, New session, the Composer, and New task and Edit in Schedules. It offers the `KNOWN_MODELS`, the aliases first, each row as the exact value it stores, and its existing "Custom model…" choice for an id Foundry does not list. An alias follows the newest version; an id stays on that version. A Codex picker lists only what the machine reports. When a version ships, one edit to `KNOWN_MODELS` and a regeneration of `limits.ts` update every picker. A stored value outside the list opens as Custom with the value filled in. The daemon keeps `one_word` for models and adds no catalogue, because Claude Code accepts ids Foundry cannot know |
| SC3 | Effort picker | `EffortPicker`, a select of `EFFORTS`, in the same places, except that Settings → Factory shows one segment per effort ([P3-settings.md](P3-settings.md)). A route that takes an effort refuses one outside the list **only when the effort is being changed**. This covers factory settings, a schedule's create and change, a session start, and the account defaults. A stored legacy value never blocks saving other fields. The Factory route refuses with `422`, naming the field. The account defaults route keeps its `400` and its test. A stored effort outside the list shows as its own option, marked "not a known effort", until it is changed |
| SC4 | Which model applies | Two sources, unchanged. A factory session uses Settings → Factory, unless its project sets its own model or effort (below). A manual session or a schedule starts with the AI accounts defaults, which the person can change in the form. Director sessions, its rulings among them, start on `ARBITER_MODEL` (`fable`) at Settings → Factory's effort, so the Director always uses `fable`, at this effort. Only build, round, review and CI sessions, and a council seat with no model of its own in Settings → Council ([council.md](council.md), CN1), take Factory's model, and of those a project's own model replaces it for all but the council seats. A build set to Codex is the exception: it takes the Codex model and effort set under Build agent ([agent-providers.md](agent-providers.md), AP5), while review and CI sessions keep Factory's or the project's own. A seat with no effort of its own takes Factory's effort: the two fall back separately. A project can set its own model and effort for its runs' sessions, and the Director's rulings and drafted answers for it take that effort ([P2-factory.md](P2-factory.md)) |
| SC5 | Copy for SC4 | Settings → Factory, under Model: "The model a run's session starts with." While builds run on Codex it reads: "Review and gate sessions start with this model. Builds run on Codex, with the model and effort set for it." The line under the heading Build agent ends "The Director always uses fable." AI accounts' heading "Defaults for new sessions" becomes "Manual sessions and schedules start with". Settings → Council shows a seat with no model of its own as using Settings → Factory's model, and a seat with no effort of its own as using its effort (SC9; [council.md](council.md), CN1). |
| SC6 | Effort on schedules and the Composer | <ul><li>`Schedule` gains `effort: Option<String>`.</li><li>`Want` (`placement.rs`) and `start_on` (`placements.rs`) gain `effort`, so a schedule's task and the Composer's "Any machine" start carry it to `--effort`.</li><li>The schedule change route (`POST /api/schedules/{id}/change`) takes an optional `effort`. Absent keeps the stored value and `""` clears it.</li><li>The Composer sends `effort` on every path: a named machine with `start_choices`, as New session does, any machine, and repeating.</li><li>A schedule or start with no effort runs as today, with no `--effort`</li></ul> |
| SC7 | "In effect" | <ul><li>**Where:** an open project in Settings → Projects shows one block above the config editor.</li><li>**Model and effort:** two lines. "Factory" shows the model and effort the project's runs start with, each marked `fleet` or `project`, or the fleet's Codex model and effort while builds are set to Codex ([agent-providers.md](agent-providers.md), AP5). "Director" shows `fable` at the project's effort, its own or the fleet's, since arbiter and Director sessions always use `ARBITER_MODEL` (SC4). Both link to Settings → Factory.</li><li>**Limits:** each `limits` key the loader reads, in loader order, with its value and `default` when the file leaves it out. `gate_retries` is required and so never reads `default`.</li><li>**State:** "Loads" when `FactoryConfig.errors` is empty, else those errors. `FactoryConfig` is the parse of the default branch's tip. `FactoryStatus.idle` is not used, because it also carries reasons that have nothing to do with the config</li></ul> |
| SC8 | The check command | <ul><li>`foundryd factory check [<path>]`, defaulting to `.dw/config.yml`, runs the factory's loader on the file's text. It prints each `ConfigError` as its `Display` already renders it (`<file>: <field>: <message>`), with fields such as `factory.limits.stuck_rounds`.</li><li>A missing or unreadable file prints `<path>: cannot be read` and exits 1. Otherwise it exits 0 when the file loads and 1 when it does not.</li><li>An ignored key, such as `factory.owner`, prints `note: <field>: <note>`. A note never changes the exit code.</li><li>It cannot check rules that compare the file with the fleet's settings, such as a project's logins against its `instructors`, and its help says so.</li><li>It reads no network and no secret</li></ul> |
| SC9 | Defaults | <ul><li>Settings → Factory shows no default and no "Use default": its values are the defaults that Settings → Projects shows and a project can override ([project-defaults.md](project-defaults.md)).</li><li>Each Director and Council field with a default shows `Default: <value>` at the end of its help.</li><li>When a field differs from its default, a "Use default" button beside it puts the default in the review bar, as any edit would.</li><li>The defaults reach the web through `generated/limits.ts`, built from `FactorySettings::default()` and `DirectorSettings::default()`, so they cannot drift. The Council defaults are not there: they are Settings → Factory's current model and effort. `web_limits.rs` already writes strings through `serde_json`, and its fixed `u64` array becomes a list of named JSON values.</li><li>"Use default" belongs to fields saved through the review bar. Pause Director and the machine pause save at once and have none.</li><li>A Director mode with mode buttons shows `Default: Off` and "Use default". A mode shown as text under SC13 shows neither until it is offered.</li><li>A machine limit's default is the fleet's limit. It has "Use default" on its row, and "Reset to fleet defaults" clears all three ([P3-settings.md](P3-settings.md)).</li><li>No page gets a "restore everything" button</li></ul> |
| SC10 | Machine pause | <ul><li>A machine's shared settings gain a pause, separate from its limits. A paused machine gets no new factory run, no task Foundry chooses a machine for, and no gate, review or Director session, and no council seat ([council.md](council.md), CN6, Slots).</li><li>A task started on it by name still starts, and work already on it carries on. Its limits are untouched.</li><li>A pause is a wait, never a failure. When every machine that could take a gate, a review, a council seat, a ruling or a Director session is paused or busy, and at least one is paused, the work waits as it does for a busy fleet. It records no failure, spends no gate retry or ruling, and leaves no draft for a person. Its reason reads "every machine that can take it is paused". It goes ahead on the first pass a machine can take it. Today such a refusal is not busy, so a ruling would end `could_not_rule(NoMachine)` (`runs/ruling.rs`), a gate `could_not_run` (`runs/gating.rs`, `gating/ci.rs`), and a Director draft `LeftForPerson` (`runs/directing.rs`). A council seat waits the same way, and `runs/gating/reviewing.rs` is one of the callers that wait on a pause.</li><li>A pause never sends work to Vims. Overflow is about load, not pause (Tom, 2026-12-20): when no machine can take a claim, whether its machines are busy, paused or both, the claim overflows to Vims if the project has Overflow to Vims on and Vims has room, as `pass.rs` does for any refusal today. Only when it cannot overflow does a claim wait, with the pause reason when a pause is among the refusals.</li><li>`max_sessions: 0` keeps its meaning and counts as paused for these waits</li></ul> |
| SC11 | Pause control | <ul><li>A switch at the top of the machine's page, **Take new work**, beside the machine's name. On means the machine takes work and reads "Taking work". Off means it is paused and reads an amber "Paused". It reflects only the pause.</li><li>A machine whose Max sessions is 0 shows "Paused at 0: no new runs, review rounds or rulings start here. Gates still come, unless you turn off Take new work." on its Max sessions row instead.</li><li>The switch saves the moment it changes, like **Run the Director**, because a pause is wanted now. This amends P3's Saving rule (see "Changes to other documents").</li><li>The machines board and the machine's row in Settings → Machines read `Paused` for a paused machine. The nav names no machine: its Machines entry has a badge for the machines offline, paused and with an update ready, in that order</li></ul> |
| SC12 | Refused before Save | <ul><li>The web keeps `protocols` from `UiMessage::State` in its fleet state. It reads the serving machine's own protocol from the top-level `protocol`, since `protocols` lists only peers.</li><li>A pure function `settingAccess(field, acting, protocols, protocol)` covers each field whose edit is gated by a family or a field alone. When the acting coordinator is too old, the control is disabled and its row reads the daemon's own sentence (`coordinator.rs`): "<noun> can be edited once the acting coordinator speaks protocol N". The acting coordinator is the machine the Machines page marks `coordinator`.</li><li>Gates that depend on the value sent stay refusals at Save, as today. These are `POOL_SINCE` (only when the pool changes), `RELAY_TURNS_SINCE` (only when relay turns on), the project's Director login (`changes_director` and `held_back_for_director` in `coordinator/edit_rules.rs`, only when the login changes), and the schedule-change and re-add gates.</li><li>The Director and Council settings pages are different: each is a family gate (`DIRECTOR_SETTINGS_SINCE`, `COUNCIL_SETTINGS_SINCE`), so `settingAccess` disables its controls up front. The two Director checks are separate, and neither stands in for the other.</li><li>The `*_SINCE` constants the function needs reach the web through `generated/limits.ts`. The daemon's refusal stays the last word</li></ul> |
| SC13 | Director modes | <ul><li>A mode whose offered list is only Off shows as text: "Off · not offered yet". A mode whose stored value is not Off keeps its mode buttons, so it can be set back.</li><li>The offered lists follow `api/director_settings.rs`: when that route stops refusing a mode, the build that changes it also adds the mode to the list, and the buttons return</li></ul> |
| SC14 | Agent credit | Every session Foundry starts carries `"attribution": {"commit": "", "pr": "", "sessionUrl": false}`, whether manual, scheduled or factory. The block moves from `factory_settings_around` into `settings_around`, so it is written once. No setting |
| SC15 | Search | <ul><li>`settingsToFind` adds the Director's pause, modes and answers per issue; AI accounts' default model and effort; and each machine's pause. For each council seat ([council.md](council.md), CN1) it adds an agent entry, and the model and effort entries of the agent the seat is on, each with "Council" as where it is. With one seat per lens the agent entries are "Correctness agent", "Shipping risk agent" and "Intent agent", at `#correctness_agent`, `#shipping_risk_agent` and `#intent_agent`. The model and effort entries of seats on Claude are "Correctness model", "Correctness effort", "Shipping risk model", "Shipping risk effort", "Intent model" and "Intent effort". They land at `#correctness_model`, `#correctness_effort`, `#shipping_risk_model`, `#shipping_risk_effort`, `#intent_model` and `#intent_effort`. A seat on another agent has that agent's entries in place of those two, such as "Correctness Codex model" at `#correctness_codex_model` and "Correctness Codex effort" at `#correctness_codex_effort`, or `#correctness_grok_model` and `#correctness_grok_effort` on Grok. With any other list each entry has its seat's label, such as "Correctness 2 model", and `seats_<n>` in place of the lens where it lands, such as `#seats_<n>_agent`, `#seats_<n>_model` or `#seats_<n>_codex_model`, where `<n>` is the seat's place in the list, counted from 0.</li><li>Each entry lands as P3's entries do, at `#<field>`</li></ul> |
| SC16 | Wire and gating | <ul><li>Each new field is `#[serde(default)]`, skipped when empty, and optional in TypeScript.</li><li>**Machine pause:** `SettingKey::Paused(MachineId)` sits in a new `Family` whose `since` is `MACHINE_PAUSE_SINCE`. It has the family's `for_protocol`, `clear_family`, `keep_family` and `seen_mut` arms (`settings.rs`, `merge.rs`), so an older coordinator refuses the edit and an older peer's copy does not wipe it.</li><li>**Council seats:** `SettingKey::Council` sits in a new `Family` whose `since` is `COUNCIL_SETTINGS_SINCE`. It has the family's `for_protocol`, `clear_family`, `keep_family` and `seen_mut` arms, and is saved whole by `POST /api/council/settings` ([council.md](council.md), CN1).</li><li>**Schedule effort:** it lives inside the existing schedule family, so it follows the pattern `pool` and `director` already use. `changes_schedule_effort` and `held_back_for_schedule_effort` in `edit_rules.rs` refuse a change below `SCHEDULE_EFFORT_SINCE`. `keep_schedule_effort` keeps the stored value when an older sender's schedule edit omits it, and `keep_schedule_efforts` in `merge.rs` does the same for an older peer's copy.</li><li>Each constant is added by its issue as `PROTOCOL + 1`, and raises `PROTOCOL`</li></ul> |

## Pages

- **Factory**
  - Model uses the model picker (SC2), and Effort is one segment per effort (SC3).
  - No field shows a default or "Use default" (SC9).
  - SC5's line sits under Model.
- **Director**
  - Answers per issue shows `Default: 1`.
  - The modes follow SC13.
- **Council** ([council.md](council.md), CN1)
  - The intro reads "Members vote independently on each question sent to Council. The decision goes back to whoever asked." ([council-decisions.md](council-decisions.md)). On a phone the page has no intro.
  - Under **Review seats** the page reads "Read-only sessions review each pull request on their own, one per seat, and must all agree. A seat with no model or effort of its own uses Settings → Factory's."
  - A list of seats of any length, each with a lens, the model and effort pickers (SC2, SC3) and **Remove seat**, then **Add seat** ([council.md](council.md), CN1). The help of a seat's lens: Correctness "Does the change work, and is it tested?", Shipping risk "What breaks if it is wrong, and how hard is it to undo?", Intent "Does the change do what the issue asked, and nothing else?".
  - A seat with nothing set shows "Factory's (<model>)" and "Factory's (<effort>)". The help under its pickers reads "The model this seat reviews with." and "The effort this seat reviews at.", and ends "Default: Factory's model, <model>" and "Default: Factory's effort, <effort>" (SC9). "Use default" clears the seat's own value.
  - Below `COUNCIL_SETTINGS_SINCE` the controls are disabled (SC12).
  - The nav summary counts the voting members, such as "2 voting members". With no members it gives each seat's model in list order, joined by " · ", with "Factory's" for an unset seat, and reads "Factory's model" when none is set.
  - The page says "One vendor: these seats can share blind spots." It says so when two or more seats are all on one agent.
- **Projects:** the "In effect" block in an open project.
- **Schedules**
  - New task and Edit gain the effort picker.
  - The list shows a schedule's effort beside its model.
- **Machine page:** the pause switch at the top, before Update.
- **AI accounts:** the pickers, and the heading from SC5.
- **New session and the Composer:** the shared pickers. The Composer gains effort.

## Backend

### Effort

`is_effort` is called on change by `api/factory.rs`, `api/schedules.rs`, the session start in `api/actions.rs`, and `api/accounts.rs`. "On change" means:

- the value differs from the stored one;
- for a session start, any effort sent.

Each refusal is a fixed sentence that names the allowed values and the field.

### In effect

- `config::Limits` records which keys the file set, for example as a set of present keys. The loader fills it.
- `FactoryConfig`, the answer of `GET /api/projects/{id}/factory-config`, gains `limits: Vec<ConfigLimit>`, with `ConfigLimit { key: String, value: u64, default: bool }`. The list is in loader order and is empty when `errors` is not.
- The route is a read, so it needs no new constant.
- An older daemon's answer has no `limits`. The block then shows the model, the effort and the state.

### Machine pause

- `SharedSettings` gains `paused: BTreeSet<MachineId>`, changed by `Edit::SetPaused { machine, paused }`.
- The route is `POST /api/machines/{id}/pause` with `{ "paused": bool }`, answering `204`. It goes through the acting coordinator, as every shared-settings edit does.
- **Factory placement:** `pick` and `place_check` (`factory/placing.rs`) and `could_take` treat a paused machine as unavailable for every `Need`.
- **Task placement:** `Queue::pick`, `place` and `passed_over` (`placement.rs`) do the same, with a new `Why::Paused`, and `preview`'s `Room` shows it.
- **Overflow:** a paused machine has no room for a claim, like a full one. The claim path's refusal overflows to Vims whatever the mix of busy and paused machines, when the project has Overflow to Vims on and Vims has room.
- **Waits:** `Refused` (`factory/placing.rs`) gains `paused: bool`. It is true when every refusal is a paused machine or a busy one, and at least one is paused, with `max_sessions: 0` counting as paused. The callers that wait on `busy` wait on `busy || paused`, with the pause reason: `runs/gating.rs` (gate and gate session), `gating/ci.rs`, `runs/ruling.rs` and `runs/directing.rs`. The claim path overflows on any refusal, as above, and waits with the pause reason only when it cannot overflow.
- Removing a machine from the fleet also clears its pause.

### The check command

`foundryd factory check` sits beside `factory export` in `main.rs` and calls the same loader as the factory pass. There is no second parser.

### Credit

`settings_around` adds the `attribution` block, and `factory_settings_around` stops adding it. Every manual, scheduled and factory start goes through `settings_around`.

## Considered and left out

| Idea | From | Why it is out |
|------|------|---------------|
| A model and effort per project | T3's project-scoped settings | Left out of this spec (council, 2026-12-19), and added since: [ADR 0183](../adr/0183-a-project-can-set-its-own-model-and-effort.md) |
| A switch for agent credit | Cloudroom's "Remove AI co-authors" | One behaviour for every session is simpler than a switch, and matches the rule factory sessions already follow. If someone running Foundry wants credit, a switch that defaults to off is the fallback. (Council, 2026-12-19, unanimous) |
| A destructive-command guard | Cloudroom's Command Guard | <ul><li>A pattern list is not a boundary, and a setting for one would read as safety it does not give.</li><li>Factory sessions deny any permission prompt that still appears (the `PermissionRequest` hook), and force pushes are left to GitHub rulesets ([unattended-work.md](unattended-work.md), B6).</li><li>The real gap stays open: factory sessions run with skip-permissions on fleet machines that include a personal Mac. So a session-permissions spec is filed as a tracked issue with this spec, not left out quietly. (Council, 2026-12-19, unanimous)</li></ul> |
| A fallback model, or a switch of account, when the pool is spent | T3, Cloudroom | <ul><li>[ai-accounts.md](ai-accounts.md) decided that no rule picks a second account because the first hit its limit.</li><li>Another model on the same subscription draws on the same pool.</li><li>`defer_bulk` ([pool-pressure.md](pool-pressure.md)) is the lever that exists.</li></ul> |
| A Labs page and feature flags | T3, Cloudroom | Left out of this spec, which had no experimental features to hold (SC13 fixes the one control that looked like one), and added since: the Labs page, in [P3-settings.md](P3-settings.md), Labs |
| Knobs for the workspace tidy and disk thresholds | T3, Cloudroom | <ul><li>The tidy's fixed times (`workspaces/tidy.rs`) have caused no trouble on record.</li><li>`min_free_disk` already keeps placement off a full disk</li></ul> |
| Schedule precondition scripts, webhook triggers, `foundryd settings get/set`, and a notification channel that follows the person | T3, Cloudroom | <ul><li>Schedules already have Edit and Run now.</li><li>GitHub labels already start factory work.</li><li>The HTTP routes already serve scripts.</li><li>[unattended-work.md](unattended-work.md) (draft) owns the server-side webhook and digest.</li><li>Only effort (SC6) and validation (SC8) close real gaps</li></ul> |

## Testing

Tests first, per `AGENTS.md`.

**Rust tests**

- *Effort:*
  - Every route in "Effort" refuses `hihg` when it is the change and accepts each of `EFFORTS`.
  - A Factory save that changes only Runs at once succeeds over a stored legacy effort.
  - The account defaults route still answers `400`.
- *Schedule effort:*
  - A fired schedule and a Composer "Any machine" start with an effort launch with `--effort <value>`. Without one, they launch with none.
  - A coordinator below `SCHEDULE_EFFORT_SINCE` refuses an effort change.
  - An older sender's schedule edit that omits `effort` keeps the stored value, and so does an older peer's copy.
- *Wire:* `Schedule`, `SharedSettings` and `FactoryConfig` written before this change parse, and new ones parse on a peer one protocol older.
- *Pause:*
  - A paused machine gets no factory run, no chosen-machine task (`Why::Paused`), no gate, no review and no Director session.
  - A task started on it by name starts.
  - With every machine paused or busy and Overflow to Vims on, a claim goes to Vims when Vims has room.
  - Pausing and unpausing leaves `limits` unchanged.
  - `max_sessions: 0` with no pause still refuses runs, as today.
  - With every machine paused: a gate request waits with the pause reason, a ruling waits without `could_not_rule`, and a Director draft stays waiting, not `LeftForPerson`. None spends a gate retry or a ruling. Each goes ahead on the first pass after one machine is unpaused.
  - With every machine paused and Overflow to Vims off, or Vims full, a claim waits with the pause reason.
  - Pause Director against the machine pause, shared with [director-thread.md](director-thread.md):
    - Pause Director alone lets a person's message get a reply.
    - A machine pause alone keeps new work off that machine.
    - With both on, a reply starts only on another eligible machine.
    - With every eligible machine paused as well, the message waits and its entry says no machine is taking work.
  - A coordinator below `MACHINE_PAUSE_SINCE` refuses the edit, and an older peer's copy does not clear the pause.
- *Check command:*
  - Foundry's own `.dw/config.yml` exits 0.
  - A file with `stuck_rounds: -1` exits 1 and prints `factory.limits.stuck_rounds`.
  - A missing path exits 1 with `cannot be read`.
- *In effect:*
  - The answer lists every `limits` key in loader order, with `default: true` exactly for the keys the file leaves out.
  - The list is empty when the file does not load.
- *Credit:* a manual, a scheduled and a factory start each carry the `attribution` block once.

**Web unit tests**

- `settingAccess` for each family- or field-gated field: coordinator new enough, too old, the serving machine acting, and no coordinator online.
- `ModelPicker` and `EffortPicker`:
  - A known value selects itself.
  - An unknown model opens as Custom.
  - An unknown effort shows "not a known effort".
- "Use default" appears only when the value differs, and adds exactly one review-bar change.
- `settingsToFind` holds every entry SC15 lists.

**Web component tests**

- Factory, Director, Projects, Schedules, AI accounts, New session, the Composer and the machine page each render the new controls, and send what "Backend" names.
- The Director shows text for an Off-only mode and mode buttons for a stored Draft.
- A disabled control shows its reason and sends nothing.
- The machine page shows the switch and the "Paused at 0" note on the Max sessions row independently.

**Playwright journey:**

1. Open a project and read "In effect".
2. Pause a machine.
3. See its card read Paused and its limits unchanged.
4. Unpause it.

## Issues

| # | Issue | Depends on |
|---|-------|------------|
| 1 | `EFFORTS`, `KNOWN_MODELS` and `is_effort` in proto (SC1). `ModelPicker` moved to its own file, and `EffortPicker`, on Factory, AI accounts and New session (SC2, SC3). Effort validation on change. The SC5 copy | none |
| 2 | `web_limits.rs` as named JSON values, and the defaults, with `Default:` and "Use default" on Director (SC9) | 1 |
| 3 | `protocols` in the web fleet state, `settingAccess`, and the `*_SINCE` constants in `generated/limits.ts` (SC12) | 2 |
| 4 | Director modes as text (SC13) | none |
| 5 | Machine pause: the family, the edit, the route, both placement paths, overflow, the switch, the board and chip marks (SC10, SC11, `MACHINE_PAUSE_SINCE`). The guide's pause section | 3 |
| 6 | "In effect": the loader's present keys, `ConfigLimit`, and the block (SC7) | none |
| 7 | `foundryd factory check` (SC8) | 6 |
| 8 | Effort on schedules and the Composer: `Schedule.effort`, `Want.effort`, `start_on`, the guards, and the forms (SC6, `SCHEDULE_EFFORT_SINCE`) | 1, 5 |
| 9 | `attribution` on every session (SC14) | none |
| 10 | The jump palette entries (SC15) | 5 |

- Issues 1, 4, 6 and 9 can start together.
- Issues 1, 2 and 3 all edit `web_limits.rs`, so they run in that order.
- Only issues 5 and 8 raise `PROTOCOL`, in that order. Issue 8 waits for 5, so the two never both claim `PROTOCOL + 1`.
- Issue 6 changes `config.rs` before issue 7 calls it.

Filed with this spec, outside the table: a tracked issue for a session-permissions spec (see "Considered and left out").

## Fits with

[one-director.md](one-director.md) (approved) and [director-thread.md](director-thread.md) (draft), both from PR #1846, touch the same pages. Whichever spec lands second takes these, as settled between the two specs' sessions on 2026-12-19.

**A third Director kind.**
- `disputed_finding` (Off or Rule, default Off) is a word in `DirectorSettings`.
- It shows `Default: Off` and "Use default" (SC9), and gets an SC15 entry.
- Its offered list is Off and Rule, so SC13 keeps its mode buttons.

**Words.**
- Person-facing text that says "arbiter" says Director: SC4, SC5, SC10, acceptance criterion 5, and Testing → Pause. SC4 and SC5 then read "The Director always uses `fable`, at this effort".
- All four Director sessions, the drafts, the rulings, the standing conversation and the hand-off, start on `ARBITER_MODEL` at Settings → Factory's effort, except that a ruling and a drafted answer for a project with its own effort use that effort (SC4). The conversation and the hand-off always keep the fleet's.
- The constant `ARBITER_MODEL` keeps its name.

**The ignored key.**
- `factory.arbiter` is read and ignored, whatever its value, and is never a config error. `Checker::arbiter`'s refusal goes.
- One Director adds `arbiter_set: bool` to `ProjectConfig`, carried on `FactoryConfig` as `#[serde(default, skip_serializing_if = "is_false")]`. It is true for any value present.
- Whichever spec lands second shows the note "`factory.arbiter` is ignored. Turn rulings on in Settings → Director." If One Director lands first, it shows in `FactoryConfigBlock`. If this spec lands first, it shows in SC7's block.
- SC8 prints it as `note: factory.arbiter: <note>` and exits 0.
- `factory.owner`'s note stays where it shows today (`FactoryStatus.owner_ignored`).

**Wire for the Director's words.**
- `disputed_finding`, `Compact at` and `Days kept` use `DirectorSettings`' existing `unread` and `fields` path under `DIRECTOR_SETTINGS_SINCE`. There is no new `*_SINCE`, no `PROTOCOL` bump, and none of SC16's `keep_*` guards.
- SC12 already covers them through the Director family's gate, with no new entries.
- Each issue that adds one adds a test beside the `DirectorSettings` tests in `crates/foundry-proto/src/settings.rs`, showing the word survives an older machine re-saving the Director's settings.
- The thread's records and routes keep the thread spec's own `*_SINCE`.

**The thread's settings.**

| Setting | Unit | Default | Minimum |
|---|---|---|---|
| `Compact at` | whole tokens | 150000 | 50000 |
| `Days kept` | whole days | 7 | 1 |

- Each gets a shown default, "Use default" and an SC15 entry. Their maximums are still to be written in the thread spec.
- `Keep` is fixed at 20 messages and replies, and is not a setting.

**Pause and the thread's sessions.**
- Neither the standing conversation session nor the hand-off session runs on a paused machine (SC10).
- If every eligible machine is paused, a person's message waits, and its entry says no machine is taking work. Rulings, drafts and the hand-off wait under SC10's rule, and none of them fails because of a pause.
- Both specs carry the shared acceptance test for Pause Director against the machine pause (acceptance criterion 9).

**Shared files.** These issues are chained with blocked-by links, not built side by side. Within each file, the spec that is cut second takes the later slots.

| File | Issues in this spec | One Director cut items |
|---|---|---|
| `web/src/SettingsProjects.tsx` | 6 | 2, 3 and 4 |
| `crates/foundryd/src/factory/config.rs` | 6 | 2 and 3 |
| `web/src/SettingsDirector.tsx` | 2, 3, 4 and 10 | 2 |

## Changes to other documents

- `docs/guide/settings.md`:
  - "Pause a machine" becomes the switch, and the 0.001 step goes.
  - The Factory and AI accounts sections say which model applies where (SC5).
  - Projects gains "In effect".
  - A line notes that no session Foundry starts credits the agent.
  - The category list gains AI accounts, which it lacks today.
- `docs/install.md`: `foundryd factory check` beside `factory export`.
- `docs/specs/P3-settings.md`:
  - "Saving" gains the machine pause beside Pause Director as a shared setting that saves at once.
  - Under Out, "Search across settings" gains "beyond the jump palette's entries (`settings-clarity.md`, SC15)".
- `docs/specs/README.md`: a row for this spec.
- `docs/feature-map/settings-*.md`: the areas each issue changes, updated by that issue as `AGENTS.md` says.

## Acceptance criteria

1. The Factory, AI accounts, New session, Composer and Schedules forms say or show which model and effort a session will start with.
2. Each open project shows every `limits` value, with `default` marked, and whether its config loads.
3. No route accepts a changed effort outside `EFFORTS`, and a legacy stored effort blocks no other save.
4. Every Director and Council field with a default that saves through the review bar shows it, and "Use default" restores it there. Pause Director, the machine pause, and Director modes shown as text under SC13 have neither.
5. A paused machine receives no run, chosen-machine task, gate, review or Director session, and has the same limits after unpausing. A claim no machine can take, whether its machines are busy or paused, overflows to Vims when the project has Overflow to Vims on and Vims has room. With every eligible machine paused, a gate, ruling or Director draft waits with the pause reason, and records no failure.
6. A control whose family or field the acting coordinator is too old for is disabled, with its reason, before it is edited.
7. A commit made in any session Foundry starts carries no co-author trailer.
8. `foundryd factory check` exits 1 on every file the factory's loader refuses, and 0 on foundry's own.
9. Pause Director and the machine pause stay distinct. Pause Director stops the Director's work but still lets it answer a person. A machine pause stops new work landing on that machine. With both on, only replies to a person start, and only on another machine that is not paused.

## Risks

- **Custom models let a bad id through.** That is today's behaviour, kept on purpose: Foundry cannot list every id Claude Code accepts. The list makes the common case safe.
- **Manual sessions lose the co-author trailer.** People used to it will notice. The guide says so, and a switch is the fallback if anyone asks.
- **A paused coordinator still coordinates.** A pause stops new work landing on the machine. It does not hand the lease away, since the coordinator order already does that.
- **Value-dependent refusals still happen at Save.** SC12 disables only what a field alone decides. The rest keeps today's refusal beside the field.
- **The disabled-control sentence can be wrong for a moment.** That happens if the coordinator changes between the events state and a click. The daemon's refusal stays the last word, so nothing wrong is saved.
