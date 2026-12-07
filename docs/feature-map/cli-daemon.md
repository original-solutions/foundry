# CLI: daemon

A user runs the daemon, reads its state from the terminal, opens its UI in the browser, and installs or removes it as a launchd agent or systemd unit.

Source: crates/foundryd/src/main.rs, crates/foundryd/src/daemon.rs, crates/foundryd/src/status.rs, crates/foundryd/src/dashboard.rs, crates/foundryd/src/service.rs

## Sub-features

- **Run**: `foundryd run` starts the daemon in the foreground on `FOUNDRY_PORT` (default 7433) with the data directory `FOUNDRY_HOME` (default `~/.local/share/foundry`). A second `run` on the same data directory is refused.
- **Status**: `foundryd status` prints each machine on one line (`<name>  <state>  load …/core  memory … GB free  disk … GB free  <n> session(s)`), then a line for each live session, then a line `<project>  factory: <credential>` for each project whose factory is on.
- **Status without a daemon**: the command says no daemon answers on the port and exits 1.
- **Dashboard**: `foundryd dashboard` checks the daemon answers, prints `http://127.0.0.1:<port>/` and opens it with `open` (macOS) or `xdg-open` (Linux).
- **Dashboard without a daemon or browser**: it exits 1 with the reason and, when the opener fails, the address to open yourself.
- **Install**: `foundryd install` copies both binaries to `<home>/versions/<version>/`, points `<home>/current` at them and writes the launchd agent (macOS) or `<home>/foundryd.service` (Linux). Unreachable here.
- **Uninstall**: `foundryd uninstall` removes the agent or the unit file and keeps the data directory. Unreachable here.

## How to get to it (user POV)

- `foundryd run` in a terminal, or started by the launchd agent or systemd unit that `foundryd install` writes.
- `foundryd status` in any terminal on the machine, from the shell whose `FOUNDRY_PORT` the daemon uses.
- `foundryd dashboard` in the same shell.
- `foundryd install` and `foundryd uninstall` as the user that will run the service (never root).

## Driving it

Preconditions:

- The app from the README's `Run the app`, launched. `RUN` is the run dir given to `launch.sh` and `ROOT` the checkout.
- Every command runs against that isolated stack, never the user's real daemon. In the shell: `. $RUN/state`, then define `fd`. It sets the variables the code reads: `FOUNDRY_HOME` (data directory), `FOUNDRY_PORT` (daemon port), `FOUNDRY_SECRETS=file` (a debug build then skips the macOS keychain), `FOUNDRY_TAILSCALE` (the stub `tailscale`), `FOUNDRY_GATEWAY_URL`, and `HOME`, `SHELL` and `PATH` pointing into the run dir:
  `fd() { env -u CLAUDE_CONFIG_DIR FOUNDRY_HOME="$DATA" FOUNDRY_PORT="$API_PORT" FOUNDRY_SECRETS=file FOUNDRY_TAILSCALE="$RUN/home/tailscale" FOUNDRY_GATEWAY_URL=http://gateway.invalid:8317 HOME="$RUN/home" SHELL=/bin/sh PATH="$RUN/home/bin:$PATH" "$ROOT/target/debug/foundryd" "$@"; }`
- A prefix such as `API_PORT=1 fd status` overrides one variable for that one call, because `fd` reads `$API_PORT` and `$DATA`.
- No project is named `fm-cli-daemon-session`.

