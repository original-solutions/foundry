# 170. Signing in installs a missing CLI

Status: accepted, 2026-12-28. Amended by [ADR 0171](0171-signing-in-to-grok-installs-a-missing-grok.md): Grok has a row too, and the installer gets no name that the sign-in sets.

## Context

A sign-in runs the provider's own CLI in a terminal on the machine ([112](0112-foundry-never-holds-a-model-credential.md)). On a machine without that CLI a Codex or Antigravity sign-in was refused, and a Claude one failed in its terminal, so the owner had to open a shell on each worker first.

Each vendor has a shell installer that needs no `sudo` and puts its program in `~/.local/bin`. On a Linux worker the service's `PATH` does not have that folder, and the service user cannot change the unit. A program installed there would still count as not installed.

## Decision

- A sign-in on a machine that lacks the CLI installs it first, in the same terminal. The terminal names the installer's address before it downloads anything. When the CLI is there, the command is the sign-in's own and nothing is downloaded.
- The three installers are constants. No setting, environment variable or message names another. Tests pass a stand-in through `Seams`.
- The script is downloaded whole to a scratch folder and only then run, so a download that is cut short runs nothing. The download follows a redirect only to HTTPS (`--proto-redir '=https'`). Foundry does not check the script itself: it trusts HTTPS and the vendor's address, and each vendor's script checks what it downloads.
- The installer does not get `CODEX_HOME` or `CLAUDE_CONFIG_DIR`. Codex's installer puts the program under `CODEX_HOME`, so a cancelled sign-in would delete Codex with the account's folder. Its input is `/dev/null`, and `CODEX_NON_INTERACTIVE=1` is set, so it asks nothing.
- The scratch folder is not the account's folder. The script deletes it when the install fails, and the daemon reads its absence as that failure. The exit code cannot say it, because a sign-in's own failure ends the terminal in the same way.
- After a failed install the terminal stays until the person presses Enter, and the sign-in fails only then, because the web closes the terminal as soon as the sign-in has failed. What was typed during the install is discarded first, so an earlier Enter does not close it.
- `foundryd run` adds `$HOME/.local/bin` to the end of its own `PATH`, before it starts any thread. It does so whether or not the folder exists, so a CLI installed later is found with no restart. At the end, the folder cannot replace a program the service already finds. A machine with no `PATH` or no `HOME` set is left as it is.
- A first Codex sign-in puts its label in the shared order before its terminal opens. This is new for a machine without Codex, where the sign-in was refused and changed nothing. A failed or cancelled install leaves the label there, and the next sign-in with that label uses it.
- A machine below `INSTALL_CLI_SINCE` cannot install, so the web offers it Codex and Antigravity only where it already has them. It still offers Claude there, and that sign-in fails in its terminal as before.

## Code

- `crates/foundry-proto/src/messages.rs`: `INSTALL_CLI_SINCE`
- `crates/foundryd/src/cli_install.rs`: `INSTALLERS`, `INSTALL_FIRST`, `Installer`, `path_with_local_bin`
- `crates/foundryd/src/accounts.rs`: `hold`, `Install`, `Installed`, `could_not_be_installed`
- `crates/foundryd/src/daemon.rs`: `search_the_users_local_bin`, `Seams`
- `web/src/accounts.ts`: `installsClis`
