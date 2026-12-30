# 151. A link out of a credential folder holds a machine from factory builds

Status: accepted, 2026-12-24

## Context

A factory session's sandbox closes a list of places (`docs/specs/session-permissions.md`, SP4). It closes names, not files. When `~/.aws` is a real folder and `~/.aws/credentials` is a link to `~/dotfiles/aws/credentials`, the link is closed and the file under `~/dotfiles` is not. A build could read it there, and it has the network.

The sandbox cannot be told to follow such links: its list is written once, when the session starts, and a link can be made at any time.

## Decision

- The machine's sandbox check also looks for links in the credential folders. It runs on Linux and macOS, every minute, and again at each start of a build or a gate session. A machine that fails is refused builds, gate sessions and council reviews, for any agent. A council review is refused only when it is placed, from the last minute's check: its seats run no command, so their start does not look.
- The folders come from `HOME_CREDENTIALS`, the list the sandbox's own is made from. `NOT_SEARCHED` names what is left out, so a place added to the list is looked in until someone names it there.
- These are left out:
  - The places that are single files. Going into them finds nothing, and the folder above one, such as `~/.docker` or `~/.cargo`, holds other things too.
  - `.claude/projects` and `.zsh_sessions`. They hold what was typed, not files a person links to.
  - `.config/gcloud/virtenv`, where Python keeps links to its own program.
  - `.codex`. It is in `HOME_CREDENTIALS`, so every factory session is kept from it, but it is not searched: Codex keeps links to its own program there.
  - The macOS folders and the account folders. The issue names the Home folders that hold only credentials, and these are not among them.
- A link passes when it ends in a path the sandbox denies, when it leads to nothing, or when it is the denied folder itself. The parts of Foundry's home that the sandbox opens again to a session are judged as open, so a link into the shared cache fails.
- What cannot be known fails: a folder that cannot be read, a link that cannot be followed, a home folder that is not known, account folders that cannot be listed, and a look that does not end in time. Only one look runs at a time, so one that hangs does not pile up others.
- The look reads names and links. It opens no file.
- The reason names the link and not where it leads, since the target's path can say what the credential is for. It travels in `MachineHeld` as `sandbox_reason`. A `foundryd` from before this field shows the sandbox's own reason in its place.
- A run that goes stuck after waiting for such a machine says only that a build may be able to read a credential there.

## Consequences

- A person's dotfiles can hold a machine from factory work until they change them. The reason says which link.
- A hard link, a second mount and a link made while a build runs are not found.
- A `foundryd` from before this look says nothing about links, and is not held for them.

## Code

- `crates/foundryd/src/sessions/links.rs`: `LinkCheck`, `Closed`, `OPENED`, `look_in`, `judge`
- `crates/foundryd/src/sessions/claude.rs`: `HOME_CREDENTIALS`, `NOT_SEARCHED`, `searched_credentials`, `credential_paths`
- `crates/foundryd/src/sessions/factory.rs`: `may_start`
- `crates/foundryd/src/sandbox.rs`: `CREDENTIALS_REASON`
- `crates/foundryd/src/factory/held.rs`: `SandboxWatch`, `able_to_build`
- `crates/foundryd/src/factory/placing.rs`: `sandbox_reason`
- `crates/foundry-proto/src/factory.rs`: `MachineHeld`
