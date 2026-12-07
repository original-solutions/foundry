# Foundry feature map

Behaviour-level inventory of Foundry's web UI and `foundryd` commands. Agents read the file for the area they are changing or verifying.

## Run the app

- **Launch:** `docs/feature-map/launch.sh <checkout> <run-dir>`. It builds `foundryd`, `foundry-holder`, `foundry-fake-agent` and the web UI from `<checkout>`, then starts an isolated daemon and `vite preview` the same way `web/e2e/global-setup.ts` does. It writes the ports, PIDs and data dir to `<run-dir>/state` as each process starts. Ready when it prints `UI=http://localhost:<port>` and exits 0. If the daemon or the UI never answers, or adding the project fails, it prints the tail of `<run-dir>/daemon.log` or `<run-dir>/ui.log`, stops what it started, deletes the data dir and exits non-zero.
- **Sign in:** none. The UI talks to the daemon with no login.
- **Data:** each launch starts empty: one machine `fm-machine`, one project `demo` backed by a local bare repo under `<run-dir>/home/remote`. `claude` is `foundry-fake-agent`: a session prints `fake agent ready`, takes its first prompt, shows `PROMPT="<text>"` and goes `Ready`. Disposable: `stop.sh` deletes it all.
- **Doctor:** `. <run-dir>/state`, then `curl -s http://127.0.0.1:$API_PORT/api/machines` lists only `fm-machine`, `curl -o /dev/null -w '%{http_code}' $UI/` answers `200`, and `ps -o args= -p $DAEMON_PID` shows `<checkout>/target/debug/foundryd run`. Model calls go to `http://gateway.invalid:8317` and there is no GitHub token, so nothing leaves the machine.
- **Cleanup:** `"$PWCLI" close`, then `docs/feature-map/stop.sh <run-dir>`. It closes the terminals through the API, stops the daemon and preview by PID, and deletes the data dir.
- **Drive with:** the `playwright` skill's `playwright-cli` wrapper. Commands here call it as `"$PWCLI"`: set `PWCLI` to that wrapper's path, the skill's `scripts/playwright_cli.sh`, as the skill does. Start it from a directory holding `.playwright/cli.config.json` with `{"browser":{"launchOptions":{"args":["--disable-webgl"]}}}`.

## Conventions

- Handles: role and accessible name, as the accessibility snapshot shows them. `playwright-cli` takes Playwright selectors such as `'role=dialog[name="New task"] >> role=button[name="Start"]'`.
- Terminal text: with WebGL off, read it from `.xterm-rows` (`"$PWCLI" eval '[...document.querySelectorAll(".xterm-rows")].map(e=>e.innerText).join("\n")'`). With WebGL on, the terminal is a canvas and has no text to read.
- Name every task and record `fm-<area>-<step>`.
- The fresh app always shows one fleet alert, `The gateway cannot be checked: the secret gateway-management is not set`. It adds region `Needs you` to the board and a second link `Settings` to the page, so scope top-bar controls to role `banner`.
- Not drivable here: anything needing GitHub, a second machine, Vims, the factory or a real Claude.

## Index

### Start and follow work

- [new-task](new-task.md): start a task from the first-run screen, the dialog, the board or the jump palette, and add a session or shell to a workspace.
- [board](board.md): the home page's cards, lenses, peek, Sessions list and jump palette.
- [terminal](terminal.md): type into a session or shell, read its changes and steps, split, end, clear and archive.

### Fleet

- [machines](machines.md): each machine's health, room and utilisation.
- factory (unmapped): the factory's queue and runs at `/factory`. Source: web/src/FactoryView.tsx.

### Settings

- [settings-projects](settings-projects.md): add, edit and remove projects.
- settings-factory (unmapped): the factory's fleet settings. Source: web/src/SettingsFactory.tsx.
- settings-schedules (unmapped): scheduled tasks. Source: web/src/SettingsSchedules.tsx.
- settings-skills (unmapped): skills and lessons. Source: web/src/SettingsSkills.tsx.
- settings-machines (unmapped): add, limit, pause, update and remove machines. Source: web/src/SettingsMachines.tsx.
- settings-integrations (unmapped): integrations. Source: web/src/SettingsIntegrations.tsx.
- settings-browser (unmapped): this browser's notifications, appearance and keyboard. Source: web/src/SettingsAppearance.tsx.

### Commands

- cli-daemon (unmapped): `foundryd run`, `status`, `dashboard`, `install` and `uninstall`. Source: crates/foundryd/src/main.rs.
- cli-join (unmapped): `foundryd join <address> <code>`. Source: crates/foundryd/src/join.rs.
- cli-secrets (unmapped): `foundryd secret set` and `foundryd github default`. Source: crates/foundryd/src/secrets.rs.
- cli-factory (unmapped): `foundryd factory export` and `foundryd review-round`. Source: crates/foundryd/src/main.rs.
