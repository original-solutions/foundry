# Settings: Factory

A user sets the factory's fleet-wide settings: whether it claims new issues, the model and effort a run starts with, how many runs and gates go at once, what it holds back while the model pool is spent, and how often it looks for issues and for feedback. Edits wait in a bar at the foot of the page until saved. A `Right now` panel counts what is going, and a `Status` section under the form shows what the factory is doing in each project, with a button that helps a repo with no factory config get one.

Source: web/src/SettingsFactory.tsx, web/src/FactoryDial.tsx, web/src/factoryFields.ts, web/src/ModelPicker.tsx, web/src/dial.ts, web/src/slots.ts, web/src/SettingsFactoryStatus.tsx, web/src/CreateConfig.tsx, web/src/StatusFleet.tsx, web/src/factoryReadout.ts, web/src/landing.ts, web/src/ReviewBar.tsx, web/src/SettingsMap.tsx, web/src/SettingsPage.tsx, web/src/settingsNav.ts

## Sub-features

- **Settings line**: under link `Factory` in navigation `Settings`, a line reads the saved values, such as `opus · high · 3 runs · 2 gates`.
- **Claims banner**: title `Claiming new issues` with switch `Claim new issues`. On, it is green with a green dot, reads `On` and says `Active runs finish if turned off`. Off, it is a plain card with a grey dot, reads `Off` and says `Active runs will finish.`. Under the title: `<n> of <max> runs going · <n> of <max> gates checking`, built from the saved values, then `· looks for issues every <s> s` while claiming is saved as on. On a phone the lines under the title are `<n> of <n> slots busy`, `<n> building · <n> in review` and a bar of the slots, then `Turning this off lets active runs finish.` or `Active runs will finish.`. The banner follows the switch before a save and is outlined while the change waits. Off stops every project from claiming new issues and pauses every project's merge queue; the queue's own settings are in [settings-projects](settings-projects.md).
- **Runs** (region `Runs`, `What each run starts with, and how many run at once`):
  - `Model`: button `Model` showing the model, which opens the shared model picker (textbox `Search models`, group `Models` with `opus`, `sonnet`, `haiku`, `fable`, then `claude-opus-5-6`, `claude-opus-5-5`, `claude-sonnet-5-6`, `claude-sonnet-5-5`, `claude-haiku-5-5`, `claude-haiku-4-5-20251001`, `claude-fable-5-2`, `claude-fable-5-1`, and `Custom model…`). A Claude build and every review and gate session start with it; builds set to Codex start with the `Codex model` set under **Build agent**.
  - `Effort`: radiogroup `Effort` with `low`, `medium`, `high`, `xhigh`, `max`. The arrow keys move the choice and wrap.
  - `Runs at once`: spinbutton `Runs at once`, with a bar and `<n> going now`. At 0 it reads `No run starts while this is 0.`
  - `Gates at once`: spinbutton `Max gates`, with a bar and `<n> checking now`. At 0 it reads `No gate starts while this is 0.`
