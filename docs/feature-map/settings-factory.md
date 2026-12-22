# Settings: Factory

A user sets the factory's fleet-wide settings: whether claims are paused, what to do while the model pool is spent, the model and effort a run starts with, how many runs and gates go at once, and how often it polls for issues and for feedback. Edits wait in a bar at the foot of the page until saved. Below the form, a read-only `Status` section shows what the factory is doing in each project.

Source: web/src/SettingsFactory.tsx, web/src/factoryFields.ts, web/src/ModelPicker.tsx, web/src/EffortPicker.tsx, web/src/FactoryDial.tsx, web/src/dial.ts, web/src/SettingsFactoryStatus.tsx, web/src/ReviewBar.tsx, web/src/SettingsPage.tsx, web/src/settingsNav.ts

## Sub-features

- **Settings line**: under link `Factory` in navigation `Settings`, a line reads the saved values, such as `opus · high effort · 3 runs at once · 2 gates at once · looks every 30s · feedback every 600s`.
- **Claim new issues**: switch `Claim new issues`, on and reading `Claiming` (with a green dot), or off and reading `Paused` (amber). Off stops every project from claiming new issues; runs already going carry on.
- **When the model pool is spent**: combobox `When the model pool is spent` with `Claim as usual` (default) and `Hold back issues without priority:high`.
- **Model**: button `Model` showing the model, which opens the shared model picker (searchbox `Search models`, group `Models` with `opus`, `sonnet`, `haiku`, `fable`, and `Custom model…` for a typed name). Its help says runs build, review and gate on this model and effort, the Director always uses fable at this effort, and manual sessions and schedules start with the defaults in Settings → AI accounts.
- **Effort**: select `Effort` with `low`, `medium`, `high`, `xhigh`, `max`, the effort a run's session starts with; an unknown stored effort shows as `<effort> (not a known effort)`.
- **Runs at once**: spinbutton `Runs at once`.
- **Gates at once**: spinbutton `Max gates` (its row reads `Gates at once`).
- **Poll interval**: spinbutton `Poll seconds` (its row reads `Poll interval`), 10 to 60 seconds.
- **Feedback interval**: spinbutton `Feedback seconds` (its row reads `Feedback interval`).
- **Steppers**: after each of the four spinbuttons, buttons `Lower <name>` and `Raise <name>` (`Lower Runs at once`, `Raise Max gates`, `Lower Poll seconds`, `Raise Feedback seconds`) move to the next multiple of the step below or above: 1 for runs and gates, 5 for the poll interval, 60 for the feedback interval, never below 0. So 90 feedback seconds goes to 60 or 120. The spinbutton's arrow keys step the same. A step is an edit like typing, so it waits in the bar.
- **Slots and intervals read out**: beside `Runs at once` and `Max gates`, one bar per slot (visual only). While the field is edited, the saved slots stay green, slots a raise adds are a paler green and slots a cut drops are hollow. Beside the two intervals, the value read as time: `every 45 s`, `every 15 min`, `every 1 min 30 s`, `every 1 h`. A blank field shows neither.
- **Defaults**: each row's help ends `Default: <value>` (`Claiming`, `Claim as usual`, `opus`, `high`, `3`, `2`, `30`, `600`), and a row whose value is not the default shows button `Use default` (`Use default for <row label>`), which is an edit like any other.
- **Locked by an older coordinator**: when the acting coordinator speaks a protocol older than `MIN_PROTOCOL`, every field is disabled with `A factory setting can be edited once the acting coordinator speaks protocol <n>`.
- **Review bar**: region `Unsaved changes` lists each edit as `<row label> old → new`, with buttons `Save N change(s)` and `Discard`. An empty value reads `empty`. After a save or a discard the bar leaves and status `Changes saved.` or `Changes discarded.` (read to a screen reader, not shown) holds the keyboard focus.
- **Refusal**: the daemon's reason for a refused value shows beside its row and in the bar; the edit stays.
- **Status**: region `Status` (heading `Status`) inside region `Factory`, after the form, read-only and never in the review bar. It sorts the projects into up to three groups, each under an h4 with its count and each keeping the overview's order: `Needs a look · N`, `Running · N`, `Factory off · N`. A project is `Running` when its factory is on, its status holds the lease with no idle reason, its credential is the App, it has no `factory.owner` note, no workspaces to remove and no foreign claims, and its pool is free or shared. A running project is one row with a green dot, its name and `on <machine>`, its lines folded in a `details` that opens on click. A project that is off with none of those leftovers is one row reading `Factory off`. Every other project is a card in `Needs a look`, its lines unfolded, with each line that is not the healthy default marked by an amber dot and set in bold. When two or more projects carry a pool line and every one reads the same, that line shows once under `Fleet` above the groups and in no project. Each project in the factory overview has its own region named for it (heading h5, its lists h6), holding:
  - its status lines: `Factory off`; `No status yet`; `Holds the lease at generation <n>, on <machine>`, then `Idle: <why>` when it is idle; `Idle: this coordinator holds no token for <login>`; `Idle here: <machine> holds the lease at generation <n>`; or `Idle: <why>` / `Idle`;
  - the note `This repo sets factory.owner, which Foundry ignores: the lease decides which machine acts.` when its status carries it;
  - `GitHub credential: login <login>`, `app <slug>` or `none`, while its factory is on;
  - `Model pool: free`, `spent · capacity expected around HH:MM`, `spent · capacity time unknown`, `no enabled accounts` or `unknown (<reason>)` when the status carries a pool. A suffix follows that depends on the pool choice above. With any choice but `Hold back issues without priority:high` it is ` · not held back (Settings → Factory)`. With that choice it is ` · issues without priority:high wait` when the pool is spent or has no enabled accounts, ` · claims as usual` when it is unknown, and nothing at all when it is `free`;
  - list `Workspaces still to be removed`, one workspace name per row, and list `Foreign claims` (`#<issue> <title> · <state>`), when its status names any.

  These lines were the project sections of the old Factory page; its line counts, slots, runs and `Claims paused` now live on the [Flow](flow.md) board. List `Workspaces the tidy will not archive` follows, one line per refusal in each machine's newest sample, as `<workspace name> on <machine name>: <reason>`, and is left out when empty. With no project and no refusal the section reads `No factory status yet.`
