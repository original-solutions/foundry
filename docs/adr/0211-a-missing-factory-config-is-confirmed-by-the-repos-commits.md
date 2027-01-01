# 211. A missing factory config is confirmed by the repo's commits

Status: accepted, 2027-01-01.

## Context

The first-run screen offers the setup task only for a repo that has no `factory` block. GitHub answers 404 when `.dw/config.yml` is not there. It also answers 404 when the repo has no commits and when the token may not read the repo's contents. A task offered on the last of these asks a person to write a file the repo may already have.

The setup task runs `foundryd` in the session's shell. The machine that writes the text is often not the one that runs the session, and `foundryd` is on no `PATH` Foundry can count on.

## Decision

A 404 for the config is never `absent` by itself. The route then asks for one commit of the default branch with the same token. A commit in the answer makes it `absent`. A 409 that says the repo is empty makes it `empty`. Every other answer is `unknown`.

The setup task says `"$FOUNDRY_BIN"`. Each Claude Code session a person starts has that name in its environment, set by the machine that runs it to its own `foundryd`. When Foundry is installed the path goes through `<home>/current`, so an update does not break an open session.

## Consequences

- A repo with no config costs one more GitHub call than a repo that has one.
- A Codex, Antigravity or Grok session, and a session the factory starts, has no `FOUNDRY_BIN`.

## Code

- `crates/foundryd/src/api/github_repos.rs`: `config`, `has_commits`, `SETUP_TASK`
- `crates/foundryd/src/sessions/mod.rs`: `FOUNDRY_BIN`
- `crates/foundryd/src/daemon.rs`: `service_path`
