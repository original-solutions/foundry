# Settings → Projects

A user lists, adds and removes projects at `/settings/projects`, and sets each project's factory switch, GitHub logins, pause and priority.

Source: web/src/SettingsProjects.tsx, web/src/Projects.tsx, web/src/projectApi.ts

## Sub-features

- **List**: region `<project>` per project, with its repo URL, button `Remove <project>`, switch `Factory for <project>`, textbox `GitHub logins for <project>`, checkbox `Pause claims for <project>` and combobox `Priority for <project>`.
- **Add**: textboxes `Name` and `Repo URL` and button `Add`, under heading `Add a project`. Sent at once.
- **Edit**: switch, logins, pause and priority changes wait in region `Unsaved changes` until `Save N changes`.
- **Factory refusal**: turning the factory on for a repo that is not a GitHub HTTPS URL is refused on save, with the reason shown.
- **Discard**: button `Discard` drops the waiting changes.
- **Remove**: `Remove`, then `Remove from every machine` or `Cancel`. Sent at once. Refused while a live workspace of the project exists.
- **Projects dialog**: the task box's button `Projects` opens dialog `Projects` with the same list and `Remove` buttons.
- **Vims block** and **login coverage line**: shown only with Vims, or with the factory on.

## How to get to it (user POV)

- URL `/settings/projects`.
- Link `Settings` in the top bar, then link `Projects` under `Fleet`.
- `⌘,` / `Ctrl ,` with nothing focused, then `Projects`.
- Button `Jump to`, then `Settings: Projects`.
- Button `Projects` in dialog `New task` or on the first-run screen.

## Driving it

Preconditions:

- The app from the README's `Run the app`, with no project named `fm-settings-projects-add`.
- A local bare repo with one commit, e.g. `git init --bare <run-dir>/home/remote/fm-settings-projects.git`, then push one commit to `main` from a scratch clone.

- **List.** Open `/settings/projects`. Region `Projects` has heading `Projects` and region `demo` with button `Remove demo`, switch `Factory for demo` reading `Factory off`, textbox `GitHub logins for demo`, checkbox `Pause claims for demo` and combobox `Priority for demo`. Heading `Add a project` has textboxes `Name` and `Repo URL` and a disabled button `Add`.
- **Add.** Fill `Name` with `fm-settings-projects-add` and `Repo URL` with the bare repo's path. Click `Add`. Both textboxes empty, and region `fm-settings-projects-add` shows the repo path and `Factory off`.
- **Edit.** Select `Low` in combobox `Priority for fm-settings-projects-add` and check `Pause claims for fm-settings-projects-add`. Region `Unsaved changes` lists `fm-settings-projects-add pause claims off → on` and `fm-settings-projects-add priority Normal → Low`, with buttons `Discard` and `Save 2 changes`. Click `Save 2 changes`. The region goes.
- **Factory refusal.** Click switch `Factory for fm-settings-projects-add`. The bar lists `fm-settings-projects-add factory off → on`. Click `Save 1 change`. The text `the factory of "fm-settings-projects-add" cannot be turned on: its repo URL does not start https://github.com/ …` shows, and region `Unsaved changes` stays.
- **Discard.** Click button `Discard`. The switch reads `Factory off` and region `Unsaved changes` goes.
- **Persistence.** Reload. Region `fm-settings-projects-add` still has `Pause claims` checked, `Priority` set to `Low`, and `Factory off`.
- **Projects dialog.** Click button `New task` in the top bar, then button `Projects` in dialog `New task`. Dialog `Projects` lists buttons `Remove fm-settings-projects-add` and `Remove demo`. Press `Escape` twice.
- **Remove.** On `/settings/projects`, click button `Remove fm-settings-projects-add`. Buttons `Cancel` and `Remove from every machine` replace it. Click `Cancel`; button `Remove fm-settings-projects-add` returns. Click it again, then `Remove from every machine`. Region `fm-settings-projects-add` goes and region `demo` stays.
- **Cleanup.** The remove step is the cleanup. The bare repo lives in the run dir, which the README's cleanup deletes.

## Gotchas

- The factory switch's visible text is `Factory on` or `Factory off`, but its name is `Factory for <project>`.
- Turning the factory on needs a `https://github.com/<owner>/<repo>` URL and a GitHub login. Only the refusal is reachable here.
- A refused save leaves the change in the bar and the switch on. Click `Discard` before going on.
- `Add` and `Remove` are sent at once. Everything else waits for `Save N changes`, whose label counts the changes.
- Leaving the page with unsaved changes asks `You have unsaved changes. Leave and lose them?`.
- `Remove` is refused while a live workspace of the project exists. Archive its workspaces first.
- Escape closes dialog `Projects` first and dialog `New task` second.
- The Vims block needs a Vims owner, and the login coverage line needs the factory on, so neither shows here.