- **Run.** `fd --version; ps -o args= -p $DAEMON_PID` prints this checkout's version and a line ending `foundryd run`. Then `API_PORT=abc fd run; echo "exit=$?"` prints `foundryd run: FOUNDRY_PORT is not a port number: abc` and `exit=1`. Then `fd run; echo "exit=$?"` (to be safe use a script version of `fd`, since `timeout 10 fd run` cannot call a shell function) prints `foundryd run: another daemon holds the lock $DATA/daemon.lock` and `exit=1`. The daemon from `launch.sh` still answers: `curl -s http://127.0.0.1:$API_PORT/api/machines` lists `fm-machine`.
- **Status.** `fd status; echo "exit=$?"`. Exit 0. One line `fm-machine  online  load <n>/core  memory <n> GB free  disk <n> GB free  <n> session(s)`, or `fm-machine  online  no sample yet` in the first seconds after launch. No `factory:` line, because no project's factory is on. The `<n>` comes from the machine's last sample, so it can trail the `  session …` lines by up to about 20 seconds. Sessions left by other work on the stack show as extra lines.
- **Status with a session.** In the UI, start a task named `fm-cli-daemon-session` (button `New task`, textbox `What should Claude work on?`, button `Start` in dialog `New task`). Run `fd status` a few times. The machine line ends `1 session`, and one new line `  session <id>  <state>  <model>` appears, `<state>` `idle` (the terminal is Ready) and `<model>` `opus`. Other states are `starting`, `working`, `waiting_for_you`, `finished`, `failed`, `stuck`, `unreachable`.
- **Status without a daemon.** `API_PORT=1 fd status; echo "exit=$?"` prints `foundryd status: no daemon is running on 127.0.0.1:1` and `exit=1`. `API_PORT=abc fd status` prints `foundryd status: FOUNDRY_PORT is not a port number: abc`.
- **Dashboard.** Shadow `open` with a stub in a temp dir: `S=$(mktemp -d); printf '#!/bin/sh\necho "$1" > %s/opened.txt\n' "$S" > "$S/open"; chmod +x "$S/open"`. Run `PATH="$S:$PATH" fd dashboard; echo "exit=$?"`. It prints `http://127.0.0.1:<API_PORT>/` and `exit=0`, and `cat $S/opened.txt` shows the same address. On Linux name the stub `xdg-open`.
- **Dashboard when the opener fails.** Make the stub `printf '#!/bin/sh\nexit 3\n' > "$S/open"`, then `PATH="$S:$PATH" fd dashboard; echo "exit=$?"` prints the address, then ``foundryd dashboard: `open http://127.0.0.1:<API_PORT>/` failed (exit status: 3); open it yourself`` and `exit=1`.
- **Dashboard without a daemon.** `rm -f "$S/opened.txt"; API_PORT=1 PATH="$S:$PATH" fd dashboard; echo "exit=$?"` prints `foundryd dashboard: no daemon is running on 127.0.0.1:1` and `exit=1`, and `$S/opened.txt` is not created.
- **Persistence.** Reload the UI, then `fd status` again. The machine line and the session lines are unchanged (the session is not tied to the browser).
- **Cleanup.** `rm -rf "$S"`. On the board (the home page, not the task page), click button `Archive fm-cli-daemon-session`, then button `Archive` in dialog `Archive fm-cli-daemon-session?`. Within about 20 seconds the machine line shows `0 sessions`.

## Gotchas

- `install` and `uninstall` are unreachable: unsafe, they touch the real login session. On macOS the plist path is built from `HOME`, so `fd` would write it under `$RUN/home/Library/LaunchAgents`, but `install` then runs `launchctl bootstrap gui/<uid>` and `uninstall` runs `launchctl bootout gui/<uid>/io.github.original-solutions.foundryd`, on the real user's launchd with the same label as the user's real agent. No variable keeps launchctl inside `HOME`. `install` also places binaries and a `current` link in the data directory. On Linux `install` only writes `<home>/foundryd.service` and prints the `sudo` lines to run, so it is safe there if the lines are not run; `uninstall` removes that file. Both refuse to run as root.
- `fd run` is a foreground process. It must fail on the lock; if it prints nothing and does not return, `DATA` is wrong: stop it with Ctrl-C (or run it under `timeout 10`, which needs `fd` saved as an executable script: `timeout` cannot run a shell function) and check `ps -o args= -p $DAEMON_PID` still shows the stack's daemon.
- `dashboard` opens the real default browser unless the stub is first on `PATH`. The stub only works because `fd` puts `$RUN/home/bin` first. Without it the command runs the real `open`.
- The machine line's count comes from the last machine sample and can disagree with the session lines for a few seconds. Sessions from other drives on the same stack also show.
- The state words `status` prints are the wire names, such as `waiting_for_you`, not the labels the UI shows.
- `status` prints a stderr line `foundryd status: the factory could not be read: …` and still exits 0 when the machines were read but `/api/factory` failed.
- Both `status` and `dashboard` read only `FOUNDRY_PORT` (loopback). They do not read `FOUNDRY_HOME`.
