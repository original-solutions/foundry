# 172. Signing in to Grok installs a missing grok

Status: accepted, 2026-12-29

## Context

[170](0170-signing-in-installs-a-missing-cli.md) made a sign-in install a missing Claude Code, Codex or Antigravity first. A Grok sign-in on a machine without `grok` was still refused.

Grok's installer differs from the other three in two ways. It puts the program in `~/.grok/bin`, which the daemon does not search, unless `GROK_BIN_DIR` names another folder. And a Grok sign-in sets more names than the account's folder: the others keep Grok off its shared background service, turn off its auto-update, its resume of a cut-off turn and its question timeout, and turn off Claude's and Cursor's hooks. The installer needs none of them.

## Decision

- Grok is a fourth row in the installer table of 170, `https://x.ai/cli/install.sh`, run with bash. A Grok sign-in goes through the same steps, words and time limit.
- Every installer gets `GROK_BIN_DIR` set to `$HOME/.local/bin`. The other three do not read it, so the script stays one text for all four.
- The installer gets no name that the sign-in sets, whatever the provider. The list is taken from the sign-in's own environment, so a name added to a sign-in later is kept from the installer with no second edit. For Antigravity this means its installer no longer gets the `SSH_CONNECTION` that its device sign-in sets.
- The names that the daemon keeps from Grok, such as another provider's key, are kept from the installer too, because the whole command runs inside the same `env -u`.
- `INSTALL_GROK_SINCE` is a constant of its own. A machine can be at `INSTALL_CLI_SINCE` and have no row for Grok.
- The installer also links `agent` in `~/.local/bin`, and `gork` for a build that has it, and adds `~/.grok/bin` to the user's shell profile. It writes to the user's own `~/.grok`, not to the account's folder: its download, its shell completions, and `installer = "internal"` under `[cli]` in `~/.grok/config.toml`, which it creates when there is none and whose other settings it keeps. Its fish completions go in `~/.config/fish/completions`. Foundry does not undo any of this. The `agent` link replaces another program's link of that name there, unless the Cursor CLI's own switch record claims it.
- `Seams` can open Grok for a test while `GROK_OPEN` is `false`, so a test can start a whole daemon and sign in to Grok on it. A real start always takes `GROK_OPEN`.

## Code

- `crates/foundry-proto/src/messages.rs`: `INSTALL_GROK_SINCE`
- `crates/foundryd/src/cli_install.rs`: `INSTALLERS`, `INSTALL_FIRST`, `SIGN_IN_VARS`
- `crates/foundryd/src/accounts.rs`: `start_grok`, `GrokEnd`, `hold`
- `crates/foundryd/src/api/accounts.rs`: `sign_in_bare`
- `crates/foundryd/src/daemon.rs`: `Seams`
- `web/src/accounts.ts`: `installsGrok`
