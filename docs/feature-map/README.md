# Foundry feature map

Behaviour-level inventory of Foundry's web UI and `foundryd` commands. Agents read the file for the area they are changing or verifying.

## Run the app

- **Launch:** `docs/feature-map/launch.sh <checkout> <run-dir>`. It builds `foundryd`, `foundry-holder`, `foundry-fake-agent` and the web UI from `<checkout>`, then starts an isolated daemon and `vite preview` the same way `web/e2e/global-setup.ts` does. It writes the ports, PIDs and data dir to `<run-dir>/state` as each process starts. Ready when it prints `UI=http://localhost:<port>` and exits 0. If the daemon or the UI never answers, or adding the project fails, it prints the tail of `<run-dir>/daemon.log` or `<run-dir>/ui.log`, stops what it started, deletes the data dir and exits non-zero. It drops a factory session's git and token variables (`FOUNDRY_GIT_TOKEN`, `GH_TOKEN`, `GITHUB_TOKEN`, `GIT_ASKPASS`, `GIT_ALLOW_PROTOCOL`, `GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_0`, `GIT_CONFIG_VALUE_0`) from everything it starts, so it also runs inside a build session.
- **Fresh app:** `FOUNDRY_E2E_FRESH=1 docs/feature-map/launch.sh <checkout> <run-dir>` starts the app a new user sees, the same way `web/e2e/global-setup.ts` does for `web/playwright.fresh.config.ts`. It adds no project, sets no `FOUNDRY_GATEWAY_URL` and stores no `gateway` secret, so the home page is the `Getting started` list and `/api/attention` lists `claude_logged_out`. Its `claude` signs in from Settings → AI accounts → Add account → Open terminal as `first-run@example.com` on the Pro plan. It also runs `web/e2e/github-stand-in.mjs`, a GitHub of its own with login `first-run` and three repos, and points the daemon's GitHub reads at it with `FOUNDRY_GITHUB_API`, which only a debug build reads. Its log is `<run-dir>/github.log`, and its PID is `GITHUB_PID` in `<run-dir>/state`. `env` reads its `-u` options only before the first `NAME=VALUE`, so the fresh app's `fd` drops `FOUNDRY_GATEWAY_URL=http://gateway.invalid:8317` and adds `-u FOUNDRY_GATEWAY_URL` with the other `-u` options at the start:
  `fd() { env -u CLAUDE_CONFIG_DIR -u FOUNDRY_GATEWAY_URL -u FOUNDRY_GIT_TOKEN -u GH_TOKEN -u GITHUB_TOKEN -u GIT_ASKPASS -u GIT_ALLOW_PROTOCOL -u GIT_CONFIG_COUNT -u GIT_CONFIG_KEY_0 -u GIT_CONFIG_VALUE_0 FOUNDRY_HOME="$DATA" FOUNDRY_PORT="$API_PORT" FOUNDRY_SECRETS=file FOUNDRY_TAILSCALE="$RUN/home/tailscale" HOME="$RUN/home" SHELL=/bin/sh PATH="$RUN/home/bin:$PATH" "$ROOT/target/debug/foundryd" "$@"; }`
- **Sign in:** none. The UI talks to the daemon with no login.
- **Data:** each launch starts empty: one machine `fm-machine`, one project `demo` backed by a local bare repo under `<run-dir>/home/remote`, unless `FOUNDRY_E2E_FRESH=1` (see Fresh app), which adds no project. `claude` is `foundry-fake-agent`: a session prints `fake agent ready`, takes its first prompt, shows `PROMPT="<text>"` and goes `Ready`. `codex` is a stub that answers `--version`, `login` and `login status` and fails anything else, so `fm-machine` reports Codex with no models whether or not the host has it. `login` stores an empty sign-in, so a Codex sign-in works, but no Codex session does. `agy` is `foundry-fake-agent agy`: it reports version `1.6.4` and three models, starts signed out, and is signed in by hand as [settings-accounts](settings-accounts.md) says. `grok` is `foundry-fake-agent grok`: it reports version `1.0.116`, a session of it prints `fake grok ready`, and `fm-machine` has no Grok account until one is added. Disposable: `stop.sh` deletes it all.
- **Doctor:** `. <run-dir>/state`, then `curl -s http://127.0.0.1:$API_PORT/api/machines` lists only `fm-machine`, `curl -o /dev/null -w '%{http_code}' $UI/` answers `200`, and `ps -o args= -p $DAEMON_PID` shows `<checkout>/target/debug/foundryd run`. Model calls go to `http://gateway.invalid:8317`, unless `FOUNDRY_E2E_FRESH=1` (see Fresh app), which sets no gateway; either way `claude`, `agy` and `grok` are `foundry-fake-agent`, which makes no model call, and there is no GitHub token but the one the fresh app's stand-in gives, which only the stand-in takes, so nothing leaves the machine.
- **Cleanup:** `"$PWCLI" close`, then `docs/feature-map/stop.sh <run-dir>`. It closes the terminals through the API, stops the daemon, the preview and the fresh app's GitHub stand-in by PID, and deletes the data dir.
- **CLI:** every `foundryd` command in these files runs against this isolated stack, never the user's real daemon, through the shell function `fd`. Set `RUN` to the run dir and `ROOT` to the checkout, run `. $RUN/state`, then define it:
  `fd() { env -u CLAUDE_CONFIG_DIR -u FOUNDRY_GIT_TOKEN -u GH_TOKEN -u GITHUB_TOKEN -u GIT_ASKPASS -u GIT_ALLOW_PROTOCOL -u GIT_CONFIG_COUNT -u GIT_CONFIG_KEY_0 -u GIT_CONFIG_VALUE_0 FOUNDRY_HOME="$DATA" FOUNDRY_PORT="$API_PORT" FOUNDRY_SECRETS=file FOUNDRY_TAILSCALE="$RUN/home/tailscale" FOUNDRY_GATEWAY_URL=http://gateway.invalid:8317 HOME="$RUN/home" SHELL=/bin/sh PATH="$RUN/home/bin:$PATH" "$ROOT/target/debug/foundryd" "$@"; }`
  It sets the variables the code reads: `FOUNDRY_HOME` (the data directory), `FOUNDRY_PORT` (the daemon port), `FOUNDRY_SECRETS=file` (a debug build then skips the macOS keychain, so nothing reaches the real keychain), `FOUNDRY_TAILSCALE` (the stub `tailscale`), `FOUNDRY_GATEWAY_URL`, and `HOME`, `SHELL` and `PATH` pointing into the run dir. It reads `$API_PORT` and `$DATA` at each call, so a prefix such as `API_PORT=1 fd status` overrides one for that call.
