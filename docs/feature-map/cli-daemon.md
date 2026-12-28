# CLI: daemon

A user runs the daemon, reads its state from the terminal, opens its UI in the browser, and installs or removes it as a launchd agent or systemd unit.

Source: crates/foundryd/src/main.rs, crates/foundryd/src/daemon.rs, crates/foundryd/src/status.rs, crates/foundryd/src/dashboard.rs, crates/foundryd/src/service.rs

## Sub-features

- **Run**: `foundryd run` starts the daemon in the foreground on `FOUNDRY_PORT` (default 7433) with the data directory `FOUNDRY_HOME` (default `~/.local/share/foundry`). A second `run` on the same data directory is refused, and so is a `FOUNDRY_GATEWAY_KEYS` other than `issued`, `issued-or-static` or `static` (unset or empty means `static`). Before its runtime starts it raises its soft open-file limit to 10240, or to the hard limit when that is lower, never lowers a higher one, and logs `raised the open-file limit from <soft> to <target>` at info.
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
- Every command runs through `fd`, defined in the README's `Run the app`. A prefix such as `API_PORT=1 fd status` overrides the port for that one call.
- No project is named `fm-cli-daemon-session`.

- **Run.** `fd --version; ps -o args= -p $DAEMON_PID` prints this checkout's version and a line ending `foundryd run`. Then `API_PORT=abc fd run; echo "exit=$?"` prints `foundryd run: FOUNDRY_PORT is not a port number: abc` and `exit=1`. Then `fd run; echo "exit=$?"` (to be safe use a script version of `fd`, since `timeout 10 fd run` cannot call a shell function) prints `foundryd run: another daemon holds the lock $DATA/daemon.lock` and `exit=1`. The daemon from `launch.sh` still answers: `curl -s http://127.0.0.1:$API_PORT/api/machines` lists `fm-machine`.
- **Open-file limit.** Launch the stack from a shell with a lower soft limit: `(ulimit -Sn 1024; docs/feature-map/launch.sh "$ROOT" "$RUN")`. `grep 'open-file' $RUN/daemon.log` prints one line ending `raised the open-file limit from 1024 to 10240`, and on Linux `grep 'Max open files' /proc/$DAEMON_PID/limits` shows a soft limit of `10240` and the hard limit unchanged. Launched without the `ulimit`, from a soft limit already at 10240 or above, the log has no such line.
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
- The open-file limit step was driven on Linux only. Under launchd, whose default soft limit is 256, the check is owed: after a build with the raise starts under launchd on a Mac, `grep "raised the open-file limit from 256 to 10240" ~/Library/Logs/foundry/foundryd.log` prints a line. A person runs it on a Mac with the agent installed (#1577).
- `fd run` is a foreground process. It must fail on the lock; if it prints nothing and does not return, `DATA` is wrong: stop it with Ctrl-C (or run it under `timeout 10`, which needs `fd` saved as an executable script: `timeout` cannot run a shell function) and check `ps -o args= -p $DAEMON_PID` still shows the stack's daemon.
- `dashboard` opens the real default browser unless the stub is first on `PATH`. The stub wins because the step puts `$S` first on `PATH` (`$RUN/home/bin` only holds `claude`). Without it the command runs the first `open` on `PATH`, which may be the real one.
- The machine line's count comes from the last machine sample and can disagree with the session lines for a few seconds. Sessions from other drives on the same stack also show.
- The state words `status` prints are the wire names, such as `waiting_for_you`, not the labels the UI shows.
- `status` prints a stderr line `foundryd status: the factory could not be read: …` and still exits 0 when the machines were read but `/api/factory` failed.
- Both `status` and `dashboard` read only `FOUNDRY_PORT` (loopback). They do not read `FOUNDRY_HOME`.
