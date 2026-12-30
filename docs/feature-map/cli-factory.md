# CLI: factory

A user writes every factory run the machine holds into a folder with `foundryd factory export <dir>`, in the layout the runner's `retro` reads. A user starts a repo's `.dw/config.yml` from the one `foundryd factory init --login <login> --gate <command>` prints, and checks that one loads with `foundryd factory check [<file>]`. A hidden command, `foundryd review-round <request>`, is what a factory run calls to run one review round.

Source: crates/foundryd/src/main.rs, crates/foundryd/src/factory/ledger/export.rs, crates/foundryd/src/factory/config.rs, crates/foundryd/src/workspaces/review.rs

## Sub-features

- **Export**: `foundryd factory export <dir>` makes `<dir>/runs/` and writes one file `<run>.jsonl` there for each run the machine's store holds, each line one event. It prints `foundryd factory export: <n> run(s) written to <dir>/runs`.
- **Export with no runs**: a machine with no runs writes an empty `<dir>/runs/` and prints `foundryd factory export: 0 runs written to <dir>/runs`.
- **Export with no store**: a data directory with no `store.sqlite` also gives `0 runs`, and no store is made.
- **Init**: `foundryd factory init --login <login> --gate <command>` prints a starter `.dw/config.yml` to stdout and writes no file: `instructors` holds only `<login>`, `base` is `main` unless `--base <branch>` names another, `provision` is empty, `gate` holds each `--gate` in the order given, `limits` has only `gate_retries: 2`, and `autonomy` is `pr`. `factory check` accepts it. A missing `--login` or `--gate`, or an empty value, is clap's error naming the flag, exit 2.
- **Check**: `foundryd factory check [<file>]` loads `.dw/config.yml`, or the file named, with the loader the factory uses. Each problem prints as `<file>: <field>: <message>`, or `<file>: <message>` for the whole file, and the check exits 1. A file it cannot read prints `<file>: cannot be read` and exits 1. `factory.owner` prints `note: factory.owner: is ignored; the lease decides which machine acts`, `factory.arbiter` prints `note: factory.arbiter: is ignored; turn rulings on in Settings → Director`, and a merge setting the factory will not act on prints a `note: ` line too. So does each workflow of the repo the file is in whose push trigger matches a `foundry-queue-build/` branch: `note: .github/workflows/<file>: runs on a push to a foundry-queue-build/ branch; this build makes none, so leave those branches out only while a machine on an older build can coordinate the fleet`. The merge queue of this build makes no branch, so the note matters only while a machine on an older build can coordinate the fleet: that build makes each candidate on such a short-lived branch, and a workflow that runs there runs on a commit nothing checks. With such a machine in the fleet, narrow that workflow's push trigger before the project's queue is on. A bare `on: push`, `branches: ['**']`, or a `branches-ignore` that leaves the branch in each give the note; a file with no repo around it gives none. Notes leave the exit code as it is.
- **Review round**: `foundryd review-round <request>`, run inside a workspace, reads the JSON request, makes a review branch, runs the review, posts it to the pull request and writes `.factory/review-result.txt`. Unreachable here.
- **Review request refusal**: a request that cannot be read or is not valid stops before any step and exits 2.

## How to get to it (user POV)

- `foundryd factory export <dir>` in a terminal, to feed the runner's `retro`.
- `foundryd factory init --login <login> --gate '<test command>' > .dw/config.yml` from a repo's root, as `docs/install.md` shows, then commit the file yourself.
- `foundryd factory check` from a repo's root, or `foundryd factory check <file>`, as `docs/install.md` shows.
- `foundryd review-round <request>` is hidden from `foundryd --help` and from every doc. The factory's gate session runs it in a workspace with a request file; a user does not type it.

## Driving it

Preconditions:

- The app from the README's `Run the app`, launched. `RUN` is the run dir given to `launch.sh` and `ROOT` the checkout. The factory is off for `demo` and no run exists.
- Every command runs through `fd`, defined in the README's `Run the app`. Its `FOUNDRY_HOME` is where `export` finds `store.sqlite`.
- A prefix such as `DATA="$RUN/fm-cli-factory-nodata" fd …` overrides the data directory for one call, because `fd` reads `$DATA`.
- `$RUN/fm-cli-factory-out`, `$RUN/fm-cli-factory-nodata`, `$RUN/fm-cli-factory-nostore-out`, `$RUN/fm-cli-factory-rr` and `$RUN/fm-cli-factory-init` do not exist.

