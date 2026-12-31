# CLI: plugins

A person keeps a check, a program that looks at a pull request in review, on this machine by running `foundryd plugin add <folder>`. The machine's record then lists it. No machine runs a check yet.

Source: crates/foundryd/src/main.rs, crates/foundryd/src/scripts/command.rs, crates/foundryd/src/checks/package.rs, crates/foundryd/src/checks/folder.rs, crates/foundryd/src/checks/kept.rs, crates/foundryd/src/checks/watch.rs

## Sub-features

- **Add a check**: `foundryd plugin add <folder>` reads the folder's `plugin.json`, shows its name, version, digest, command, network use and secrets and what adding it agrees to, and copies the folder to `$FOUNDRY_HOME/plugins/<name>/<digest>/` after a yes. `--yes` answers for a script.
- **Refused folder**: a wrong or missing field of `plugin.json` is named; a link that leaves the folder is refused, and so is anything that is not a file, a folder or a link.
- **List checks**: `foundryd plugin list` prints each kept check's name, version and digest, and whether each secret it names is set.
- **Set a check's secret**: `foundryd secret set plugin:<name>:<SECRET>` reads one line from stdin (see [cli-secrets](cli-secrets.md)).
- **Changed by hand**: a kept copy that no longer matches its digest is listed as not used, and leaves the machine's record.
- **Remove a check**: `foundryd plugin remove <name>` removes every kept version of a check and its secrets after a yes. `--yes` answers for a script.

## How to get to it (user POV)

- A shell on the machine that is to hold the check, with the same `FOUNDRY_HOME` given to `install`. No page in the browser shows it.

## Driving it

Preconditions:

- The app from the README's `Run the app`, launched. `RUN` is the run dir given to `launch.sh` and `ROOT` the checkout.
- Every command runs through `fd`, defined in the README's `Run the app`. `$DATA` is the data directory.
- A check to add: `PKG=$RUN/fm-check; mkdir "$PKG"; echo '{"name":"fm-check","version":"1.0.0","contract":1,"stage":"review","run":["./check","--all"],"minutes":5,"network":true,"secrets":["FM_KEY"]}' > "$PKG/plugin.json"; printf '#!/bin/sh\nexit 0\n' > "$PKG/check"; chmod 755 "$PKG/check"`.
- `held` is `curl -s http://127.0.0.1:$API_PORT/api/state | python3 -c 'import json,sys; [print({k: m.get(k) for k in ("checks","checks_unable")}) for m in json.load(sys.stdin)["held"].values()]'`. The record follows a change within about 5 seconds.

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
- **Cleanup.** `echo y | fd plugin remove fm-check` prints `fm-check: 1 kept, 1 of its secrets set`, asks `Remove every version of it and its secrets? [y/N]`, and prints `fm-check is removed`. `held` lists no checks and `$DATA/secrets.json` has no `plugin:` name. Again, it prints `foundryd plugin remove: no check of that name is kept on this machine` and exits 1. `rm -r "$PKG"`.

## Gotchas

- The digest covers modes, so `chmod` on one file of the folder makes another version of the check, kept beside the first.
- A machine that keeps no checks has neither `checks` nor `checks_unable` in its record, as one from before this feature. When `$DATA/plugins` cannot be read, a record that listed checks still lists them, and one that listed none has `checks_unable` reading `the checks this machine keeps cannot be read`. The daemon's log warns once, and says once when they can be read again.
- On a Mac a check can be added and listed, and `checks_unable` reads `checks run on Linux only`.
- The names `review-gate` and `council` are refused, since they are Foundry's own reviewers.
