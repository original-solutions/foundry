# Onboarding runbooks

Status: outline, drafted with [onboarding-personas.md](../../specs/onboarding-personas.md) (version 3) on 2026-12-21. These are the Tier B runbooks of its OP-T5 for the phase 0 journeys J1 to J3. They are written from [Installing foundryd](../../install.md) and the [user guide](../../guide/README.md) on `main`, and nobody has walked them yet with a real credential. The first walk of each fills in its Record block and corrects any step that did not go as written.

Each runbook is one public journey, walked on a fresh macOS user account or a fresh VPS with that persona's real credential only. Walk one with the `onboarding-friction-loop` skill before each release that touches install, sign-in, projects or the factory. Every runbook runs the checks C1 to C9 of the spec's [What every journey proves](../../specs/onboarding-personas.md#what-every-journey-proves) in order, and ends with a Record block: the time from the first install command to the first pull request, and every dead end met.

| Runbook | Persona | Machines, OS | Gateway | Builds | Review | Director | Surface |
|---------|---------|--------------|---------|--------|--------|----------|---------|
| [J1](j1-claude-subscription-mac-web.md) | PA, Claude subscription | one Mac | off | local | off | off | web |
| [J2](j2-claude-console-linux-cli.md) | PB, Claude API | one Linux VPS | off | local | off | off | CLI |
| [J3](j3-claude-console-mac-and-linux-web.md) | PB, Claude API | Mac and Linux | off | local | `council` | on | web |

PA has a Claude Pro or Max subscription and signs in with `claude auth login`. PB has an Anthropic Console account and signs in with the Console login through `claude auth login`. Foundry holds no key for either.

J3's review reads `council`, as the spec's Journeys table gives it. Until [council.md](../../specs/council.md#proof-before-removal)'s CN11 exit criteria are met, J3 runs with review off and adds the council review afterwards (OP-Q1).

A CLI surface means the steps that the CLI can do are done there: install, join, `secret set`, the factory's config check and turning a project's factory on through the daemon's API. The first-run screen of C3, the sessions of C4, the schedule of C6, a machine's pause in C8 and the board are web only, so a CLI journey still opens the UI for them.

Tom's runbook is not here. It covers a fleet the public journeys do not, and it lives outside this repo.
