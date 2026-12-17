# Settings → Projects

A user lists, adds and removes projects at `/settings/projects`, and sets each project's factory switch, GitHub logins, priority and arbiter.

Source: web/src/SettingsProjects.tsx, web/src/Projects.tsx, web/src/projectApi.ts

## Sub-features

- **List**: a table with columns `Project`, `Factory`, `Priority`, `GitHub logins` and `Arbiter`. Each project is a row group named `<project>` with its repo URL, switch `Factory for <project>` (a checkbox switch with no text, checked while `factory:<project>` is on and not paused, unchecked otherwise; turning it off pauses claims and leaves runs going), combobox `Priority for <project>`, textbox `GitHub logins for <project>`, and button `More for <project>`. Empty: `No projects yet.`
- **Add**: button `Add project` in the page header opens dialog `Add project` with textboxes `Name` and `Repo URL`, buttons `Cancel` and `Add`. Sent at once; the dialog closes on success.
- **Edit**: switch, logins, priority and arbiter changes wait in region `Unsaved changes` until `Save N changes`.
- **Factory refusal**: turning the factory on for a repo that is not a GitHub HTTPS URL is refused on save, with the reason shown under the factory switch.
- **Discard**: button `Discard` drops the waiting changes.
- **Remove**: button `More for <project>` opens a popover holding button `Remove <project>`, then `Remove from every machine` or `Cancel`. Sent at once. Refused while a live workspace of the project exists, with the reason in the row.
- **Runs rows**: button `Runs for <project>` (or a click on the row's empty space) expands the project's runs as child rows: title, issue, place, step, minutes, pull request and a link to the workspace; held-up runs show `stuck` or `needs info` with the reason. With none it reads `No runs right now.` (`No status yet.` before the factory status arrives).
- **Projects dialog**: the task box's button `Projects` opens dialog `Projects`. Each project is a list item with its repo, button `Remove <project>`, switch `Factory for <project>` (text `Factory on` or `Factory off`, read and sent as the page's switch) and textbox `GitHub logins for <project>` (button `Save logins` shows once edited). Each change is sent at once, with no priority and no unsaved-changes bar. The same `Name` / `Repo URL` / `Add` form is below, with button `Close`.
- **Vims block**: inside an expanded row, only for a project whose repo is a GitHub repo. Holds `Idle: <reason>` in amber when the status names one, switch `Overflow to Vims for <project>` (the same switch, with no text; while unchecked with runs on Vims in the status, `1 run still finishing on Vims` or `<n> runs still finishing on Vims`), textboxes `Vims template for <project>` and `Vims gate template for <project>`, and a read-only `Vims login`. Its edits wait in the `Unsaved changes` bar, and a changed or refused Vims field forces the row open.
- **Factory config**: inside an expanded row, after the Vims block, only for a project whose repo is a GitHub repo. Heading `Factory config`; it reads the project's `.dw/config.yml` from its default branch when the row expands, showing `Loading…` until it arrives, then textbox `Factory config for <project>` with the raw YAML. A config that does not load lists its errors above the textbox under `This config does not load:`, one line each as `<field>: <message>`, or the message alone when it names no field. Button `Propose change` is disabled while the text is what loaded, while a proposal is in flight, and while the text is one an earlier proposal opened a pull request for or may have, even after a later proposal of another text was refused (an answer that never arrived, a 5xx other than 503, or an answer with `"reason": "may_have_run"`, such as the 409 for a token GitHub refused after the branch write began). A proposal in flight, one that opened a pull request and one that may have still show, and still hold that text, after the row closes and opens again; a refusal that says nothing ran does not. A click opens a pull request with the edit at once, never through the `Unsaved changes` bar, and shows `Pull request opened:` with a link `PR #<n>`. A read answer with no text, head or branch shows `This daemon gives no factory config.` in place of the textarea, and a 200 that names no pull request reads as one that may have opened one. A refused proposal (a config that does not load, nothing changed, or a default branch that moved) shows its reasons under the textbox and keeps the text; after a moved default branch the block reads the config again. When only the head moved, it keeps the edit and the next proposal goes on the new head. When `.dw/config.yml` itself changed, it keeps the edit, shows the config as it now reads under `The config on <branch> changed since you read it…`, and holds `Propose change` until the edit is changed, so an edit made on the old file does not silently revert the new one.
- **Login coverage line**: under `GitHub logins for <project>`, shown only while the project's saved factory is on and has logins, and a machine reports on the login.

## How to get to it (user POV)

- URL `/settings/projects`.
- Link `Settings` in the top bar, then link `Projects` under `Fleet` (on a wide screen its name also carries the summary line, e.g. `Projects 1 project · factory on 0`).
- With no projects, button `Add a project` in the task box opens dialog `Projects`.
- `⌘,` / `Ctrl ,` with nothing focused, then `Projects`.
- Button `Jump to`, then `Settings: Projects`.
- Button `Projects` in dialog `New task` or on the first-run screen.

## Driving it

Preconditions:

- The app from the README's `Run the app`, with no project named `fm-settings-projects-add`.
- A local bare repo with one commit, e.g. `git init --bare <run-dir>/home/remote/fm-settings-projects.git`, then push one commit to `main` from a scratch clone.

