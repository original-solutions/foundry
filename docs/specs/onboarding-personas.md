# Onboarding personas

Product: Foundry, a dark software factory that also runs manual sessions.

Status: draft, version 2, 2026-12-20. See [docs/specs/README.md](README.md) for build status. Written from two read-only audits of the code (provider coupling, onboarding journey and test infrastructure) and an alignment pass over every spec and open issue on `main` at `105b74a11`. Version 2 is a second alignment pass at `c111d8841`, beside [council.md](council.md): review comes from the council, CLIProxyAPI and Vims leave the public journeys, and OP10 is settled by scoped-session-credentials SK7. Not yet reviewed.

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
| PE | Gemini | A Google account, optionally a Gemini API key | Antigravity (`agy`) or Gemini CLI |

## Where each persona stands today

| Capability | PA | PB | PC | PD | PE |
|------------|----|----|----|----|----|
| Interactive session | works | partial: the key only works when put in the service environment by hand | partial: gateway mode sends calls to any Anthropic-compatible URL, untested | partial: a plain shell, the person types `codex`; Foundry tracks no state | partial: as PD |
| Factory build | works for Tom only: `factory-build` is not in this repo | as PA | partial | blocked | blocked |
| Review stage | blocked outside Trilogy: review-gate is the private `Trilogy-Care/tc-review-gate`. [council.md](council.md) replaces it with a review built into the binary | as PA | as PA | blocked | blocked |
| Director and arbiter | works, on `fable` | works | partial: `fable` is pinned (`crates/foundryd/src/sessions/claude.rs:351`) | blocked | blocked |
| Scheduled tasks | works | works | partial | blocked | blocked |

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
| Director | off, on | Settings → Director, the Director login |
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
| J7 | PD | Mac and Linux | off | local | off | on | web | 3 |
| J8 | PE | one Linux | off | local | off | off | CLI | 4 |

J6 and J7 cover manual sessions only until the Codex spec allows factory work (OP-Q2).

**Tom's runbook, not a public journey.** PA on a Mac and a Linux machine, the gateway on CLIProxyAPI, local builds with Overflow to Vims, review on, the Director on, web. It covers Tom's own fleet. It is not published as a journey: routing a Claude subscription through a gateway service is what Anthropic's Usage Policy prohibits ([ai-accounts.md](ai-accounts.md), A12), and Vims is not offered outside Trilogy (OP-Q4).

## What every journey proves

