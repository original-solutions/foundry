# 134. Every host session reads the machine's skills hub, live

Status: accepted, 2026-12-20

## Context

P5 gave Foundry its own skill library: a person picked folders in Chrome, Foundry stored them as bundles keyed by digest, every session got a fresh copy as a plugin named `foundry`, and P6 sent lessons back to the uploaded folder. P5 gave one reason: Foundry "must not depend on what a machine has installed", because the VPS and Vims had none of the owner's skills.

Git and each machine's installer removed that reason. Every machine Foundry runs on clones the skills repo and installs it into its skills hub, `<service home>/.claude/skills`, which every agent client on the machine already reads. The library then kept a second copy of what the machine already had, and sessions on another account's `CLAUDE_CONFIG_DIR`, or started by the factory with `--setting-sources project,local`, saw none of it.

## Decision

- Every host session reads the machine's skills hub live. Foundry keeps no copy of a skill.
- Where the account's home is not the service home, the session gets the hub through the hub stage, `<data dir>/hub-stage`, whose `.claude/skills` is a link to the hub, passed with `--add-dir` and marked trusted. A factory start on a machine always passes it. A plain start passes it only on another account. A session on the default account reads the hub as its own personal skills. A review session that is watching and the arbiter get no hub.
- Foundry never writes into the hub. The settings give the session `Read(//<dir>/**)` allow rules for the hub, the stage and each skill's source folder, and `Edit(//<dir>/**)` deny rules for the same, so the Edit and Write tools change no skill, in default mode or under bypass. The deny rules do not reach the Bash tool, which is the accepted risk under Consequences. A session working in the skills repo itself gets no deny rule for the skill source folders inside its own git work tree, and keeps the deny rules for the stage, the hub and the hub's resolved path.
- A skill's identity is its folder name, and its lessons are keyed by that name: `<session folder>/lessons/<name>.md`. The session's lessons grant and prompt stay for every session that sees the hub.
- A factory start refuses unless the hub holds `factory-build`.
- Vims is unchanged until its own issue.

## Consequences

- A hub that is half pulled can show a half-updated skill to a session that starts in that moment. Foundry does not lock it.
- Machines can differ. Each reports its hub in `MachineHeld.hub`, and the composer reads every machine's.
- A deny rule that holds under `--dangerously-skip-permissions` is a fact about Claude Code, not about Foundry. The contract tests check it and say which version they ran on (`docs/claude-code-contract.md`, "The skills hub").
- A host session no longer loads the `foundry` plugin or passes `--plugin-dir`.
- **Accepted risk: Bash can write into the hub.** A shell command in a host session can change a skill in the hub, through the stage or the resolved path, and every later session on the machine reads the change. Foundry adds no Bash deny pattern for it: a command pattern list stops only the commands written plainly and is not a boundary (`docs/specs/session-permissions.md`, Alternatives). Tom accepted the risk in approving `docs/specs/machine-skills.md` (Scope, Out, and Risks, "Bash can still write into the hub"). Who closes it:
  - Factory builds and gate sessions, the sessions that run Bash with no person at the prompt: #1952, the sandbox of `docs/specs/session-permissions.md`. Its write roots (SP2) leave the hub, the stage and the resolved path out, and it waits for this change.
  - Manual and scheduled sessions: `docs/specs/session-permissions.md` SP10 leaves them without a sandbox. A person answers each prompt of a scheduled session. A Claude session a person starts on a fleet machine runs Bash without asking. The risk stays accepted there.

## Code

- `crates/foundryd/src/skills/hub.rs`: `stage`
- `crates/foundryd/src/sessions/claude.rs`: `hub_flag`, `sees_hub`, `hub_permissions`, `allow_read_folder`, `deny_edit`, `allow_lessons`
- `crates/foundryd/src/sessions/mod.rs`: `hub_home`, `stage_hub`
- `crates/foundryd/src/lessons.rs`: `lessons_prompt`, `LESSONS_PROMPT`
- `crates/foundry-proto/src/factory.rs`: `MachineHeld`, `HubSkill`
- `crates/foundryd/tests/claude_contract.rs`: `the_hub_refuses_edit_and_write_through_the_stage_and_the_resolved_path_in_default_and_bypass_mode`
