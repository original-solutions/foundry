# 176. Each agent CLI updates itself when a person asks

Status: accepted, 2026-12-30

## Context

The updater checks only Foundry's own release tags. A worker's Claude Code, Codex, Antigravity or Grok went stale until someone opened a shell there, and Foundry then refused its sessions and seats with "Run `agy update` there."

A machine has to learn that a newer version is out before it can offer one. `claude update` and `agy update` have no option that only checks: running them to find out would install.

[170](0170-signing-in-installs-a-missing-cli.md) and [172](0172-signing-in-to-grok-installs-a-missing-grok.md) already hold each vendor's installer. Rerunning it would be a second way to update.

## Decision

- Each machine reads the latest version from the address the vendor's own install script reads. The four are constants in `LATEST`, beside `INSTALLERS`:
  - Claude Code: `https://downloads.claude.ai/claude-code-releases/latest`
  - Codex: `https://releases.openai.com/codex/channels/latest`
  - Antigravity: `https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/<os>_<arch>.json`
  - Grok: `https://x.ai/cli/stable`
- No setting, environment variable or message names another address, so no peer and no web page can point a machine's check elsewhere.
- An answer that is not a version is a failed read. The last known version stays, so an outage or a changed page never takes an offer away or makes a false one.
- Only a person installs an update (U1 of [manual-updates.md](../specs/manual-updates.md)). The check runs no command.
- An update is the CLI's own `update`, run with the command the machine already runs that CLI with. Foundry does not rerun the installer. The installer puts a copy in the vendor's own place, so on a machine where Homebrew or npm installed the CLI it would leave two copies, and `PATH` would choose between them. The CLI knows how it was installed.
- That can end with the version unchanged, or short of the latest, for example when Homebrew is behind the vendor. The machine reads the installed version again and says which one it is, rather than taking the command's success for the update. Both cases use one sentence, "is still" that version, because the contract of issue 2562 gives one for every update that does not reach the latest.
- The entry stays `running: true` until that second read, so a run that ends before the next record is made is still in one. [175](0175-a-cli-retry-reads-updating-until-its-record-changes.md) relies on it: a retry that fails in the same words differs from the try before only by the run between them.
- The command gets no account folder and none of the names the daemon keeps from that provider's sessions. It gets the names the installer gets, `CODEX_NON_INTERACTIVE` and `GROK_BIN_DIR`, so an update asks no question and lands where the install did.
- What the command prints is dropped unread, because what `agy` prints can hold an email address ([171](0171-a-machine-lookup-who-acts-and-a-cli-probe-have-one-owner.md)). The entry names the command to run by hand instead.
- An update of a CLI and an install of a Foundry release never run together. The install restarts the daemon, and a command that outlived it would go on changing the CLI while the next daemon offers the same update again. So the install is refused while an update runs, with `423` and not `409`, which the checklist reads as a ready tag that changed, and no update starts once an install has begun. A daemon that is asked to stop, by SIGTERM or SIGINT, ends the command's whole process group: a half-made update is offered again, and two at once are not. A daemon that is killed or crashes ends nothing: the command can outlive it, and the next daemon offers the update again beside it.

## Code

- `crates/foundryd/src/cli_install.rs`: `LATEST`, `INSTALLERS`, `INSTALL_FIRST`
- `crates/foundryd/src/cli_update.rs`: `CliUpdates`, `Hold`
- `crates/foundryd/src/api/cli_update.rs`: `update`
- `crates/foundryd/src/api/machine_update.rs`: `install_held`
- `crates/foundryd/src/process.rs`: `exit_code_within`, `KillGroupOnDrop`
- `crates/foundry-proto/src/factory.rs`: `CliUpdate`
- `crates/foundry-proto/src/messages.rs`: `CLI_UPDATE_SINCE`