| ID | Check | Passes when |
|----|-------|-------------|
| C1 | Install | the documented commands, run as written on a clean account, leave a running daemon |
| C2 | Sign-in | the AI account shows Ready, or the screen says the one next step |
| C3 | Project | an `https://github.com/` project is added from the first-run screen |
| C4 | Manual session | a session finishes a prompt and shows Done from its hooks |
| C5 | Factory | `foundryd factory init` output passes `factory check`; a `factory:ready` issue becomes a pull request with a green gate |
| C6 | Schedule | a schedule fires on time and carries its effort (#1877) |
| C7 | Director | when on: a question gets an answer under the Director login, a dedicated second GitHub login whose token is on every machine that can coordinate (OP-Q3); a missing token shows the `director_token_missing` card ([one-director.md](one-director.md), M6; built in #1916) |
| C8 | Pause | on one machine, a pause makes work wait with "every machine that can take it is paused", not fail (#1875) |
| C9 | No dead end | every refusal, hold or alert names the next step |

Tier B also records time to first pull request and every dead end met.

## Test tiers

### Tier A: free, in CI

- **OP-T1.** A fresh-start mode for `web/e2e/global-setup.ts` that adds no project and no gateway, so the first-run screen and the gateway-off path are tested. The same change goes into `docs/feature-map/launch.sh` (AGENTS.md: one mirrors the other). Each test uses a clean browser context, so #1913's warm start does not leak between personas.
- **OP-T2.** The fake agent (`crates/foundry-fake-agent`) answers `auth login` and `auth status` from its script, so sign-in can be tested. This waits for #1904 and #1908, which edit the same file. The shell-script stub in `crates/foundryd/src/daemon.rs:1901` may be enough for status alone.
- **OP-T3.** A persona is the set of fake CLIs on `PATH` and an empty `HOME` with no `~/.claude/skills`. Tests assert what the web and alerts say at each step. A journey that reaches C5 first gets a fake skills hub holding a `factory-build` stub, since a machine with none takes no factory run ([machine-skills.md](machine-skills.md), MS3).
- **OP-T4.** The existing fleet factory test that runs claim → build → gate → pull request with the fake `gh` (`crates/foundryd/tests/fleet/factory/`) is parameterised over persona. No new three-daemon test: macOS is already the slowest CI job (#1905, #1906).

### Tier B: real credentials, by hand

- **OP-T5.** One runbook per journey under `docs/runbooks/onboarding/`, run on a fresh macOS user account or a fresh VPS with that persona's real credential only. A run is walked with the `onboarding-friction-loop` skill, before each release that touches install, sign-in, projects or the factory.
- **OP-T6.** Contract tests (`#[ignore]`, run by hand) for: a Console login's `auth status` carries `email` and `orgId` (PB); Claude Code against a provider endpoint as gateway finishes a turn and fires its hooks (PC).

## Phases

### Phase 0: a clean Claude path

| ID | Change | Notes |
|----|--------|-------|
| OP1 | `docs/install.md` installs `factory-build` from the public `rawphp/skills`: clone it, then run `AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh` from the clone's `factory-build/` folder, as the user the service runs as (on Linux, the service user), and keep the clone in place, since the hub links to it | Foundry keeps no copy of any skill (`machine-skills.md`, MS3) |
| OP2 | The "no `factory-build`" reasons name that install command | amends the quoted reasons in machine-skills MS3 ("this machine's skills hub has no factory-build") and MS8 ("the skills hub did not reach the Vims workspace") to end with it; the web copy matches the spec word for word (AGENTS.md); after #1908 merges |
| OP3 | `docs/guide/getting-started.md` uses an HTTPS example | the factory refuses SSH URLs (`docs/guide/factory.md:40`) |
| OP4 | `docs/install.md:8` says `gh` is logged in to any account | the repo is public |
| OP5 | `foundryd factory init` prints a starter `.dw/config.yml` to stdout, next to `factory export` and `factory check` | CLI only: Foundry never commits to a person's repo. Its output passes `factory check` (`settings-clarity.md`, SC8) |
| OP6 | PB signs in through Add account's `claude auth login`, choosing the Console login | Foundry holds no key (ADR 0112); contract test OP-T6 |
| OP7 | G6 amendment: a gateway with a URL and no `gateway-management` key is taken as one that is not CLIProxyAPI; it reads no health and raises no standing item | `optional-gateway.md` G6; matches scoped-session-credentials SK8. With no pool reading, pool pressure's `defer_bulk` holds nothing for it |

### Phase 1: the persona tests

OP-T1 to OP-T6, then J1 to J3 pass in Tier A and once in Tier B, and Tom's runbook passes once.

### Phase 2: the open-source key

| ID | Change | Notes |
|----|--------|-------|
| OP8 | A recipe in `docs/guide/` for a provider's Anthropic-compatible endpoint as the machine's gateway: URL, key, model names | the gateway is for upstreams the person may call (ai-accounts A12) |
| OP9 | A fleet-wide **Director model** in Settings → Director, default `fable`, using the ModelPicker with Custom. Kept by Tom, 2026-12-20 | amends settings-clarity SC4, SC5, SC7, director D3, arbiter A3, director-thread P2 and P4, and the AGENTS.md invariant; builds after #1864. Try Claude Code's model-alias variables first, if one covers `fable` |
| OP10 | Scoped session credentials keeps a static gateway key as a supported key mode | settled: [scoped-session-credentials.md](scoped-session-credentials.md) SK7 now says `static` stays in every release |

J4 and J5 pass.

### Phase 3: ChatGPT through Codex

This phase is step 2 of `optional-gateway.md` and needs its own spec. That spec:

- adds an agent per session and a Codex variant of `Provider`, behind a `*_SINCE` constant;
- launches Codex with the model, effort, resume and settings isolation Foundry passes Claude Code;
- names Codex's source of session state, amending the AGENTS.md invariant that state comes from Claude Code's hooks;
- signs in through Codex's own flow, one config directory per account, as ADR 0112 does for Claude;
- maps session permissions (SP1 to SP4) onto Codex's own sandbox;
- decides, from OpenAI's terms, whether factory work may run on a ChatGPT plan or needs an API key (ai-accounts, Out).

Manual sessions ship first. The Director stays on Claude, and so does review-gate, whose reviewers run `claude` (P2b, R8). Council seats can be Codex sessions once the Codex launcher has a read-only start that matches [council.md](council.md) CN2 (council.md, Out): that is how PD gets review. The phase starts after `session-permissions.md` is approved, so the Codex spec copies a settled shape.

Grok Build stays step 3 of `optional-gateway.md`, outside these personas.

J6 and J7 pass.

### Phase 4: Gemini

Reuses phase 3's agent support for `agy` or Gemini CLI once it has a hook that says it needs a person (`optional-gateway.md`). Its spec checks that the CLI needs no Node at run time on the machine, or records why it is an exception to the one-binary invariant.

J8 passes.

## Order and dependencies

| Item | Waits for |
|------|-----------|
| OP2 | #1908 |
| OP-T2 | #1904, #1908 |
| OP9 | #1864 |
| Phase 3 | `session-permissions.md` approved |
| Phase 4 | phase 3, a needs-a-person hook in the CLI |
| Linux checks in J2, J3, J4, J5, J7, J8 and Tom's runbook | gain session permissions SP6's sandbox needs once it lands |
| `review: council` in J3 and J5 | council.md's CN11 exit criteria, and every machine at `COUNCIL_REVIEW_SINCE` |

## Open questions

- **OP-Q1. review-gate outside Trilogy.** Answered by [council.md](council.md): review-gate stays private, and the journeys use `review: council` once every machine is at `COUNCIL_REVIEW_SINCE` and its shadow run has met CN11's exit criteria.
- **OP-Q2. Factory work on a ChatGPT plan.** If OpenAI's terms rule out unattended runs on a subscription, PD gets manual sessions and needs an OpenAI API key for the factory. Recommendation: follow the terms and say so on the sign-in screen.
- **OP-Q3. The Director needs a second GitHub login.** A dedicated account with write access, its token on every machine that can coordinate (`director.md`). This is the heaviest step in J3, J4 and J7. Is there a lighter first-run shape?
- **OP-Q4. Vims and CLIProxyAPI outside Trilogy.** Vims is Care Vicinity's platform, reached as Tom's login, and a Vims run's model calls use Vims's own proxy, not the machine's gateway ([P2c-vims-host.md](P2c-vims-host.md), V3; [pool-pressure.md](pool-pressure.md), PP7). CLIProxyAPI pools subscriptions, which Anthropic's Usage Policy prohibits for a service. Decided: both stay in Tom's runbook and out of the public journeys, as review-gate does.

## Out

- Linear as a tracker.
- Grok Build as a persona.
- Foundry holding any model credential or API key (ADR 0112).
- A built-in copy of `factory-build` (`machine-skills.md`, MS3).
- A web step that writes `.dw/config.yml` into a person's repo.
