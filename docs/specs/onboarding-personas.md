# Onboarding personas

Product: Foundry, a dark software factory that also runs manual sessions.

Status: approved by Tom 2026-12-20, version 3; version 4 is proposed. See [docs/specs/README.md](README.md) for build status. Written from two read-only audits of the code (provider coupling, onboarding journey and test infrastructure) and an alignment pass over every spec and open issue on `main` at `105b74a11`. Version 2 is a second alignment pass at `c111d8841`, beside [council.md](council.md): review comes from the council, CLIProxyAPI and Vims leave the public journeys, and OP10 is settled by scoped-session-credentials SK7. Version 3 folds in what filing its Phase 0 and 1 issues (#1928 to #1938) settled. Version 4 changes only the install command OP2 quotes (#2074) and waits for Tom's approval. Not reviewed by the council.

Version 3 changes:

- OP2 also covers the placement reason a new machine meets first, and quotes the new wording of all three reasons.
- OP3 also names the web's SSH placeholders, which no issue covers yet.
- OP5 takes `--login` and `--gate`; OP6 and OP-T6 say what the hand-run contract pins; OP7 keeps a URL with no key at `Pool::Unknown` and removes the fresh app's gateway alert.
- OP-T1 waits for OP-T2; OP-T2's pointer to the auth stubs is corrected and it no longer waits for #1904 or #1908; OP-T4 adds one three-daemon run, no new harness.
- Tom's runbook stays outside this public repo.
- Each Phase 0 and 1 item names its issue.

Version 4 changes (proposed, waiting for Tom's approval):

- OP2's install command joins the clone to the install with `;` instead of `&&`, so it still installs `factory-build` on a machine where `~/rawphp-skills` already exists (#2074). It is two characters shorter, so MS8's bare reason stays under the 300-character cap on a run's reason.

## Why

A person who has heard of Foundry has one AI credential, not the fleet Tom runs. Today only the two Claude personas below (PA and PB) can use Foundry, and even they cannot reach a first factory pull request from public material alone.

The goal: each persona installs Foundry, signs in, adds a project, runs a manual session and a factory job, and uses scheduled tasks and the Director, with every step telling them what to do next. Each persona has tests that prove it, and the tests run without spending model calls except for the hand-run contract and Tier B runs.

## Personas

| ID | Persona | Has | Agent CLI Foundry runs |
|----|---------|-----|------------------------|
| PA | Claude subscription | Claude Pro or Max | Claude Code, `claude auth login` |
| PB | Claude API | Anthropic Console account | Claude Code, Console login through `claude auth login` |
| PC | Open-source model key | An API key from a provider with an Anthropic-compatible endpoint, or their own proxy | Claude Code, the endpoint set as the machine's gateway |
| PD | ChatGPT | A ChatGPT plan, optionally an OpenAI API key | Codex CLI |
| PE | Gemini | A Google account, optionally a Gemini API key | Antigravity (`agy`). Gemini CLI is not supported ([agent-providers.md](agent-providers.md), decided by Tom on 2026-12-27) |

## Where each persona stands today

The table and the list under it are the audit this spec was written from, before phase 3, except where a cell says what holds after phase 3, and PE's interactive session, which says what holds after phase 4. Since then a person can add a Codex account, an API key or an endpoint under **Settings → AI accounts** and run a manual session on it, with its state tracked. [agent-providers.md](agent-providers.md) says what phase 3 changes, and its build status is in [README.md](README.md). Phase 4 added a manual Antigravity session on the Google account that `agy` is signed in to on a machine ([antigravity.md](antigravity.md)).

| Capability | PA | PB | PC | PD | PE |
|------------|----|----|----|----|----|
| Interactive session | works | partial: the key only works when put in the service environment by hand | partial: gateway mode sends calls to any Anthropic-compatible URL, untested | partial: a plain shell, the person types `codex`; Foundry tracks no state | works |
| Factory build | works for Tom only: `factory-build` is not in this repo | as PA | partial | blocked | blocked |
| Review stage | blocked outside Trilogy: review-gate is the private `Trilogy-Care/tc-review-gate`. [council.md](council.md) replaces it with a review built into the binary | as PA | as PA | blocked | blocked |
| Director and arbiter | works, on `fable` | works | partial: `fable` is pinned (`crates/foundryd/src/sessions/claude.rs:351`) | blocked, and still blocked after phase 3 ([agent-providers.md](agent-providers.md#out), Out) | blocked |
| Scheduled tasks | works | works | partial | blocked, and still blocked after phase 3 ([agent-providers.md](agent-providers.md#out), Out) | blocked |

The couplings behind every "blocked":

- `Provider` is `{Claude, Unknown}` (`crates/foundry-proto/src/factory.rs:912`), and the accounts API refuses any other provider (`crates/foundryd/src/api/accounts.rs`).
- Every agent session runs `claude` (`crates/foundryd/src/daemon.rs:497`) with Claude Code's flags, and its state comes from Claude Code's hooks (`crates/foundryd/src/sessions/claude.rs:32-41`). AGENTS.md states this as an invariant.
- Sign-in runs `claude auth status --json` and needs `email` and `orgId`.
- The model catalogue is `opus`, `sonnet`, `haiku`, `fable` (`crates/foundry-proto/src/settings.rs:557`).
- The gateway sets only `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN`, and its health reads CLIProxyAPI's management API (`crates/foundryd/src/gateway.rs`).

## Onboarding choices

Each choice a new person makes leads to a different path. A journey (below) picks one value of each.

| Choice | Values | Steps it changes |
|--------|--------|------------------|
| Machines | one, several (join) | join, coordinator, placement |
| OS | macOS, Linux VPS | service install, logs, the no-root rule |
| Gateway | off, provider endpoint; CLIProxyAPI in Tom's runbook only (OP-Q4) | install, AI accounts, session environment, alerts |
| Sign-in | subscription, Console or API key | AI accounts |
| Builds | local; local with Overflow to Vims in Tom's runbook only (OP-Q4) | New task's machine choice, project Vims block |
| Review | off, `council` ([council.md](council.md), once its CN11 exit criteria are met) | gate → ready for merge |
| Director | off, on | Settings → Director |
| Surface | web, CLI | install, join and `secret set` are CLI only today |

The tracker is GitHub only. Linear is not built (`docs/specs/P2-factory.md:33`) and is out of this spec.

## Journeys

Eight public journeys cover every public value of every choice at least once, not every combination. Review reads `council` where it is on: until council.md's CN11 exit criteria are met, those journeys run with review off and add the council review afterwards (OP-Q1). A ChatGPT- or Gemini-only persona gets review once council seats can be that vendor's sessions (council.md, Out).

| ID | Persona | Machines, OS | Gateway | Builds | Review | Director | Surface | Phase |
|----|---------|--------------|---------|--------|--------|----------|---------|-------|
| J1 | PA | one Mac | off | local | off | off | web | 0 |
| J2 | PB | one Linux VPS | off | local | off | off | CLI | 0 |
| J3 | PB | Mac and Linux | off | local | `council` | on | web | 0 |
| J4 | PC | one Linux | provider endpoint | local | off | on | CLI | 2 |
| J5 | PC | two machines | provider endpoint | local | `council` | off | web | 2 |
| J6 | PD | one Mac | off | local | off | off | web | 3 |
| J7 | PD | Mac and Linux | off | local | off | off | web | 3 |
| J8 | PE | one Linux | off | local | off | off | CLI | 4 |

J6 and J7 cover manual sessions, and factory builds on a ChatGPT plan or an OpenAI API key, once step 3 of [agent-providers.md](agent-providers.md) has landed (OP-Q2). J7 runs with the Director off, because the Director stays on Claude ([agent-providers.md](agent-providers.md#out), Out).

**Tom's runbook, not a public journey.** PA on a Mac and a Linux machine, the gateway on CLIProxyAPI, local builds with Overflow to Vims, review on, the Director on, web. It covers Tom's own fleet and lives outside this repo, which is public. It is not published as a journey: routing a Claude subscription through a gateway service is what Anthropic's Usage Policy prohibits ([ai-accounts.md](ai-accounts.md), A12), and Vims is not offered outside Trilogy (OP-Q4).

## What every journey proves

| ID | Check | Passes when |
|----|-------|-------------|
| C1 | Install | the documented commands, run as written on a clean account, leave a running daemon |
| C2 | Sign-in | the AI account shows Ready, or the screen says the one next step |
| C3 | Project | a repo picked from the list on the first-run screen, or given there by its address, is added as an `https://github.com/` project, and the task step opens on it |
| C4 | Manual session | a task started from the first-run screen's task step shows Working, then finishes its prompt and shows Done from its hooks |
| C5 | Factory | `foundryd factory init --login <login> --gate '<test command>'` output passes `factory check`; a `factory:ready` issue becomes a pull request with a green gate |
| C6 | Schedule; not J6 or J7, until a scheduled task can run Codex | a schedule fires on time and carries its effort (#1877) |
| C7 | Director | when on: a question gets an answer through the project's own GitHub connection, its App or its login, with no second login (OP-Q3). A ruling on a disputed review finding posts the same way unless the project names a Director login; while a named login's token is missing, a ruling that waits for it shows the `director_token_missing` card ([one-director.md](one-director.md), M6; built in #1916) |
| C8 | Pause | on one machine, a pause makes work wait with "every machine that can take it is paused", not fail (#1875) |
| C9 | No dead end | every refusal, hold or alert names the next step |

Tier B also records time to first pull request and every dead end met.

## Test tiers

### Tier A: free, in CI

- **OP-T1** (#1935). A fresh-start mode for `web/e2e/global-setup.ts` that adds no project and no gateway, with Claude Code's default login signed out, so the first-run screen and the gateway-off path are tested. It waits for OP-T2, since with no gateway the daemon runs `claude auth status` at start. The same change goes into `docs/feature-map/launch.sh` (AGENTS.md: one mirrors the other). Each test uses a clean browser context, so #1913's warm start does not leak between personas.
- **OP-T2** (#1931). The fake agent (`crates/foundry-fake-agent`) answers `auth login` and `auth status --json` from a status file in its config directory and a `login` object in its script, so sign-in can be tested. It copies the shell stubs in the tests of `crates/foundryd/src/accounts.rs`, `sessions/tests.rs` and `sessions/factory.rs`, which stay. It waits for nothing: #1904 is closed and #1908 does not touch the fake agent.
- **OP-T3** (#1936). A persona is the set of fake CLIs on `PATH` and an empty `HOME` with no `~/.claude/skills`. Tests assert what the web and alerts say at each step. A journey that reaches C5 first gets a fake skills hub holding a `factory-build` stub, since a machine with none takes no factory run ([machine-skills.md](machine-skills.md), MS3).
- **OP-T4** (#1937). The existing fleet factory test that runs claim → build → gate → pull request with the fake `gh` (`crates/foundryd/tests/fleet/factory/`) runs once per Phase 1 persona's sign-in (PA, PB), with no gateway. No new test harness and no new journey test: the change adds one three-daemon run to the existing test, since macOS is already the slowest CI job (#1905, #1906).

### Tier B: real credentials, by hand

- **OP-T5** (#1938, J1 to J3). One runbook per public journey under `docs/runbooks/onboarding/`, run on a fresh macOS user account or a fresh VPS with that persona's real credential only. A run is walked with the `onboarding-friction-loop` skill, before each release that touches install, sign-in, projects or the factory.
- **OP-T6.** Contract tests (`#[ignore]`, run by hand, owed per AGENTS.md) for: a Console login's `auth status` carries `email` and `orgId` (PB, #1932); Claude Code against a provider endpoint as gateway finishes a turn and fires its hooks, with the model taken from `FOUNDRY_CONTRACT_MODEL` (PC, #1933). If a Console login has no `email` or `orgId`, PB cannot be an identity as ai-accounts A3 defines it, and this spec comes back to Tom.

## Phases

### Phase 0: a clean Claude path

| ID | Change | Notes |
|----|--------|-------|
| OP1 (#1928) | `docs/install.md` installs `factory-build` from the public `rawphp/skills`: clone it, then run `AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh` from the clone's `factory-build/` folder, as the user the service runs as (on Linux, the service user), and keep the clone in place, since the hub links to it | Foundry keeps no copy of any skill (`machine-skills.md`, MS3) |
| OP2 (#1934) | The "no `factory-build`" reasons name the next step. One constant, `FACTORY_BUILD_INSTALL` in `crates/foundryd/src/skills/hub.rs`, holds the command: `git clone https://github.com/rawphp/skills ~/rawphp-skills; cd ~/rawphp-skills/factory-build && AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh`. MS3's stuck reason reads `this machine's skills hub has no factory-build; to install it, run this as the user foundryd runs as: <FACTORY_BUILD_INSTALL>`. MS8's reads `the skills hub did not reach the Vims workspace; if the placing machine's hub has no factory-build, run this there as the user foundryd runs as: <FACTORY_BUILD_INSTALL>`. The placement reason a new machine meets first (`crates/foundryd/src/factory/placing.rs`, today `no factory-build skill`) reads `no factory-build skill; see docs/install.md`, short because it is joined per machine | amends the quoted reasons in machine-skills MS3 and MS8; the daemon writes each reason, so there is no separate web copy; after #1908 and #1909 merge |
| OP3 (#1928) | `docs/guide/getting-started.md` uses an HTTPS example, `https://github.com/you/shop`. The web's placeholders do the same: `web/src/FirstRepo.tsx` (`git@github.com:you/repo.git`) and `web/src/SettingsProjects.tsx` | the factory refuses SSH URLs (`docs/guide/factory.md:40`). The web placeholders are not filed yet: #1928 is docs only |
| OP4 (#1928) | `docs/install.md:8` says `gh` is logged in to any account | the repo is public |
| OP5 (#1929) | `foundryd factory init --login <login> --gate <command> [--gate …] [--base <branch>]` prints a starter `.dw/config.yml` to stdout, next to `factory export` and `factory check`: the login as the only instructor, the gates in order, base `main` unless given, no provision, `gate_retries: 2`, `autonomy: pr` | CLI only: Foundry never commits to a person's repo. Its output passes `factory check` (`settings-clarity.md`, SC8). Login and gate are required, since a placeholder readies nothing or tests nothing |
| OP6 (#1932) | PB signs in through Add account's `claude auth login`, choosing the Console login, and the guide says so | no code: `read_auth_status` needs only `loggedIn`, `email` and `orgId`. Foundry holds no key for a sign-in (ADR 0112); contract test OP-T6 |
| OP7 (#1930) | G6 amendment: a gateway with a URL and no `gateway-management` key is taken as one that is not CLIProxyAPI; it reads no health and raises no standing item, so the fresh app no longer shows "The gateway cannot be checked" | `optional-gateway.md` G6; matches scoped-session-credentials SK8. Its pool stays `Pool::Unknown`, not "no gateway" (pool-pressure PP2, PP5), so `defer_bulk` holds nothing for it. The feature-map files that describe the fresh app's alert change with it |

### Phase 1: the persona tests

OP-T1 to OP-T6, then J1 to J3 pass in Tier A and once in Tier B. Tom's runbook passes once; it is kept outside this repo, which is public, wherever Tom keeps his own runbooks.

### Phase 2: the open-source key

| ID | Change | Notes |
|----|--------|-------|
| OP8 | A recipe in `docs/guide/` for a provider's Anthropic-compatible endpoint as the machine's gateway: URL, key, model names | the gateway is for upstreams the person may call (ai-accounts A12) |
| OP9 | A fleet-wide **Director model** in Settings → Director, default `fable`, using the ModelPicker with Custom. Kept by Tom, 2026-12-20 | amends settings-clarity SC4, SC5, SC7, director D3, arbiter A3, director-thread P2 and P4, and the AGENTS.md invariant; builds after #1864. Try Claude Code's model-alias variables first, if one covers `fable` |
| OP10 | Scoped session credentials keeps a static gateway key as a supported key mode | settled: [scoped-session-credentials.md](scoped-session-credentials.md) SK7 now says `static` stays in every release |

Build status: OP8 and OP9 are not built and are held. Neither has an issue; each waits for a person to file one. #1864, which OP9 builds after, is closed as completed.

J4 and J5 pass.

### Phase 3: ChatGPT through Codex

This phase is step 2 of `optional-gateway.md`. Its spec is [agent-providers.md](agent-providers.md), which:

- adds an agent per session and a Codex variant of `Provider`, behind a `*_SINCE` constant;
- launches Codex with the model, effort, resume and settings isolation Foundry passes Claude Code;
- names Codex's source of session state, amending the AGENTS.md invariant that state comes from Claude Code's hooks;
- signs in through Codex's own flow, one config directory per account, as ADR 0112 does for Claude;
- maps session permissions (SP1 to SP4) onto Codex's own sandbox;
- decides, from OpenAI's terms, whether factory work may run on a ChatGPT plan or needs an API key: it may run on a plan (AP24). Tom decided on 2027-01-01: "any account that we connect should be able to run builds".

Manual sessions ship first. The Director stays on Claude, and so does review-gate, whose reviewers run `claude` (P2b, R8). Council seats can be Codex sessions once the Codex launcher has a read-only start that matches [council.md](council.md) CN2 (council.md, Out): that is how PD gets review. The phase starts after `session-permissions.md` is approved, so the Codex spec copies a settled shape.

Grok Build stays step 3 of `optional-gateway.md`, outside these personas.

J6 and J7 pass.

### Phase 4: Gemini

Reuses phase 3's agent support for `agy`. [antigravity.md](antigravity.md) is its spec: manual sessions only, on the one Google account that `agy` is signed in to on each machine. [antigravity-contract.md](../antigravity-contract.md) records the runs it rests on.

J8 passes.

## Order and dependencies

| Item | Waits for |
|------|-----------|
| OP2 | #1908, #1909, OP1 |
| OP-T1, OP-T3, OP-T4 | OP-T2 |
| OP-T3 | #1908 |
| OP-T5 | OP1, OP5, OP6, #1875, #1876, #1877, #1878 |
| OP9 | #1864 |
| Phase 3 | `session-permissions.md` approved |
| Phase 4 | phase 3, [antigravity.md](antigravity.md) |
| Linux checks in J2, J3, J4, J5, J7, J8 and Tom's runbook | gain session permissions SP6's sandbox needs once it lands |
| `review: council` in J3 and J5 | council.md's CN11 exit criteria, and every machine at `COUNCIL_REVIEW_SINCE` |

## Open questions

- **OP-Q1. review-gate outside Trilogy.** Answered by [council.md](council.md): review-gate stays private, and the journeys use `review: council` once every machine is at `COUNCIL_REVIEW_SINCE` and its shadow run has met CN11's exit criteria.
- **OP-Q2. Factory work on a ChatGPT plan.** Answered by [agent-providers.md](agent-providers.md) (AP-Q1, AP24): manual sessions, factory builds and council seats all run on a plan. Tom decided on 2027-01-01: "any account that we connect should be able to run builds". OpenAI recommends an API key for automated work, and its plan exception is for private repositories and one job at a time. The sign-in screen says so, and Foundry does not enforce it.
- **OP-Q3. The Director needs a second GitHub login.** Answered (#2099): it does not. Answers and retries post through the project's own GitHub connection ([director.md](director.md), D10), so J3 and J4 need no second account for them. Rulings on review-gate findings need none either: they post under a Director login only when the project names one ([arbiter.md](arbiter.md), A12), and they go away with review-gate.
- **OP-Q4. Vims and CLIProxyAPI outside Trilogy.** Vims is Care Vicinity's platform, reached as Tom's login, and a Vims run's model calls use Vims's own proxy, not the machine's gateway ([P2c-vims-host.md](P2c-vims-host.md), V3; [pool-pressure.md](pool-pressure.md), PP7). CLIProxyAPI pools subscriptions, which Anthropic's Usage Policy prohibits for a service. Decided: both stay in Tom's runbook and out of the public journeys, as review-gate does.

## Out

- Linear as a tracker.
- Grok Build as a persona.
- Foundry holding a subscription's credential (ADR 0112).
- A built-in copy of `factory-build` (`machine-skills.md`, MS3).
- A web step that writes `.dw/config.yml` into a person's repo.
