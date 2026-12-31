# CLI: plugins

A person keeps a check, a program that looks at a pull request in review, on this machine by running `foundryd plugin add <folder>`. The machine's record then lists it. A script, a program a person writes to show a badge and facts for a run's events, is kept the same way, and `foundryd plugin new` and `foundryd plugin try` write one and run it once. No machine runs a check yet. A script that is turned on is started for the factory's events. No page turns one on yet: that is a route of the API.

Source: crates/foundryd/src/main.rs, crates/foundryd/src/scripts/command.rs, crates/foundryd/src/checks/package.rs, crates/foundryd/src/checks/folder.rs, crates/foundryd/src/checks/kept.rs, crates/foundryd/src/checks/watch.rs, crates/foundryd/src/scripts/manifest.rs, crates/foundryd/src/scripts/new.rs, crates/foundryd/src/scripts/trial.rs, crates/foundryd/src/scripts/run.rs, crates/foundryd/src/scripts/answer.rs, crates/foundryd/src/scripts/safe_mode.rs, crates/foundryd/src/scripts/starts.rs, crates/foundryd/src/script_runs/mod.rs, crates/foundryd/src/api/scripts.rs

## Sub-features

- **Add a check**: `foundryd plugin add <folder>` reads the folder's `plugin.json`, shows its name, version, digest, command, network use and secrets and what adding it agrees to, and copies the folder to `$FOUNDRY_HOME/plugins/<name>/<digest>/` after a yes. `--yes` answers yes without asking, for a check or a script.
- **Refused folder**: a wrong or missing field of `plugin.json` is named; a link that leaves the folder is refused, and so is anything that is not a file, a folder or a link.
- **List checks**: `foundryd plugin list` prints each kept check's name, version and digest, and whether each secret it names is set.
- **Set a check's secret**: `foundryd secret set plugin:<name>:<SECRET>` reads one line from stdin (see [cli-secrets](cli-secrets.md)).
- **Changed by hand**: a kept copy that no longer matches its digest is listed as not used, and leaves the machine's record.
- **Remove a check**: `foundryd plugin remove <name>` removes every kept version of a check and its secrets after a yes. `--yes` answers yes without asking, for a check or a script.
- **Write a script**: `foundryd plugin new <name>` writes the folder `<name>` with a `plugin.json` and a `main.py`.
- **Try a script**: `foundryd plugin try <folder>` really runs the script once, as you, on a sample event, and prints what each place would show, its settings page, its log and what is wrong with its answer. `--event`, `--action` and `--set <id>=<value>` choose the event, a button and a setting. It needs no daemon.
- **Keep a script**: `foundryd plugin add <folder>` on a folder whose `plugin.json` has `"kind": "script"` copies it, read-only, to `$FOUNDRY_HOME/scripts/<name>/<digest>/`. `list`, `remove` and `secret set` work as for a check. A script and a check cannot have the same name.
- **Turn a script on**: `POST /api/scripts/<name>/on` with the ids of its projects starts it for their events from then on. `/off`, `/values`, `/version` and `/projects/<id>` change it, `DELETE /api/scripts/<name>` takes it off the list, and `GET /api/scripts` shows its state, its starts, and each run's badges and facts.
- **A script's log**: `foundryd plugin log <name>` prints the last 20 starts of a script on this machine, each with what started it, its answer and its log.
- **Safe mode**: `foundryd plugin safe-mode on` stops every script on this machine at once, then on every machine of the fleet. `off` allows them again, each as it was.

## How to get to it (user POV)

- A shell on the machine that is to hold the check or the script, with the same `FOUNDRY_HOME` given to `install`. No page in the browser shows it.

## Driving it

Preconditions:

- The app from the README's `Run the app`, launched. `RUN` is the run dir given to `launch.sh` and `ROOT` the checkout.
- Every command runs through `fd`, defined in the README's `Run the app`. `$DATA` is the data directory.
- A check to add: `PKG=$RUN/fm-check; mkdir "$PKG"; echo '{"name":"fm-check","version":"1.0.0","contract":1,"stage":"review","run":["./check","--all"],"minutes":5,"network":true,"secrets":["FM_KEY"]}' > "$PKG/plugin.json"; printf '#!/bin/sh\nexit 0\n' > "$PKG/check"; chmod 755 "$PKG/check"`.
- `held` is `curl -s http://127.0.0.1:$API_PORT/api/state | python3 -c 'import json,sys; [print({k: m.get(k) for k in ("checks","checks_unable","scripts")}) for m in json.load(sys.stdin)["held"].values()]'`. The record follows a change within about 5 seconds.