- **When the model pool is spent**: combobox `Hold back` with `Nothing` (default) and `Issues without priority:high`. On a phone, while it is `Issues without priority:high`, the card adds `Matching issues wait until an account is available.`
- **Timing**: `Look for issues every` is spinbutton `Poll seconds` with unit `s`, 10 to 60. `Check PRs for feedback every` is spinbutton `Feedback minutes` with unit `min`, saved in seconds.
- **Build agent** (region `Build agent`, `The Director always uses fable.`): combobox `Build agent` with `Claude` (default) and `Codex`. On `Codex` two more rows show, `Codex model` and `Codex effort`, and both are needed.
- **Steppers**: buttons `Lower <name>` and `Raise <name>` either side of each spinbutton (`Lower Runs at once`, `Raise Max gates`, `Lower Poll seconds`, `Raise Feedback minutes`). One step is 1 for runs and gates, 5 seconds for the poll and 1 minute for feedback. A step is an edit like typing.
- **Right now**: complementary region `Right now`, beside the heading on a wide screen and after `Status` in a narrower window: `Slots` (`<n>/<room>`, and `<n> freeing up` while runs are stopping), `Building`, `Gate` (`<n>`, `of <max> allowed`), `Waiting`. The room is the saved `Runs at once`, or the sessions the online machines may hold when that is fewer. A paused or offline machine, and Vims, add only the runs they still hold. A machine holding more runs than its limit, lowered under them, counts every run it holds. It stays `Runs at once` while a project has **Overflow to Vims** on or an online, unpaused machine has no session limit. Under the card: `Changes apply to the next run claimed. Runs already going keep the settings they started with.` and, below that, `The exception is a new model or effort: a run already going uses it for its next review or gate session, and a run on Claude also uses a new effort for its next build round.`
- **Related settings**: region `Related settings` with links `Project overrides` (Settings → Projects) and `Machine limits` (Settings → Machines).
- **Below a wide screen** (under 1280px): the order, on screen, for Tab and for a screen reader, is the banner, `Runs`, `When the model pool is spent`, `Timing`, `Related settings`, `Build agent`, `Status`, `Right now`. On a phone a row's help is closed, and button `About <row label>` opens it under the row.
- **Locked by an older coordinator**: when the acting coordinator speaks a protocol older than `MIN_PROTOCOL`, every field is disabled with `A factory setting can be edited once the acting coordinator speaks protocol <n>`.
- **Review bar**: region `Unsaved changes` lists each edit as `<label> old → new` (`Claim new issues on → off`, `Look for issues every 30 s → 25 s`, `Check PRs for feedback every 10 min → 11 min`), with buttons `Discard` and `Save N change(s)`. It comes after the last part of the page, `Status` on a wide screen and the notes under `Right now` in a narrower window, and stays at the foot of the view while you scroll. `Gates at once` and the other rows use their row labels here. After a save or a discard the bar leaves and status `Changes saved.` or `Changes discarded.` is read to a screen reader.
- **Refusal**: the daemon's reason for a refused value shows under its row and in the bar; the edit stays.
- **To do count**: link `Factory` in navigation `Settings` has the badge `N to do` when `Status` has something to do.
- **Status**: region `Status` under the form and above the review bar, never in it. It sorts projects into up to three groups with counts: `Needs a look · N` (cards with each status line and a `→` line saying what to do), `Running · N` (grouped by the machine holding each lease, one line per project with `generation <n>`; the word `generation` is a button that defines it) and `Factory off · N` (list `Factory off`, one region per project). The status lines cover the lease and why it is idle, `GitHub credential: …`, `Model pool: …` with what `Hold back` does about it, `factory.owner`, `Workspaces still to be removed` and `Foreign claims`. List `Workspaces the tidy will not archive` follows, and is left out when empty. With no project and no refusal it reads `No factory status yet.`
- **Create the config**: button `Create the config` in a `Needs a look` card, only while the project is idle because its default branch has no `.dw/config.yml`, or one with no `factory` key. It reads `Checking…` while it asks a machine that holds a token for one of the project's logins, then opens `New task` with the project picked and the setup task in the box; nothing starts until `Start`. Otherwise it says `The repo has a config now. The factory reads it within a few minutes.`, `<repo> has no commits yet.`, or `The config could not be checked.` with the button reading `Try again`.
- **Leave guard**: leaving the page with unsaved edits asks `You have unsaved changes. Leave and lose them?`.

## How to get to it (user POV)

- Link `Settings` in the top bar (the bottom bar on a phone), then link `Factory` in navigation `Settings`. `/settings` shows Factory by default.
- URL `/settings/factory`.
- `⌘,` / `Ctrl ,` with nothing focused.
- In the jump palette (button `Jump to`, or `⌘K`), type a field's words: option `<row label>` reading `Factory` and the saved value opens `/settings/factory#<field>` at that row (`paused`, `pool`, `model`, `effort`, `max_runs`, `max_gates`, `poll_seconds`, `feedback_seconds`, `agent`, and while builds are on Codex `codex_model` and `codex_effort`). `poll` still finds `Look for issues every`.
- Per-project settings (Factory, GitHub login, priority, model, effort, allowed machines, merge queue) are in Settings → Projects.

## Driving it

Preconditions:

- The app from the README's `Run the app`, open on `/settings/factory`. No GitHub token is needed to open or save.
- Starting values on a fresh stack: claiming on, `opus`, `high`, 3, 2, `Nothing`, 30 s, 10 min.

