# 213. Foundry has no plugins in v1

Status: accepted, 2027-01-01

## Context

Foundry was being given four ways to extend it from outside: checks a person adds to a review, scripts that run on the factory's events, public events to tell them with, and trackers other than GitHub Issues. About 17,000 lines of them were on `main`, and nothing ran them: no project could connect a tracker, no review started a check, and no event started a script. The maintainer decided on 2027-01-01 that this is more than v1 needs. Code that nothing runs still has to be read, tested and kept working through every other change, and it held open a sandbox, a secret namespace and a second kind of factory lease.

## Decision

- Foundry has no plugins. Scripts, checks, public events, trackers, the `foundryd plugin` and `foundryd tracker` commands, the JSON Schemas of their contracts and the Plugins page are removed, with the secret names and the dependencies only they used. Decisions [191](0191-a-factory-lease-can-be-one-of-several-on-a-repo.md), [192](0192-a-projects-tracker-connection-is-saved-under-two-names.md), [193](0193-a-trackers-client-names-the-contract-on-every-message-and-follows-no-redirect.md), [196](0196-a-check-is-kept-by-the-digest-of-its-folder.md), [197](0197-a-check-runs-in-a-sandbox-of-its-own.md) and [200](0200-a-script-is-started-by-one-function-that-owns-its-whole-life.md) no longer hold.
- A repo has one factory lease, at `refs/factory/lease`, by the rules of decision [113](0113-the-factory-lease.md).
- The Director, the Council and Vims are parts of Foundry, each with its own page, and are not called plugins.
- What was split on the way stays, because features in use stand on it: the `IssueHost` and `CodeHost` traits, `IssueKey` with its prefixed form, a project's build workflow and `needs`, the Workflow page, the grouped Settings menu, the Council and Credentials pages, `council::is_clean`, and the file that alone talks to the remote about the lease.
- The protocol number of `TRACKERS_SINCE`, 84, is retired with it. No later constant takes it, because released builds already read it as trackers. Every other constant keeps its value.
- Settings and machine records that hold a removed field still parse. The field is dropped and the rest is unchanged.

## Consequences

- A person who wants another step in a build puts it in the skill the project's build workflow names, or in CI.
- The daemon deletes nothing it once kept. A `plugins/` or `scripts/` folder under `$FOUNDRY_HOME` stays until a person removes it, and a stored `plugin:` or `tracker:` secret stays in the secrets file, out of every log as all stored secrets are. No command lists or clears one.
- Bringing any of this back starts from a new decision, not from the superseded ones.

## Code

- `crates/foundry-proto/src/factory/issue_key.rs`: `IssueKey`
- `crates/foundryd/src/factory/lease/repo.rs`: `Repo`
- `crates/foundryd/src/factory/github/mod.rs`: `IssueHost`, `CodeHost`
- `crates/foundryd/src/factory/council.rs`: `is_clean`
- `web/src/ProjectWorkflow.tsx`: `ProjectWorkflow`
- `web/src/settingsNav.ts`: `navEntries`