- **Nothing kept.** `fd plugin list` prints `no checks are kept on this machine`.
- **Say no.** `echo n | fd plugin add "$PKG"; echo "exit=$?"` prints `name: fm-check`, `version: 1.0.0`, `digest: <64 hex characters>`, `command: "./check" "--all"`, `network: yes`, `secrets: FM_KEY`, then `This check is given the code, the issue's text and the secrets you set for it. What it finds is posted on the pull request, and it can put any of these there. It can also send them to anyone.` It asks `Keep this check on this machine? [y/N]`, then prints `foundryd plugin add: nothing was kept` and `exit=1`. `$DATA/plugins` does not exist.
- **Say yes.** `echo y | fd plugin add "$PKG"` ends with `fm-check 1.0.0 is kept as <digest>` and ``set FM_KEY with `foundryd secret set plugin:fm-check:FM_KEY` ``. With no restart, `held` lists `fm-check` with its version, digest, `minutes` 5, `network` true and secret `FM_KEY`, not set. On a machine whose sandbox cannot start, `checks_unable` says why.
- **Add it again.** `fd plugin add "$PKG"` asks nothing and prints `fm-check 1.0.0 is already kept as <digest>`.
- **Set its secret.** `printf 'fm-value\n' | fd secret set plugin:fm-check:FM_KEY` prints `foundryd secret set plugin:fm-check:FM_KEY: stored; no restart is needed`. `fd plugin list` prints `fm-check 1.0.0 <digest>` and `  FM_KEY: set`, and `held` has the secret with `set` true. `grep -c fm-value` on the daemon's log finds 0.
- **Changed by hand.** `echo '# changed' >> "$DATA"/plugins/fm-check/*/check`, then `fd plugin list` prints `fm-check <digest>` and `  not used: it changed since it was added`. `held` no longer lists it, and the daemon's log warns once. `fd plugin add --yes "$PKG"` puts it right.
- **A folder that cannot be read.** `mkdir -m 000 "$DATA/plugins/fm-dark"`, then `fd plugin list` prints `fm-dark` and `  not used: its folder cannot be read: Permission denied (os error 13)`. `held` still lists `fm-check`, and the daemon's log warns once. `echo y | fd plugin remove fm-dark` asks, then prints `fm-dark is removed`.
- **Refused contract.** In a copy of `$PKG` whose `contract` is 2, `fd plugin add` prints `foundryd plugin add: plugin.json: contract: must be 1, the only contract this foundryd runs` and exits 1.
- **Refused link.** In a copy of `$PKG` with `ln -s ../outside out`, `fd plugin add` prints `foundryd plugin add: "out" is a link that leaves the folder` and exits 1.
- **Persistence.** The kept copy is a folder under `$DATA/plugins/fm-check/` and the secret is in `$DATA/secrets.json`; both outlive the daemon.
- **Cleanup.** `echo y | fd plugin remove fm-check` prints `fm-check: 1 kept, 1 of its secrets set`, asks `Remove every version of it and its secrets? [y/N]`, and prints `fm-check is removed`. `held` lists no checks and `$DATA/secrets.json` has no `plugin:` name. Again, it prints `foundryd plugin remove: no check of that name, and no script, is kept on this machine` and exits 1. `rm -r "$PKG"`.

A script, from `cd "$RUN"`, with nothing kept:

- **Write one.** `fd plugin new fm-badge` prints `fm-badge/plugin.json says what the script is, and fm-badge/main.py is what runs.` and the two commands to run next.
- **Try it.** `fd plugin try fm-badge` prints `This script runs as you, with no sandbox. It can read and change anything you can. What it does outside Foundry is real.` and `Started once with a sample of build.pull_request.` Under `On the run's card:` it prints `[PR opened] good · fm-badge`, then the script's facts, its settings page with `Badge color: good (neutral, good, warn, bad)`, and its log with `a pull request opened: https://github.com/acme/shop/pull/57`. It exits 0, and `$DATA/scripts` does not exist.
- **Another event.** `fd plugin try fm-badge --event pull_request.merged` says that `plugin.json does not name pull_request.merged, so Foundry would not start it for one.` and heads the two places `Its badge, on its settings page, as a merged run has no card:` and `Its facts, on its settings page:`. The new script answers only `build.pull_request`, so the first reads `no change` and the second reads `no change to its facts` under `fm-badge`. With `--event nope` it names the twelve events and exits 1.
- **Say no, then yes.** `echo n | fd plugin add fm-badge` shows the name, version, digest, `command: "python3" "main.py"`, `secrets: none` and `This script runs as you, with no sandbox. It can read and change anything you can.`, asks `Keep this script on this machine? [y/N]`, and keeps nothing. After `echo y`, `fd plugin list` prints `scripts:` and `fm-badge 0.1.0 <digest>`, and with no restart `held` lists it under `scripts` with its whole manifest.
- **One name.** `fd plugin add --yes` on a check whose name is `fm-badge` prints `foundryd plugin add: a script named fm-badge is already kept on this machine, and a script and a check cannot have the same name` and exits 1.
- **Its secret.** Add `"secrets":["FM_KEY"]` to `fm-badge/plugin.json` and set its version to 2.0.0. `fd plugin try fm-badge` says `FM_KEY is not set: foundryd secret set plugin:fm-badge:FM_KEY`. After `fd plugin add --yes fm-badge` and `printf 'fm-value\n' | fd secret set plugin:fm-badge:FM_KEY`, `fd plugin list` prints both versions and `  FM_KEY: set`, `held` has the secret with `set` true, and `grep -c fm-value "$RUN/daemon.log"` finds 0.
- **Refused fields.** In a copy whose `minutes` is 31, `fd plugin add` prints `foundryd plugin add: plugin.json: minutes: must be a whole number from 1 to 30`. In one whose `kind` is `robot` it prints `foundryd plugin add: plugin.json: kind: must be "script", or left out for a check`. Both exit 1.
- **Changed by hand.** `chmod u+w` a kept `main.py` and append a line to it. `fd plugin list` prints `  not used: it changed since it was added` under it, `held` no longer lists it, and the daemon's log warns once.
- **Turn it on.** With `PROJECT` the id of `demo`, `curl -s -X POST -H 'content-type: application/json' -d "{\"projects\":[\"$PROJECT\"]}" http://127.0.0.1:$API_PORT/api/scripts/fm-badge/on` answers `{"given_up":0,"fell_back":[]}` once `GET /api/scripts` lists `fm-badge` under `held`, and that answer then has it under `scripts` with `"state":"on"`. An id of no project answers 404 and `no project <id> here`.
- **A wrong value.** `curl -s -X PUT -H 'content-type: application/json' -d '{"values":{"nope":1}}' http://127.0.0.1:$API_PORT/api/scripts/fm-badge/values` answers 422 and `has no setting nope in the script fm-badge`.
- **No start yet.** `fd plugin log fm-badge` prints `foundryd plugin log: no script of that name was started on this machine` and exits 1. A start needs a run of the factory, which this app cannot drive.
- **Safe mode.** `fd plugin safe-mode on` prints `scripts are stopped on this machine` and `scripts are stopped on every machine`, and `GET /api/scripts` has `"safe_mode":true`. `fd plugin safe-mode off` prints `scripts are allowed again on this machine` and `scripts are allowed again on every machine`. With the daemon stopped, `on` prints that the daemon did not answer and that the switch is kept, and exits 1.
- **Turn it off.** `POST /api/scripts/fm-badge/off`, then `DELETE /api/scripts/fm-badge`, each answer 200, and `GET /api/scripts` has no `scripts`.
- **Cleanup of the script.** `echo y | fd plugin remove fm-badge` prints `fm-badge: 2 kept, 1 of its secrets set`, asks, and prints `fm-badge is removed`. `held` lists no scripts, and `$DATA/secrets.json` has no `plugin:` name. `rm -r fm-badge`.

## Gotchas

- `plugin try` really runs the script, with your own access to the machine.
- `plugin list` prints the headings `checks:` and `scripts:` only once a script is kept.
- The digest covers modes, so `chmod` on one file of the folder makes another version of the check, kept beside the first.
- A machine that keeps no checks has neither `checks` nor `checks_unable` in its record, as one from before this feature. When `$DATA/plugins` cannot be read, a record that listed checks still lists them, and one that listed none has `checks_unable` reading `the checks this machine keeps cannot be read`. The daemon's log warns once, and says once when they can be read again.
- On a Mac a check can be added and listed, and `checks_unable` reads `checks run on Linux only`.
- The names `review-gate` and `council` are refused, since they are Foundry's own reviewers.