- **Drive with:** the `playwright` skill's `playwright-cli` wrapper. Commands here call it as `"$PWCLI"`: set `PWCLI` to that wrapper's path, the skill's `scripts/playwright_cli.sh`, as the skill does. Start it from a directory holding `.playwright/cli.config.json` with `{"browser":{"launchOptions":{"args":["--disable-webgl"]}}}`.

## Conventions

- Handles: role and accessible name, as the accessibility snapshot shows them. `playwright-cli` takes Playwright selectors such as `'role=dialog[name="New task"] >> role=button[name="Start"]'`.
- Terminal text: with WebGL off, read it from `.xterm-rows` (`"$PWCLI" eval '[...document.querySelectorAll(".xterm-rows")].map(e=>e.innerText).join("\n")'`). With WebGL on, the terminal is a canvas and has no text to read.
- Name every task and record `fm-<area>-<step>`.
- A plain launch, without `FOUNDRY_E2E_FRESH=1`, lists no fleet alert: its gateway has a URL and no `gateway-management` key, which Foundry takes as a gateway that is not CLIProxyAPI, so `curl -s $API/api/attention` answers `{"items":[]}`. Match link `Flow` by prefix, since what needs you is counted in its name, and scope top-bar controls to role `banner`.
- Not drivable here: anything needing GitHub, a second machine, Vims, the factory or a real Claude.

## Index

### Start and follow work

- [new-task](new-task.md): start a task from the first-run screen, the dialog or the jump palette, and add a session or shell to a workspace.
- [flow](flow.md): the home page's slots strip, five columns of cards, peek and keys, and the jump palette.
- [terminal](terminal.md): type into a session or shell, read its changes and steps, split, end, clear and archive.
- [director](director.md): read what the Director drafted, ruled and summed up, write to it, and save the learnings it proposes.

### Fleet

- [machines](machines.md): each machine's health, room, storage and utilisation.

### Settings

- [settings-projects](settings-projects.md): set the defaults for all projects, override them per project, add, rename and remove projects, and open a project to see its runs.
- [settings-factory](settings-factory.md): set how the factory claims, which model and effort it uses, how many runs and gates at once, and how often it looks.
- [settings-director](settings-director.md): pause the Director, the kinds it may answer, rulings on disputed findings, how many answers it gives an issue, and each project's learnings.
- [settings-council](settings-council.md): the seats that review each pull request, and each one's lens, agent, model and effort.
- [settings-schedules](settings-schedules.md): list, pause, resume, run now, edit and remove scheduled tasks.
- [settings-skills](settings-skills.md): every machine's hub skills: find a skill, copy its command, and review lessons.
- [settings-machines](settings-machines.md): add a machine, set the coordinator order, rename, limit and pause a machine, and keep its GitHub logins and keys.
- [settings-accounts](settings-accounts.md): the model and effort new sessions start with, signing Claude, Codex and Grok accounts in on a machine, a machine's Antigravity sign-in, and a machine's model gateway switch.
- [settings-credentials](settings-credentials.md): each GitHub account, the machines that hold its token, and one token given to many machines.
- [settings-integrations](settings-integrations.md): the Plugins page with Director, Council and Vims as built in, and Vims's login, vCPU limit and relay.
- [settings-browser](settings-browser.md): this browser's notification switches, theme and keyboard list, the page When nobody is watching, and Labs experiments.

### Commands

- [cli-daemon](cli-daemon.md): `foundryd run`, `status`, `dashboard`, `install` and `uninstall`.
- [cli-join](cli-join.md): `foundryd join <address> <code>` adds this machine to a fleet.
- [cli-secrets](cli-secrets.md): `foundryd secret set`, `foundryd secret clear` and `foundryd github default` keep keys and GitHub logins on this machine, and `foundryd keys show` prints its identity line for the gateway's issuer.
- [cli-plugins](cli-plugins.md): `foundryd plugin add`, `list` and `remove` keep the checks and scripts a person allows on this machine, `foundryd plugin new` and `foundryd plugin try` write a script and run it once, and `foundryd secret set plugin:<name>:<SECRET>` gives one its secret.
- [cli-factory](cli-factory.md): `foundryd factory export` writes this machine's runs to a folder, `foundryd factory init` prints a starter `.dw/config.yml` and `foundryd factory check` checks one loads; the hidden `foundryd review-round` runs one review round.
- [cli-tracker](cli-tracker.md): `foundryd tracker check <address>` checks that a ticket tracker keeps the seven promises of Foundry's tracker contract.