- **Layout.** Region `Factory` holds the banner `Claiming new issues` with switch `Claim new issues` checked and `0 of 3 runs going · 0 of 2 gates checking · looks for issues every 30 s`, regions `Runs`, `When the model pool is spent`, `Timing`, `Build agent` and `Status`, region `Related settings` with links `Project overrides` and `Machine limits`, and complementary region `Right now` reading `Slots 0/3`, `Building 0`, `Gate 0 of 2 allowed`, `Waiting 0`. There is no `Use default` button.
- **Claims, model and effort.** Click switch `Claim new issues`: the banner loses its green and reads `Off` and `Active runs will finish.`, and the bar reads `1 change` with `Claim new issues on → off`. Click button `Model`, then `sonnet` in the dialog, then radio `max`. The bar lists `Model opus → sonnet` and `Effort high → max`. Click `Save 3 changes`. The bar goes, the banner still reads `Off` and no longer says `looks for issues`, and the settings line reads `sonnet · max · …`.
- **Effort by keyboard.** With `max` chosen, press `ArrowRight` on it: `low` is chosen and the bar reads `Effort max → low`. Click `Discard`.
- **Builds on Codex.** Select `Codex` in combobox `Build agent`: rows `Codex model` and `Codex effort` appear. Click the save: `Choose a Codex model and an effort for builds.` shows under the row and in the bar. Fill textbox `Codex model` with `gpt-5.6-sol`, select `medium` in combobox `Codex effort` and click `Save 3 changes`: the bar goes, the settings line starts `gpt-5.6-sol · medium`, and a reload keeps all three. Select `Claude` and save: the two rows go.
- **Steppers.** Click `Raise Runs at once`: the value is 4 and the bar reads `Runs at once 3 → 4`. Click `Lower Runs at once`: the bar goes. Click `Lower Poll seconds`: 25, `Look for issues every 30 s → 25 s`. Click `Raise Feedback minutes`: 11, `Check PRs for feedback every 10 min → 11 min`. Click `Discard`.
- **Zero.** Fill `Runs at once` and `Max gates` with `0`: `No run starts while this is 0.` and `No gate starts while this is 0.` show. Click `Discard`.
- **Numbers.** One at a time, fill and click `Save 1 change`: `Runs at once` `4`, `Max gates` `3`, `Poll seconds` `20`, `Feedback minutes` `5`. The settings line ends `4 runs · 3 gates`, the banner reads `0 of 4 runs going · 0 of 3 gates checking` while claiming is saved as off, and `Right now` reads `0/4` and `of 3 allowed`.
- **Hold back.** Select `Issues without priority:high` in combobox `Hold back`. The bar reads `Hold back Nothing → Issues without priority:high`. Click `Save 1 change`; the choice stays.
- **Refusal.** Fill `Poll seconds` with `5`, click `Save 1 change`. `the poll interval is a whole number of seconds from 10 to 60` shows under the row and in the bar, which keeps `Look for issues every 20 s → 5 s`. Fill `20`: the bar goes.
- **Discard.** After any edit, click `Discard`. The bar goes and status `Changes discarded.` is present.
- **From the jump palette.** Press `⌘K`, type `poll`: option `Look for issues every` reads `Factory` and `20 s`, and the preview reads `Settings › Factory` and `Now: 20 s`. Press `Enter`: the URL is `/settings/factory#poll_seconds` and `Poll seconds` has focus. The same with `hold back` (`#pool`, combobox focused), `claim new` (`#paused`, switch focused) and `feedback` (`#feedback_seconds`, `Feedback minutes` focused).
- **Leave guard.** Fill `Runs at once` with `9`, click link `Projects` in navigation `Settings` (match by prefix). Dismiss the confirm `You have unsaved changes. Leave and lose them?`: the page stays and the field reads `9`. Click `Discard`.
- **Status.** Region `Status` holds heading `Factory off · 1`, list `Factory off` and region `demo` reading `Factory off`. Link `Factory` has no `to do`.
- **Related settings.** Click link `Project overrides`: the URL is `/settings/projects`. Go back and click `Machine limits`: `/settings/machines`.
- **On a phone.** At 390 wide, click button `About Runs at once`: `How many runs build at the same time across the fleet.` shows under the row. The page does not scroll sideways.
- **Persistence.** Reload. Every saved value is still there, the banner still reads `Off` and no bar shows.
- **Cleanup.** Click switch `Claim new issues`, choose `opus` and `high`, fill `3`, `2`, `30` and `10`, select `Nothing`, click `Save 8 changes`, reload: the banner is green and the settings line is back to its starting text.

## Gotchas

- Three controls are named differently from their rows: `Gates at once` is spinbutton `Max gates`, `Look for issues every` is `Poll seconds` and `Check PRs for feedback every` is `Feedback minutes`. Their step buttons take the same names.
- Link `Factory`'s accessible name includes its settings line. Scope to navigation `Settings` and match by prefix.
- Button `Model` needs an exact match.
- Nothing is sent as you type. A saved value is proven by the bar leaving plus a reload.
- A blank `Feedback minutes` shows in the bar as `10 min → empty`, and the save is refused with `the feedback interval is a whole number of seconds from 0 to 18446744073709551615`. Other blank numbers were not driven.
- A refused save logs a 422 in the browser console; that is the refusal, not a fault.
- The bars, the banner's colour and outline and the edited row's mark are visual only.
- A field changed elsewhere while you edit it, with `Look again`, was driven on Settings → Projects only.
- The stack has no Codex account, so `Codex model` is a plain textbox here. The pickers a machine that reports Codex models gives, and a build on Codex, were not driven.
- Nothing builds here, so `Right now` stayed at zero: an amber full `Slots`, `<n> freeing up`, `avg <n> min`, `+<n> blocked` and a part-filled bar were not driven.
- The older-coordinator lock was not driven.
- `demo`'s Status stays `Factory off` here. Most of `Status` needs a project whose factory is on, which needs a GitHub login and a GitHub repo; a second machine's lines need a second machine. None of these was driven; `web/src/SettingsFactoryStatus.test.tsx` covers them. `Create the config` is the exception: it was driven on a daemon started by `web/e2e/factory-daemon.ts`, with its stand-in for GitHub, after removing `.dw/config.yml` from the repo's default branch. The stand-in does not answer the config check, so `The config could not be checked.` came from the daemon and the other three answers were stubbed in the browser; `web/src/CreateConfig.test.tsx` covers them all. `No factory status yet.` needs no project at all and was not driven.
