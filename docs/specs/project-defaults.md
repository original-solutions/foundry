# Project defaults

Status: approved by council 2026-12-30 (claude, codex, gemini, glmu and grok, on option D). See [docs/specs/README.md](README.md) for build status.

Settings → Projects sets five things once for every project and lets a project override any of them: GitHub login, Factory, Priority, Model and Effort. A project that follows a default follows its later changes too. [P3-settings.md](P3-settings.md) says what the page shows. This page says what is stored and who keeps it true.

## Rules

| # | Subject | Rule |
|---|---------|------|
| PD1 | Model and effort | As [ADR 0175](../adr/0175-a-project-can-set-its-own-model-and-effort.md) says: `ProjectFactory.model` and `ProjectFactory.effort` are empty to follow the fleet's `FactorySettings.model` and `effort`, which are their defaults. Nothing below changes them. |
| PD2 | The other three defaults | `FactorySettings.project_defaults` holds `login` (one GitHub login), `on` (Factory enabled) and `priority`. It is absent until seeded (PD8). Factory is what the page's switch shows: enabled is `on` and not `paused`. Setting a follower to enabled makes it `on` and not `paused`; setting it to disabled pauses it and leaves `on` as it is, as the switch does today, so runs already going finish. |
| PD3 | Following | `ProjectFactory.follows` holds three booleans, `login`, `on` and `priority`. A copy without it follows nothing. The concrete `logins`, `on` and `priority` always hold the value in effect, followed or not, so everything that reads them reads them as before and nothing else reads `follows`. A follower of `login` has the default as its one login. |
| PD4 | Who keeps it true | The acting coordinator, in one `normalize` step after every edit it applies and every copy it merges: each follower's concrete value is set from the default. A default change is one edit that carries the new default, and the coordinator sets every follower in the same step. In that step, a project that does not follow a default that changed, and whose value equals the new default, follows it from then on (for `login`, a project with no login or with the default as its one login). A default that did not change turns no flag on. |
| PD5 | Refusals | A default change is checked as if each follower were edited to the new value, by the rules a project edit has today, the Vims host rules among them. If any follower would be refused, the whole change is refused, and the refusal names the project. Nothing is saved. |
| PD6 | Override and Use default | A project edit that turns a flag off keeps the value it sends, which may equal the default: the project then holds it and no longer follows. Turning a flag on sets the value from the default. A new project follows all three, with the defaults' values, unless it cannot take one: a repo that is not an HTTPS GitHub URL cannot have its factory on, so it starts off and does not follow Factory. |
| PD7 | Older machines | Behind `PROJECT_DEFAULTS_SINCE`. A save that changes a default or a flag, or the concrete `on`, `logins` or `priority` of a project that follows it, is refused while the acting coordinator is below it, since that coordinator cannot keep the followers true. A machine below it saves and relays `on`, `logins` and `priority` as it does today and drops `follows` and `project_defaults`. An edit it sends that changes a follower's concrete value turns that one flag off, since a person set the value. An edit that leaves the value as it is keeps the flag. A copy it relays never turns a flag off: the newer side keeps the flags and defaults it holds and the `normalize` step puts the followers' values back, so a stale copy cannot make an override. |
| PD8 | Seeding | Once, when the acting coordinator holds the record at or above `PROJECT_DEFAULTS_SINCE` and it has no `project_defaults`: `login` is the login used by the most projects whose factory is on, where a project uses each login in its list (the first in project order on a tie, empty when none), `on` is true unless most projects' factory is disabled, and `priority` is Normal. Each project then follows each of the three whose value equals the default, and a project with no login follows the default login, since a blank login already meant the coordinator's default. Seeding writes `project_defaults`, so it does not run again. |
| PD9 | What it is not | The Director login stays per project: it needs write access to each repo, and a project with none rules on no findings ([director.md](director.md), D10). A Codex build model per project is not part of this. |

## Tests

- Every follower's concrete value equals its default after any save, merge, reset or seeding: one property test over random edits and copies.
- A default change that would break a Vims host rule on one follower is refused whole, naming it.
- A copy from a machine below `PROJECT_DEFAULTS_SINCE` with a stale value for a follower leaves the flag on and the value at the default. An edit from one that changes the value turns the flag off.
- Seeding: the fleet's projects follow the settings whose values equal the seeded defaults, and a second start seeds nothing.
- A project that overrides with a value equal to the default keeps it when the default changes.