- **Leave guard**: leaving the page with unsaved edits asks `You have unsaved changes. Leave and lose them?`.

## How to get to it (user POV)

- Link `Settings` (sliders icon) in the top bar's banner, then link `Factory` in navigation `Settings`. `/settings` shows Factory by default (the URL stays `/settings`).
- URL `/settings/factory`. An unknown category such as `/settings/nope` also shows Factory.
- In the jump palette (button `Jump to`), pick `Settings` (it lands on Factory at `/settings`) or `Settings: Factory`.
- In the jump palette, type a field's words (`poll`): option `Poll interval` under section `Settings`, reading `Factory` and the saved value, opens `/settings/factory#poll_seconds` at that row. Each of the eight rows has one, named by its row label, opening `#<field>` (`paused`, `pool`, `model`, `effort`, `max_runs`, `max_gates`, `poll_seconds`, `feedback_seconds`).
- Per-project factory switches (`Factory for <project>`, GitHub logins, a project's `Pause claims`) are not here; they are in Settings → Projects.

## Driving it

Preconditions:

- The app from the README's `Run the app`, open on `/settings/factory`. Region `Factory` shows all eight rows. No GitHub token is needed to open or save.
- Note each row's starting value first (defaults are `opus`, `high`, 3, 2, 30, 600, `Claim as usual`, pause off). Cleanup restores them.

- **Settings line.** In navigation `Settings`, link `Factory` carries the settings line under its name. It matches the rows' values.
- **Model.** Fill textbox `Model` with `fm-settings-factory-model`. Region `Unsaved changes` appears reading `1 change` with the line `Model opus → fm-settings-factory-model` (`<old>` is the saved value), with buttons `Discard` and `Save 1 change`.
- **Review bar.** Also fill textbox `Effort` with `fm-settings-factory-effort` and click switch `Claim new issues` (it is now off and reads `Paused`). The bar now reads `3 changes` with lines `Claim new issues on → off`, `Model opus → fm-settings-factory-model`, `Effort high → fm-settings-factory-effort`, and the button reads `Save 3 changes`. 
- **Claim new issues, Effort and Model: save.** Click button `Save 3 changes`. The bar disappears; the settings line does not mention the pause. Switch `Claim new issues` is off and reads `Paused`, and `Model` and `Effort` hold the typed values.
- **Settings line, after save.** Link `Factory` in navigation `Settings` now shows `fm-settings-factory-model · fm-settings-factory-effort effort · …`.
- **Steppers.** Click button `Raise Runs at once`: spinbutton `Runs at once` goes up by one, the bar reads `Runs at once <old> → <old + 1>` and one paler bar joins the row's green ones. Click button `Lower Runs at once`: the value is back, the bar leaves. Click button `Lower Poll seconds`: the value drops by 5 and the readout beside it says so (`every 40 s` from 45). Click `Discard`.
- **Runs at once.** Fill spinbutton `Runs at once` with `4`, click `Save 1 change`. The bar leaves and the settings line reads `4 runs at once`.
- **Gates at once.** Fill spinbutton `Max gates` with `3`, click `Save 1 change`. The settings line reads `3 gates at once`.
- **Poll interval.** Fill spinbutton `Poll seconds` with `20`, click `Save 1 change`. The settings line reads `looks every 20s`.
- **Feedback interval.** Fill spinbutton `Feedback seconds` with `300`, click `Save 1 change`. The settings line reads `feedback every 300s`.
- **When the model pool is spent.** Select `Hold back issues without priority:high` in combobox `When the model pool is spent`. The bar reads `When the model pool is spent Claim as usual → Hold back issues without priority:high`. Click `Save 1 change`. The bar leaves and the combobox keeps that choice (the settings line does not show it).
- **Refusal.** Fill spinbutton `Poll seconds` with `5`, click `Save 1 change`. Text `the poll interval is a whole number of seconds from 10 to 60` shows beside the `Poll interval` row and as an alert in the bar, which keeps the change (`Poll interval 20 → 5`). Fix by filling `20` again; the bar then clears (value equals the saved one).
- **Discard.** Fill textbox `Model` with `fm-settings-factory-discard`, click button `Discard`. The bar goes and `Model` shows the saved value.
- **From the jump palette.** Press `Cmd+K` (`Ctrl+K`) and type `poll`. Section `Settings` leads the list with option `Poll interval`, which reads `Factory` and the saved poll seconds. With a wide window the preview names `Settings › Factory`, the row's help, and `Now: <seconds>`. Press `Enter`: the palette closes, the URL is `/settings/factory#poll_seconds`, spinbutton `Poll seconds` has the keyboard focus, and its row is in view with a brief outline. Open the palette again, type `poll` and press `Enter` again: the row is scrolled to and focused again.
- **Leave guard.** Fill `Model` with `fm-settings-factory-leave`, click link `Projects` in navigation `Settings` (its accessible name is `Projects 1 project · factory on 0`, so match by prefix). A confirm dialog reads `You have unsaved changes. Leave and lose them?`; dismiss it (`"$PWCLI" -s=<session> dialog-dismiss`). The URL stays `/settings/factory`, `Model` still holds the typed text. Click `Discard`.
- **Status.** Inside region `Factory`, after the form, region `Status` holds heading `Status` and region `demo`, which reads `Factory off` and nothing else: no `GitHub credential` line, no `Model pool` line, no lists. List `Workspaces the tidy will not archive` is absent. The region has no textbox, checkbox or button. Fill textbox `Model` with `fm-settings-factory-status`: region `Unsaved changes` lists only the `Model` line and never mentions Status. Click `Discard`.
- **Persistence.** Reload `/settings/factory`. Every saved value from the steps above is still in its field, and no bar shows. The settings line under link `Factory` in navigation `Settings` reads the same values.
- **Cleanup.** Set `Claim new issues` on, `Model` and `Effort` to their starting values, `Runs at once` `3`, `Max gates` `2`, `Poll seconds` `30`, `Feedback seconds` `600` and the pool choice to `Claim as usual`, then click `Save N changes`. Reload: every row shows its starting value and the settings line under link `Factory` in navigation `Settings` is back to `opus · high effort · 3 runs at once · 2 gates at once · looks every 30s · feedback every 600s`. Reverting all eight rows at once reads `Save 8 changes`.

## Gotchas

- Three controls are named differently from their rows. Row `Gates at once` is spinbutton `Max gates`, row `Poll interval` is `Poll seconds` and row `Feedback interval` is `Feedback seconds`, and their step buttons take those names (`Raise Max gates`). `Runs at once`, `Model`, `Effort`, `Claim new issues` and the pool combobox use their row label.
- Link `Factory`'s accessible name includes its settings line. Scope to navigation `Settings` and match by prefix. The top bar's `Settings` link and the nav share the name, so scope the top-bar one to role `banner`.
- Nothing is sent as you type. A saved value is proven by the bar leaving plus a reload, not by the button alone.
- Model is trimmed on save and a custom model is free text; the daemon may refuse a value, and it refuses an unknown effort. If it does, the reason shows beside Save or the row and the edit stays, so check the bar before assuming it saved.
- `Cmd+,` opens `/settings` (Factory) only when focus is outside a field; click link `Foundry` in banner first. See [settings-browser](settings-browser.md).
- The left-edge mark on edited rows, the slot bars and the switch's dot are visual only; the accessibility snapshot shows none of them. `Claim new issues` is a checkbox drawn as a switch (role `switch`, checked while claiming).
- A step button does not check the range: `Lower Poll seconds` at 10 gives 5, and the daemon refuses it on Save as it would a typed 5.
- A refused save logs a 422 in the browser console; that is the refusal, not a fault.
- Typing a value equal to the saved one (including `05` for `5`) lists no change.
- A blank number is sent as null and refused by the daemon.
- If another tab or machine changes a field you are editing, its row turns amber and Save reads `Look again`. Not reproducible in one browser; it needs a second client.
- Claim new issues and the pool setting have no visible effect without a project whose factory is on, which needs GitHub and a labelled issue. Only the saved value is provable here. The pool choice saves on the single-machine stack here; it may be refused if the acting coordinator is an older version.
- If the factory overview cannot be read (`Could not read the factory settings: …`), the form is absent. That depends on the daemon answering, not on GitHub; this is not expected in the fresh stack but the page shows `Loading…` first.
- The per-project switches are in Settings → Projects, not here. The live state of runs and slots is on the [Flow](flow.md) board, not here.
- `demo`'s factory cannot be turned on here: its repo is a local path, not a `https://github.com/<owner>/<repo>` URL, so Settings → Projects refuses the switch (`the factory of "demo" cannot be turned on: its repo URL does not start https://github.com/ …`) and nothing is saved. So `demo`'s Status stays `Factory off`, with or without a GitHub login.
- Most of region `Status` needs what this stack lacks. A project whose factory is on (GitHub logins and a labelled issue) shows `GitHub credential: …`, the lease line (`Holds the lease at generation N, on <machine>` or `Idle here: <machine> holds the lease at generation N`), `Model pool: …`, `Workspaces still to be removed`, `Foreign claims` and the `factory.owner` note. A refusal in `Workspaces the tidy will not archive` needs the tidy to refuse a workspace, which needs GitHub to answer about its branch. A second machine's lines need a second machine. None of these was driven here; the unit tests in `web/src/SettingsFactoryStatus.test.tsx` cover them.
- `No factory status yet.` shows only with no project and no refusal. The stack always adds `demo`, so it does not show here.
