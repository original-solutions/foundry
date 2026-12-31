# CLI: tracker

A ticket tracker's team checks that their tracker keeps the seven promises of Foundry's tracker contract with `foundryd tracker check <address>`. The command makes real calls to the tracker, and tells a person what to press, edit or write when a token may not do it. `docs/guide/trackers.md` holds the contract.

Source: crates/foundryd/src/main.rs, crates/foundryd/src/factory/tracker/command.rs, crates/foundryd/src/factory/tracker/check.rs, crates/foundryd/src/factory/tracker/acts.rs, crates/foundryd/src/factory/tracker/report.rs

## Sub-features

- **What it needs**: the command first prints `This check reads and changes a real tracker. It needs:` and a list: a scope for testing, two open tickets, a token, and the people who have to act.
- **Refused command**: a missing `--scope`, fewer or more than two `--ticket`, an address that is not `https://`, or a token file that cannot be read gives one line that starts with `foundryd tracker check: ` and exit 2. Nothing is sent. `http://` is accepted only for this computer's own address.
- **Asks a person**: a line that starts with `DO     ` says what to do on which ticket. The check waits up to 15 minutes until the tracker shows it.
- **Verdict**: one `PASS  <n>. ` or `FAIL  <n>. ` line for each promise. `Not checked: `, `Left behind: ` and `The check stopped: ` lines follow when there is something to say. Exit 0 when every promise was kept and nothing was left behind, else 1.
- **Interrupt**: Ctrl-C, SIGTERM or SIGHUP releases the claims and removes the two connections, for up to 4 minutes, and exits 1. A second Ctrl-C or SIGTERM ends the command at once and says which tickets may still be claimed. A repeated SIGHUP does not end it.

## How to get to it (user POV)

- `foundryd tracker check <address> --scope <id> --ticket <key> --ticket <key> --token-file <file>` in a terminal, as `docs/guide/trackers.md` shows. Without `--token-file` the token is read from standard input.

## Driving it

Preconditions:

- `$ROOT/target/debug/foundryd` is built from your checkout. No daemon has to run: the command reads no data directory. The steps need `RUN`, `ROOT`, `DATA` and `API_PORT` set only because `fd`, defined in the README's `Run the app`, reads them.
- `mkdir "$RUN/fm-cli-tracker" && cd "$RUN/fm-cli-tracker" && echo not-a-token > token`.
- Each step below shows the last line. The list of what the check needs comes before it.

- **No scope.** `fd tracker check https://tracker.example.com/api; echo "exit=$?"` ends with `foundryd tracker check: name a scope made for testing, --scope` and `exit=2`.
- **One ticket.** `fd tracker check https://tracker.example.com/api --scope s-1 --ticket ISS-1; echo "exit=$?"` ends with `foundryd tracker check: name two tickets, --ticket <KEY> --ticket <KEY>` and `exit=2`.
- **Not https.** `fd tracker check http://tracker.example.com/api --scope s-1 --ticket ISS-1 --ticket ISS-2 --token-file token; echo "exit=$?"` ends with `foundryd tracker check: the address must start with https://` and `exit=2`.
- **No token file.** `fd tracker check https://tracker.example.com/api --scope s-1 --ticket ISS-1 --ticket ISS-2 --token-file missing; echo "exit=$?"` ends with `foundryd tracker check: the token file cannot be opened: entity not found` and `exit=2`.
- **No tracker there.** `fd tracker check http://127.0.0.1:9 --scope s-1 --ticket ISS-1 --ticket ISS-2 --token-file token; echo "exit=$?"` prints seven `FAIL` lines at once, then `The check stopped: GET /: the tracker could not be reached: connection refused` and `exit=1`.
- **A whole check.** `(cd "$ROOT" && cargo nextest run -p foundryd --locked --test tracker -E 'test(/^command::/)')` runs the built command against a tracker in memory, with the test as the person. It covers a pass, a broken promise, a token on standard input, a signal and a second signal.
- **Persistence.** `ls "$DATA"` is the same before and after: the command writes nothing on this machine.
- **Cleanup.** `cd "$RUN"; rm -r fm-cli-tracker`.

## Gotchas

- The tracker in memory lives in the tests and has no command of its own, so a pass is driven through the test target or against a real tracker.
- The order of the two `--ticket` flags matters: the first ticket may not wait for any open ticket, the second may wait only for the first.
- A tracker that answers `429` or `500` to `599`, or stops answering, is asked again for up to 2 minutes a call, or within the 4 minutes of the clean-up at the end, so the command can look idle for that long. Only an address where nothing listens is said at once.
- A real check closes both tickets. Name tickets nobody needs.
