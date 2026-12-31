# Settings → Projects

A user sets five settings once for all projects at `/settings/projects` (GitHub login, Factory, Priority, Model, Effort), overrides any of them per project, adds, renames and removes projects, and sets each project's Director login, allowed machines, merge queue and Vims. Spec: [project-defaults.md](../specs/project-defaults.md).

Source: web/src/SettingsProjects.tsx, web/src/ProjectForms.tsx, web/src/ProjectFactoryConfig.tsx, web/src/ProjectMergeQueue.tsx, web/src/ProjectRuns.tsx, web/src/ProjectVims.tsx, web/src/ProjectNote.tsx, web/src/useProjectsDraft.ts, web/src/projectFields.ts, web/src/projectSavePlan.ts, web/src/Projects.tsx, web/src/projectApi.ts

## Sub-features

- **List**: `<n> projects`, `<n> use every default · <n> have overrides`, and combobox `Default GitHub login` (the logins the fleet's machines hold, and `None` only while no default login is set). While the fleet's machines hold no login at all, a hint reads `To offer another login here, run foundryd secret set github:<login> on the coordinator.`
- **All projects row**: comboboxes `Factory for all projects` (`Enabled`, `Disabled`), `Priority for all projects` (`High`, `Normal`, `Low`), `Effort for all projects`, and button `Model for all projects` (shared model picker). Model and Effort are the same values as on [Settings → Factory](settings-factory.md).
- **Defaults not set yet**: for about a minute after a fleet's first start, `Default GitHub login`, `Factory for all projects` and `Priority for all projects` are disabled and read `Not set yet`, with the reason under them. A project's own three values are plain and can be edited, `Use default` is disabled, and the counts cover only Model and Effort (`0 overrides · 2 inherited settings`).
- **Project rows**: one button `Edit <project>` each, with a tag, the name (its description reads the status line, then each setting's own value or `uses default`), a status line (`factory off`) and, per column, a ring (uses the default) or a chip with the project's value (override). Legend `Uses default` and `Project override`, then the `Priority: …` line. On a narrow screen a row shows only its overrides, as chips such as `Priority: Normal`.
- **Open a project**: the URL becomes `/settings/projects#project:<id>`. A breadcrumb has button `All projects`; on a wide screen a side list has button `All projects Return to shared defaults` and every project. Region `<project>` holds `<n> overrides · <n> inherited settings`, button `Reset all to defaults` (disabled with no override), button `More for <project>`, and a table with columns `Setting`, `All projects` and the project's name.
- **Override / Use default**: an inherited row reads `Inherited` with button `Override`, which starts from the default's value. An overridden row has a control (`GitHub login for <project>`, `Factory for <project>`, `Priority for <project>`, button `Model for <project>`, `Effort for <project>`) and button `Use default`. A project can hold a value equal to the default.
- **Defaults and followers**: a saved default changes every project that follows it. The bar names it, such as `All projects priority (3 projects follow) Normal → Low`. When the default GitHub login, Factory or Priority changes to the value a project already overrides it with, that project follows again. A project's own Model or Effort stays its own until `Use default` is pressed.
- **Refused default**: a default a follower cannot take is refused whole, naming one such project, above the card and in the bar.
- **New project**: it follows all five, except that with the Factory default `Enabled` a project that cannot take it (no GitHub login, or a repo that is not on GitHub) starts with its own `Disabled`.
- **Add**: button `Add project` opens dialog `Add project` with textboxes `Name` and `Repo URL`, buttons `Cancel` and `Add`. Sent at once; the new project opens.
- **Unsaved changes**: everything but add, rename and remove waits in region `Unsaved changes` until `Save N changes`. `Discard` drops it. Lines read like `demo priority follows All projects → its own`, `demo priority Low → High`, `demo model all projects' default → sonnet`, `demo director (none) → <login>`, `demo allowed machines Any machine → fm-machine`.
- **Stale edit**: a value saved elsewhere while you edit it is marked `(changed elsewhere since you edited it)` and the save button reads `Look again`.
- **More**: button `More for <project>` opens a dialog with `Rename <project>` and `Remove <project>`. Rename shows textbox `Name for <project>` with `Save` and `Cancel`; a name in use reads `a project named "<name>" already exists`. Remove is replaced by `Cancel` and `Remove from every machine`. Both are sent at once. Remove is refused while a live workspace of the project exists.
- **Runs**: under the settings table, table `Runs for <project>` with columns `Run`, `Where`, `Step`, `Time`, `Pull request` and `Workspace`. With no run it has no headers and one row: `No status yet.` before the factory reports, `No runs right now.` after. The project's sections below it are not part of the table.
- **Director login**: textbox `Director login for <project>`. Blank, the Director's rulings post through the project's own GitHub connection. A save reads the instructors in `.dw/config.yml` from GitHub.
- **Allowed machines**: line `Any machine` or the chosen names, and group `Allowed machines for <project>` with a checkbox per machine (see [flow](flow.md) for an issue no allowed machine can take).
- **Vims**: only for a GitHub repo. Switch `Overflow to Vims for <project>`, textboxes `Vims template for <project>` and `Vims gate template for <project>`, and a read-only `Vims login`.
- **Merge queue**: heading `Merge queue`, combobox `Merge queue for <project>` (`Off`, `When I press`, `Automatic`) and switch `Release Manager orders the queue for <project>`. The last two options are disabled beside `Waits for <machines> to update.` or `The queue cannot run: <reason>.` `Automatic` adds `Every pull request that passed its gate and its review joins by itself. Still waits for a person: one in a project with review: off, one taken out of the queue, and one the queue could not merge.`
- **In effect / Factory config**: only for a GitHub repo. Region `In effect` reads `Factory` (the model · effort a build starts with: the project's, or the fleet's Codex model and effort while builds are set to Codex) and `Director` (`fable · <effort>`), and the limits and `Config` line the project's `.dw/config.yml` gives. Heading `Factory config` holds textbox `Factory config for <project>` and button `Propose change`, which opens a pull request.
- **Login coverage lines**: under the GitHub login row and `Director login`, which machines hold the login, while the factory is on.
- **Locked by an older coordinator**: controls are disabled with the protocol the coordinator needs.
- **Projects dialog**: in dialog `New task`, button `Projects` opens dialog `Projects`: each project with `Remove <project>`, switch `Factory for <project>` (`Factory on` / `Factory off`), textbox `GitHub logins for <project>` (button `Save logins` once edited), then the `Name` / `Repo URL` / `Add` form and `Close`.

## How to get to it (user POV)

- URL `/settings/projects`, or `/settings/projects#project:<id>` for one project. Browser Back returns from a project to the list.
- Link `Settings` in the top bar, then link `Projects` in navigation `Settings` (its name carries `<n> projects · factory on <n>`).
- `⌘,` / `Ctrl ,` with nothing focused, then `Projects`.
- Button `Jump to`, type `Settings: Projects`.
- Button `Projects` in dialog `New task` opens the dialog, not the page.

## Driving it

Preconditions:

- The app from the README's `Run the app`, with only `demo`.
- A second local bare repo with one commit: `git init --bare -b main <run-dir>/home/remote/fm-settings-projects.git`, then `git -C <run-dir>/home/remote/src push <that path> main`.
- Playwright: match `Edit <project>`, `All projects` and `Model` names exactly.

- **Defaults not set yet.** Open `/settings/projects` right after the launch: the three defaults read `Not set yet`. Open `demo`: `0 overrides · 2 inherited settings`, and `Use default for Priority` is disabled. Within about a minute, with no reload, the defaults can be picked.
- **List.** Open `/settings/projects`. Heading `1 project`, `1 uses every default · 0 have overrides`, `Default GitHub login` offering only `None`, the login hint, `Factory for all projects` `Disabled`, `Priority` `Normal`, `Model` `opus`, `Effort` `high`, and button `Edit demo` reading `factory off`.
- **Add.** Click `Add project`: `Add` is disabled. `Cancel` closes it. Open it again, fill `fm-settings-projects-add` and the bare repo's path, click `Add`. The new project is open, reading `0 overrides · 5 inherited settings`. Add `fm-gh` with `https://github.com/example/fm-gh` the same way. Click `All projects`: `3 projects`.
- **Change a default.** Select `Low` in `Priority for all projects`. Bar: `All projects priority (3 projects follow) Normal → Low`. Click `Save 1 change`.
- **Override with the default's value.** Click `Edit demo`, then `Override Priority`. Bar: `demo priority follows All projects → its own`, header `1 override · 4 inherited settings`. Save. Click `All projects`: `demo`'s row shows chip `Low` and the count reads `2 use every default · 1 has overrides`. Select `Normal` as the default (`(2 projects follow)`) and save: `demo` still reads `Low`.
- **Override values.** Open `demo`. Select `High` in `Priority for demo` and save. Click `Override Model`, pick `sonnet` from `Model for demo`, click `Override Effort`, select `max`, save. Header `3 overrides · 2 inherited settings`.
- **Use default, Reset all.** Click `Use default for Model`: `demo model sonnet → all projects' default`. Click `Reset all to defaults`: the bar lists model, effort and `demo priority High → Normal (All projects)`. Save: `0 overrides · 5 inherited settings`, and `Reset all to defaults` is disabled.
- **Factory refused for one project.** Open `fm-gh`, click `Override Factory`, select `Enabled`, save. The row and bar read `no login was named and the coordinator names no default login: …` and the change stays. Click `Discard`.
- **Factory default refused.** On the list, select `Enabled` in `Factory for all projects` and save. An alert above the card and the bar read `the edit breaks a project rule: <machine id> keeps the project defaults as they are: …` and name one of the projects that cannot take it, which can be any of the three: `"fm-gh" follows them and would have its factory on with no login`, or `"demo" follows them and would have its factory turned on, and its repo is not an HTTPS GitHub URL`. `Discard`: the combobox reads `Disabled`.
- **Overrides in the same save.** Click `Override Factory` (value `Disabled`) on `demo`, `fm-settings-projects-add` and `fm-gh`, saving nothing. On the list, select `Enabled` for all: the bar reads `4 changes`, with `All projects factory (0 projects follow) Disabled → Enabled` and `<project> factory follows All projects → its own` for each. Save: it succeeds, the count reads `0 use every default · 3 have overrides`, and each row keeps chip `Disabled`.
- **A new project under an Enabled default.** Add a project with a GitHub URL, then one with a local path. Each reads `1 override · 4 inherited settings` with `Factory for <project>` at `Disabled`.
- **Follow again.** Select `Disabled` for all and save. Every project whose own value was `Disabled` follows again: `<n> use every default · 0 have overrides`.
- **Model default.** Pick `haiku` in `Model for all projects` and save. `/settings/factory` reads `haiku` on button `Model`. Set `opus` back.
- **Stale edit.** Open a second tab. In the first, select `High` in `Priority for all projects`. In the second, select `Low` and save. The first tab's bar marks the line `(changed elsewhere since you edited it)` and offers `Look again`; click it and the button reads `Save N changes`. `Discard`, then set `Normal` back.
- **Director refusal.** Open `demo`, type `fm-director` in `Director login for demo`, save. `The instructors in .dw/config.yml could not be read, so the Director login was not saved.` shows under the field and in the bar. `Discard`.
- **Allowed machines.** Check `fm-machine` in `Allowed machines for demo`: the line reads `fm-machine`. Save and reload: the same project is still open and the box is checked. Uncheck it and save: `Any machine`.
- **Release Manager.** Click switch `Release Manager orders the queue for demo` (`on → off`), save, reload: unchecked. Click and save again.
- **Merge queue.** On `demo`, `Merge queue for demo` reads `Off`, the other options are disabled and `The queue cannot run: the project's repo could not be read with its login.` shows.
- **Merge queue refusal.** (With `GET /api/projects/{id}/merge-queue` answered `{"open":true}` through `page.route`; the save goes to the real daemon.) Choose `When I press` and save: the reason shows in the block and in the bar. `Discard`. Choose `Automatic`: `Every pull request that passed its gate and its review joins by itself. Still waits for a person: …` shows. `Discard`. With the answer `{"open":true,"waits_for":["old-machine"]}` and a reload, the block reads `Waits for old-machine to update.` and both options are disabled.
- **Vims.** On `fm-gh`, click switch `Overflow to Vims for fm-gh` and save: `the edit breaks a project rule: cannot have vims on with a blank template`. `Discard`. Fill `Vims template for fm-gh` with `fm-template` and save; clear it and save. `demo` has no Vims block, `In effect` or `Factory config`.
- **In effect and Factory config.** On `fm-gh`, region `In effect` reads the fleet's `<model> · <effort>` tagged `fleet` and `fable · <effort>`, and `Factory config` shows the alert `fm-gh has no factory login, so its factory config cannot be read or changed: add one in its factory settings`.
- **Leave guard.** Type in `Director login for demo`, then open another project and `All projects`: no prompt, the bar stays. Click link `Factory` in navigation `Settings`: the confirm `You have unsaved changes. Leave and lose them?` shows; dismiss it. `Discard`.
- **Back and keyboard.** From a project, browser Back shows the list. Focus `Edit demo` and press `Enter`: `demo` opens with focus on its heading.
- **Rename.** Open `fm-settings-projects-add`, `More for …`, `Rename …`, fill `demo`, `Save`: `a project named "demo" already exists`. Fill `fm-renamed`, `Save`: the region takes the new name and the URL is unchanged.
- **Remove.** `More for fm-renamed`, `Remove fm-renamed`, `Cancel`; again, then `Remove from every machine`. The list returns without it.
- **Projects dialog.** `New task`, then `Projects`. Click switch `Factory for demo`: an alert reads `the factory of "demo" cannot be turned on: its repo URL does not start https://github.com/ …` and the switch stays unchecked. Type `fm-login` in textbox `GitHub logins for fm-gh` (it follows the default login) and click `Save logins`: the button goes and the textbox keeps `fm-login`. `Escape` twice. Open `fm-gh` on the page: row `GitHub login` holds its own `fm-login`, with button `Use default`.
- **Cleanup.** Remove the added projects and set the defaults back to `Disabled`, `Normal`, `opus`, `high`. The README's cleanup deletes the run dir.

## Gotchas

- `Save logins` in dialog `Projects` on a project that follows the default GitHub login keeps the typed login and turns only its login off following (the dialog sends no `follows`). The dialog's factory switch on a follower was not driven past its refusal.
- A refused default or factory change names the coordinator by its machine id.
- A refused default shows twice, above the card and in the bar, so `getByRole("alert")` finds two.
- After a remove, the URL keeps the removed project's `#project:<id>`; the list shows, as it does for any unknown id.
- A refused save leaves the change in the bar. Click `Discard` before going on. Refusals log 409 or 422 in the browser console.
- The stack's machine holds no GitHub login, so `Default GitHub login` and `GitHub login for <project>` offer only `None`. Saving a login, seeding from projects that have logins, the coverage lines, turning a factory on, a status line other than `factory off` and `No status yet.`, and a project's run rows were not driven.
- `Propose change`, the Factory config textbox, saving `When I press` or `Automatic`, turning `Overflow to Vims` on, saving a Director login, and a `Remove` refused for a live workspace were not driven: they need GitHub, Vims or a workspace.
- The older-coordinator lock and a second or departed machine in `Allowed machines` were not driven.
- With no projects the page reads `No projects yet.`; that, the task box's `Add a project` and the first-run screen were not driven.