- **Export with no runs.** `fd factory export "$RUN/fm-cli-factory-out"; echo "exit=$?"` prints `foundryd factory export: 0 runs written to $RUN/fm-cli-factory-out/runs` and `exit=0`. `ls -A "$RUN/fm-cli-factory-out/runs" | wc -l` is `0`.
- **Export with no store.** `DATA="$RUN/fm-cli-factory-nodata" fd factory export "$RUN/fm-cli-factory-nostore-out"; echo "exit=$?"` prints `foundryd factory export: 0 runs written to $RUN/fm-cli-factory-nostore-out/runs` and `exit=0`. `ls "$RUN/fm-cli-factory-nodata"` fails: no store, and not even the directory, was made.
- **Init.** `mkdir "$RUN/fm-cli-factory-init" && cd "$RUN/fm-cli-factory-init" && fd factory init --login octo --gate 'cargo test' --gate 'echo "a: #b"' > config.yml; echo "exit=$?"` prints `exit=0`, and `config.yml` holds `factory:` with `instructors:` `- octo`, `base: main`, `provision: []`, `gate:` `- cargo test` and `- 'echo "a: #b"'`, `limits:` `gate_retries: 2`, and `autonomy: pr`. `fd factory check config.yml; echo "exit=$?"` prints only `exit=0`, and `ls -A` shows only `config.yml`. `fd factory init --login octo --gate 'cargo test' --base trunk | grep base` prints `  base: trunk`. `fd factory init --gate 'cargo test'; echo "exit=$?"` prints `error: the following required arguments were not provided:` then `  --login <LOGIN>`, and `exit=2`; `fd factory init --login octo` names `  --gate <GATE>` the same way, and `fd factory init --login octo --gate=` prints `error: a value is required for '--gate <GATE>' but none was supplied`, each with `exit=2`. `cd "$RUN"` after.
- **Review request refusal.** `mkdir "$RUN/fm-cli-factory-rr" && cd "$RUN/fm-cli-factory-rr" && fd review-round missing.json; echo "exit=$?"` prints `foundryd review-round: the request cannot be read: No such file or directory (os error 2)` and `exit=2`. Then `printf '{"repo":"o/r","pr":1,"issue":1,"attempt":1,"k":1,"base":"main","head":"nothex","title":"t","body":"b","login":"x","checkout":"/tmp","out":".factory/out"}' > req.json; fd review-round req.json; echo "exit=$?"` prints `foundryd review-round: the request's head is not a commit id` and `exit=2`. `ls -A` shows `.factory` and `req.json`, and `.factory` is empty, with no `review-result.txt`. A request that is not JSON (`echo '{bad' > bad.json; fd review-round bad.json`) prints `foundryd review-round: the request does not parse: key must be a string at line 1 column 2` and `exit=2`.
- **Persistence.** Run the first export command again into the same folder. It prints the same line and `exit=0`, and the folder is unchanged. `fd status` still prints the `fm-machine` line first (`online`), so the export left the daemon alone.
- **Cleanup.** `cd "$RUN"; rm -rf fm-cli-factory-out fm-cli-factory-nostore-out fm-cli-factory-rr fm-cli-factory-init`. `fm-cli-factory-nodata` was never made. `ls "$RUN"` shows none of them.

## Gotchas

- Export with runs is unreachable: runs exist only after a project's factory is turned on and claims a `factory:ready` GitHub issue, which needs a GitHub token. With runs, each file is `runs/<owner>__<repo>__<N>__<attempt>.jsonl`, and `<n> run` is singular for exactly one. Files in `runs/` that are not a run of this store are left as they are.
- `init` reads nothing but its flags: no network, no secret, no file, and not the data directory, so it needs no daemon. A value YAML would read as something else, such as `true`, `-x` or `a # b`, is quoted so the loader reads back the same string. A `--gate` value that starts with `-` takes the `--gate=-x` form, or clap reads it as a flag.
- `export` opens the store the way the daemon does, so it is safe while the daemon runs and writes nothing to the store. A store from an older build is brought up to this build's schema.
- A run that is part-written is not a half file: each file is written whole beside its place and moved in.
- `review-round` is unreachable past its request checks: after them it needs `git` on a PR checkout with `origin/<base>`, `python3` running the review tool, a model through the gateway, and `gh`/GitHub to post to the pull request. Its exit code says where it ended (`0` done, `2` not started, `3` diff failed, `4` state failed, `5` branch failed, `6` review failed, `7` post failed, `8` timed out, `9` write failed, `10` open findings, `11` incomplete, `12` handed off, `13` `.review.md` changed, `14` no change since the last open findings, `15` head moved while posting).
- `review-round` works in the current directory: it makes `.factory/` there before it reads the request, so run it in a scratch folder. The request path is read relative to the directory. A request's `head` must be a 40-character lower-case hex commit, `out` a folder inside `.factory`, and `checkout` an absolute path without `:`.
- `review-round` forks a watchdog that kills the review's process group if the command dies. The watchdog is forked before the request is read, so even a refusal starts it; it exits at once when the command ends.