- **List.** Open `/settings/projects`. Region `Projects` has heading `Projects`, button `Add project`, a table with column headers `Project`, `Factory`, `Priority`, `GitHub logins` and `Arbiter` (header `Factory` has the title `Build this project's labelled issues. Off stops new claims. Runs already going carry on.`), and row group `demo` with its repo, switch `Factory for demo` unchecked and with no text beside it, no `Pause claims` switch, combobox `Priority for demo` set to `Normal`, textbox `GitHub logins for demo` and button `More for demo`.
- **Add.** Click `Add project`. Dialog `Add project` has textboxes `Name` and `Repo URL` and a disabled button `Add`. Fill `Name` with `fm-settings-projects-add` and `Repo URL` with the bare repo's path. Click `Add`. The dialog closes, and row group `fm-settings-projects-add` shows the repo path and switch `Factory for fm-settings-projects-add` unchecked.
- **Edit.** Select `Low` in combobox `Priority for fm-settings-projects-add` and type `fm-settings-projects-login` in textbox `GitHub logins for fm-settings-projects-add`. Region `Unsaved changes` lists `fm-settings-projects-add logins (none) → fm-settings-projects-login` and `fm-settings-projects-add priority Normal → Low`, with buttons `Discard` and `Save 2 changes`. Click `Save 2 changes`. The region goes.
- **Factory refusal.** Click switch `Factory for fm-settings-projects-add`. It turns checked and the bar lists `fm-settings-projects-add factory off → on`. Click `Save 1 change`. The text `the factory of "fm-settings-projects-add" cannot be turned on: its repo URL does not start https://github.com/ …` shows, the switch stays checked, and region `Unsaved changes` stays.
- **Discard.** Click button `Discard`. The switch turns unchecked and region `Unsaved changes` goes.
- **Persistence.** Reload. In row group `fm-settings-projects-add`, `Priority` is set to `Low`, `GitHub logins` reads `fm-settings-projects-login`, and the factory switch is unchecked. Focus the switch: `Space` checks it and the bar shows, then `Enter` unchecks it and the bar goes.
- **Runs rows.** Click button `Runs for demo`. It reads expanded and a child row under `demo` shows `No status yet.` (the factory is off, so no status arrives; with status it reads `No runs right now.`). Click it again; the child row goes.
- **Projects dialog.** Click button `New task` in the top bar, then button `Projects` in dialog `New task`. Dialog `Projects` lists buttons `Remove fm-settings-projects-add` and `Remove demo`, each list item with its switch unchecked, the text `Factory off` beside it, and its logins textbox, and no pause checkbox and no priority. Type `fm-settings-projects-other` in textbox `GitHub logins for fm-settings-projects-add`: button `Save logins` appears. Click it; the button goes and the login is kept, with no `Unsaved changes` region. Click switch `Factory for demo`. It never shows checked: it is disabled while the request is in flight, then an alert shows `the factory of "demo" cannot be turned on: its repo URL does not start https://github.com/ …`, the switch is unchecked and enabled again and still reads `Factory off`; nothing is saved. Press `Escape` twice.
- **Remove.** On `/settings/projects`, click button `More for fm-settings-projects-add` (it reads expanded and opens dialog `More for fm-settings-projects-add`), then, scoped to that dialog, button `Remove fm-settings-projects-add`. Buttons `Cancel` and `Remove from every machine` replace it. Click `Cancel`; button `Remove fm-settings-projects-add` returns. Click it again, then `Remove from every machine`. Row group `fm-settings-projects-add` goes and row group `demo` stays.
- **Cleanup.** The remove step is the cleanup. `demo` is untouched: factory off, no logins, priority Normal. The bare repo lives in the run dir, which the README's cleanup deletes.

## Gotchas

- The factory switch is a checkbox with `role=switch`: read it as checked or unchecked. It has no visible text on the page (dialog `Projects` puts `Factory on` or `Factory off` beside it), and its name is `Factory for <project>`. `Space` and `Enter` both toggle it.
- There is no pause control. A factory that is on and paused shows unchecked; turning it on sends it on and not paused, and turning it off sends it paused, so runs already going carry on.
- The page's rows are table rows, so project regions are row groups, not regions, and a project's controls sit in columns, not under a heading.
- Turning the factory on needs a `https://github.com/<owner>/<repo>` URL and a GitHub login. Only the refusal is reachable here.
- A refused save leaves the change in the bar and the switch checked. Click `Discard` before going on.
- `Add` and `Remove` are sent at once. Everything else waits for `Save N changes`, whose label counts the changes.
- Leaving the page with unsaved changes asks `You have unsaved changes. Leave and lose them?`.
- Page `Remove` is behind `More for <project>`; opening another project's `More` resets a pending `Remove from every machine` confirm. The trigger and its popover share the name `More for <project>`: the trigger is a button, the popover is `role=dialog`, so scope Remove, Cancel and `Remove from every machine` to `role=dialog[name="More for <project>"]`. Escape or a click outside closes it and returns focus to the trigger.
- `Remove` is refused while a live workspace of the project exists. Archive its workspaces first.
- A click on a row's text or empty cell toggles its runs; a click on a control, link or label does not.
- Escape closes dialog `Projects` first and dialog `New task` second.
- The `Save N changes` bar is only on the page. In dialog `Projects`, the factory switch and `Save logins` are sent at once.
- The Vims block needs a GitHub repo, and the login coverage line needs the factory on, so neither shows here.
- The Factory config block needs a GitHub repo, and `Propose change` opens a real pull request on it, so neither the block nor a proposal is drivable on the local stack. A project with no factory login answers its read with a refusal shown in place of the textbox.
- Turning a factory on is refused for any project whose repo is a local path, with or without a login, so `demo` cannot be switched on here. In dialog `Projects` the switch never shows checked: it is disabled until the refusal comes back as an inline alert, then unchecked.
- The `Add a project` button only shows with no projects, and `demo` cannot be removed here, so it is not drivable.
