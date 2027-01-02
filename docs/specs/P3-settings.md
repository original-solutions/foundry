# P3: Settings

Product: Foundry, a dark software factory that also runs manual sessions.

Status: design approved in chat on 2026-11-28, then reviewed the same day by a council of four models (Claude, Gemini, Grok, Sol) against `main` at v0.11.1. Their agreed changes are in. See [docs/specs/README.md](README.md) for build status.

## Why

Settings are spread over five places. The factory's settings sit in a fold on the Factory view, and each project's factory controls appear there and in a dialog opened from the Composer. Machine limits, priority, rename, add and remove are mixed into the machines board with live status, and the sidebar renames a machine in place. Notification choices live in the alerts bell's popover. The update checklist sits in the header. The theme is a toggle in the sidebar.

Some settings have no UI at all. A machine's GitHub tokens, its default GitHub login and its gateway keys can only be changed by running `foundryd` on that machine. When the factory reports that no machine holds a project's login, the fix today is to SSH into a machine. Setting a gateway key also needs a restart of `foundryd` before sessions can start.

## Goal

One Settings page, with categories on the left and a page of settings on the right. It holds the controls listed under "What moves", and the credential controls of every machine in the fleet, from a browser on any of them.

Done when every control listed under "What moves" works from Settings, the old spots hold only a summary or a link, and a GitHub token or gateway key can be stored on another machine from the UI and used by its next session without a restart.

## Scope

In:

- A `/settings` route with grouped categories, a summary of each category's values in the nav, and a review bar for changes to shared settings.
- Moving the existing controls listed under "What moves" into Settings.
- A page per machine, holding its shared settings, its waiting update, and what it keeps in its own secret store.
- Storing a GitHub token, a gateway key or a gateway management key on any machine from any machine, and naming a machine's default GitHub login. All write-only.
- A gateway key that takes effect at the next session start, with no restart, and an old key that stays hidden while a session that started with it runs.
- Showing on each project which machines report holding its GitHub login.

Out:

- Removing a token, except one stored for a git host other than GitHub (`gitlab:<login>`, `bitbucket:<account>`, `service:<hostname>`), which `POST /api/machines/{id}/secrets/clear` takes and the Credentials page removes. Token expiry and token scopes.
- One action that applies a value to every machine at once.
- Search across settings beyond the jump palette's entries (`settings-clarity.md`, SC15), and an overlay mode for Settings.
- Install-time configuration (`FOUNDRY_PORT`, `FOUNDRY_HOME`, `FOUNDRY_GATEWAY_URL`) and a repo's `.dw/config.yml`. They stay where they are.

## Decisions

| # | Topic | Decision |
|---|-------|----------|
| S1 | Layout | Categories on the left, grouped by what a person comes to do: Operations (Factory, Projects, Schedules, Machines), Intelligence (AI accounts, Skills, Director, Council), Review Gates (Review Gate, Council Review Gate), Integrations (Credentials, Vims) and Personal (This browser, Labs). A page keeps its address whichever group it is in. Each group's heading has its own icon and colour, and the open entry takes its group's colour; `groupLooks` in `web/src/settingsNav.ts` names them and the `--set-*` values in `web/src/index.css` hold them. A page of rows on the right: label and help on the left of each row, control on the right. Every page shares one frame: its name, one sentence on what it holds, and its add button at the top right where it has one, then its sections, each under a small heading with a rule beneath. The AI accounts page's design sets the frame's inset, type and palette |
| S2 | Nav summaries | Each nav entry has a second line with its current values, built from state the page already holds. Nothing extra is fetched for it, except that Schedules reads `GET /api/schedules` for its next run, and Review Gate reads `GET /api/review-gate/settings` for its count of personas |
| S3 | Machines | A page per machine, opened from the list on the Machines page. The nav lists no machines. The Machines page itself holds only that list and what spans the fleet |
| S4 | Login coverage | The open project in Projects says which machines report holding its login |
| S5 | Saving | Three rules, by where a value lives. See "Saving" |
| S6 | Old spots | Consolidate. Each old spot keeps a one-line summary or a link to its Settings page, not a second copy of the controls |
| S7 | Access | The same as P1: anyone on the tailnet who can open the UI can change settings, as they can already add or remove a machine or open a shell on any machine |
| S8 | Replaced secrets | A session keeps the secrets it started with in a `0600` file in its own folder for its life, so an old value stays hidden after a restart that adopts the session |

## Navigation

Routes:

- `/settings`, which opens the first category, Factory.
- `/settings/$category`, where the category is `factory`, `projects`, `schedules`, `machines`, `accounts`, `skills`, `director`, `council`, `council-gate`, `credentials`, `browser`, `labs` or `watching`. `watching` has no menu entry: This browser links to it and is marked open while it shows. `notifications`, `appearance` and `keyboard` were pages once, and open `browser` at `#notifications`, `#theme` and `#keyboard`, or at the hash the address already has. Vims is at `/settings/integrations/vims`, and `/settings/integrations` opens it too.
- `/settings/machines/$machine`, where `$machine` is the machine's id.

Ways in:

- A gear button beside the theme button, in the sidebar and in the rail.
- A "Settings" entry in the jump palette, and one entry per category.
- One jump palette entry per setting, listed only once something is typed: the Factory fields, the fleet's three limits (`Machines › All machines`), each listed machine's three limits, the Vims fields, the three notification choices, the theme, each Labs experiment and Detailed sessions. An entry shows its label, its page (`Factory`, `Machines › studio`) and its value now, and is found by its label, page, help text or value. One whose label holds every typed word comes right after the views and actions; one found only some other way comes after the terminals, under a "More settings" heading. Picking one opens its page at `#<field>`, and the page scrolls that row into view, focuses its control and lights the row once, as a machine page does for its links. Picking the same one again lands again. The theme entry opens This browser at Theme. When nobody is watching has a page entry of its own.
- `⌘,` (Ctrl+, off macOS), with the same guard as `?`: not while the focus is in a text field or a terminal.

The nav:

```
OPERATIONS
  Factory    2 to do       opus · high · 3 runs · 2 gates
  Projects   1             3 projects · 1 stopped
  Schedules  1 paused      2 daily · 1 weekly · next 09:00 tomorrow
  Machines   1 offline     3 machines · Vims
INTELLIGENCE
  AI accounts  1 at limit  Claude · Codex
  Skills     2 new         12 skills
  Director                 running
  Council                  2 voting members
REVIEW GATES
  Council Review Gate      Shadow · 3 seats · 3 lenses
INTEGRATIONS
  Credentials              Services and tokens
  Vims                     8 vCPU
PERSONAL
  This browser  no webhook  notifications · dark · keys
  Labs                     Experimental features
```

The middle column is the entry's badge, drawn beside its name, and the last is the caption under it. The menu and its look are the `Settings Nav` layer of [settings-design.md](settings-design.md)'s frames. Factory's caption is `settingsLine`. A badge appears only while it has something to say: Factory's `N to do`, the count of stopped projects, paused schedules, machines offline, paused or with an update ready, accounts at their limit, new lessons, and `no webhook` while no machine holds one once When nobody is watching is set up. Each badge is a word or a count as well as a colour, and where it shows only a count its accessible name and its tooltip hold the words. With more than one kind on Machines, each badge shows its count. The menu lists no machines: the Machines page does.

Below 720px the nav is hidden and a page has a back link above it, `‹ Settings`. It opens the whole nav in a dialog named "All settings": every group with its name, and every entry with its badges and caption, the open page marked and focused. Picking an entry opens its page and closes the dialog. A machine's page, an open project, its Workflow page and When nobody is watching go back to their parent instead: `‹ All machines`, `‹ All projects`, the project's name and `‹ This browser`. There a sliders icon named "All settings" at the right end opens the same dialog, so every category is at most two presses away.

Browser settings belong to the address the page was opened from. Opening the UI from another machine's address can show different ones.

## What moves

| Today | Moves to | What stays behind |
|-------|----------|-------------------|
| Factory view's "Settings for every project" fold (`SettingsFold`, `FleetSettings`) | Settings → Factory | The fold's summary line, as a link to Settings → Factory |
| Factory view's per-project controls (`ProjectFactoryControls` in `Factory.tsx`) | Settings → Projects | Each project's status, with a link to its block in Settings → Projects |
| Projects dialog (`Projects.tsx`), opened from the Composer's Projects chip and its "Add a project" link | Settings → Projects | Both Composer links open `/settings/projects` |
| Machines board: limits dialog, priority order, Add machine, remove | Settings → Machines and each machine's page | The board keeps status, sessions, load and Start task. Each machine card gets a "Settings" link to that machine's page |
| Sidebar's rename control (`Sidebar.tsx`) | That machine's page | The machine's name links to its page |
| Header update checklist (`UpdateBadge.tsx`) | Settings → Machines | The header keeps its one-line summary, as a link |
| Alerts bell popover's notification choices (`NotifyButton`) | Settings → This browser, under Notifications | The bell keeps its icon and alerts and links to Settings → This browser |
| Theme toggle | Settings → This browser, under Theme, shows the same choice | The toggle stays. Both use one theme state, so each shows the other's change at once |
| KeySheet | Settings → This browser, under Keyboard, lists the keys of its Anywhere group in shorter words of its own, read-only | `?` still opens the sheet, and so does All shortcuts → |

The launchpad's first step (`FirstRepo`) stays where it is. It is the first-run flow, not project management.

The Composer's draft (the task, base, model, machine and workspace name) and its project choice live above the route, so they are still there on return from Settings. A project added from Settings during that visit is the chosen project on return, as the dialog's `onAdded` does today.

## Pages

Factory: "How every machine runs work. Shared by the whole fleet, so a change here applies everywhere." The page looks as the `factory` and `factory-off` frames of [settings-design.md](settings-design.md) draw it. It fills the width of the settings pane, with a "Right now" panel beside the heading on a wide screen and after everything else in a narrower window. On a phone that sentence moves from under the heading to below the panel and its notes.

At the top, a banner, "Claiming new issues", says whether the fleet claims them: green, with a switch that reads On and "Active runs finish if turned off" beside it, or a plain card, with a switch that reads Off and "Active runs will finish." beside it. Under the title it reads "<n> of <max> runs going · <n> of <max> gates checking", and while claiming is on "· looks for issues every <s> s". On a phone it counts the slots busy and the runs building and in review instead. The switch is the fleet's Claim new issues, and goes through the review bar like the rest.

Under it, three groups. Runs, "What each run starts with, and how many run at once": Model, Effort (one segment per effort), Runs at once and Gates at once. When the model pool is spent: Hold back, with Nothing or Issues without priority:high. Timing: Look for issues every (10 to 60 seconds) and Check PRs for feedback every, edited in minutes and saved in seconds. Each number has Lower and Raise buttons either side of its field, one step each (1 for runs and gates, 5 seconds for the poll, 1 minute for feedback), and its unit inside the field. Runs at once and Gates at once each draw a bar of the slots in use, "<n> going now" and "<n> checking now"; on a phone the words stand without the bar. On a phone each row's help opens from a button beside its label.

After the groups, Related settings links to Projects ("Project overrides"), Machines ("Machine limits") and Review Gate. On a wide screen it sits under Right now instead. Then Build agent, "The Director always uses fable.": Build agent, with Codex model and Codex effort under it while it is Codex. The projects' status cards follow. In a narrower window the parts are read and tabbed through in the order they are drawn.

Right now: Slots (the runs holding a slot, of the runs the fleet can hold: Runs at once, or the sessions the online machines may hold when that is fewer, where a paused or offline machine, and Vims, add only the runs they still hold, and a machine holding more runs than its limit counts them all; it stays Runs at once while a project has Overflow to Vims on or an online, unpaused machine has no session limit; amber when every slot is taken, and "<n> freeing up" while runs are stopping), Building (with the average minutes of the runs building), Gate ("of <max> allowed") and Waiting (with "+<n> blocked"). Under it: "Changes apply to the next run claimed. Runs already going keep the settings they started with." and, below it, "The exception is a new model or effort: a run already going uses it for its next review or gate session, and a run on Claude also uses a new effort for its next build round."

Projects: "Set defaults for current and future projects. Select a project to override individual settings." The page fills the width of the settings pane. Five settings have a default for all projects and a value per project: GitHub login, Factory, Priority, Model and Effort ([project-defaults.md](project-defaults.md)).

The list: "<n> projects", then "<n> use every default · <n> have overrides" (with "uses" and "has" for one), and on the right Default GitHub login, a select of the logins the fleet's machines hold. Under it, one card. Its first row, All projects ("Select a project to edit its settings."), holds the defaults of Factory (Enabled or Disabled), Priority, Model and Effort. A row per project follows: a chip of its name's letters in the colour of the project's place in the list (the chip Schedules and a machine's page show), its name, and one status line (how many issues are building, freeing up, in the gate, ready and blocked, "1 building, first attempt" for a single build on its first try, "idle · #97 waits on #73" when all that is ready is blocked, "2 in review" and "1 needs attention" for runs that hold no slot, "done for now · nothing ready" when the factory has no run at all, "factory off", or, in red, what stops it or needs an action, such as "stopped · .dw/config.yml is missing"), then one mark per setting, a ring when it follows the default and a chip with its own value when it overrides it, joined by a line down each column. An override that has no column, GitHub login or Council review, is named beside the project's name, as "Council review: Advises", and is cut there when the name needs the room. Runs in review and runs that need attention are named after any other count. Only while the factory is on and the project is idle because its default branch has no `.dw/config.yml`, or one with no `factory` key, its row also has the button Add config, which checks the repo and opens New task with the setup task. A legend under the card reads Uses default and Project override, then the priority line: "Priority: a free slot goes to the project furthest below its share. High takes about twice Normal's share, Low about half." Under that are the links Director responses, GitHub logins and Factory settings. Text too long for its cell is cut there, and no column moves. Clicking a project row opens it, at `/settings/projects#project:<id>`, so Back returns to the list and a link opens the project. Where the pane is too narrow for the columns, the page follows `mobile-projects` and `mobile-project` in [settings-design](settings-design.md): the count, the defaults in one card, then the projects under Project overrides and Using defaults, each with its own values at the right, "Stopped" only when something stops the factory, and Create the config in place of Add config.

A project: a breadcrumb, "All projects / <name>". On the left, where the pane has room for it, All projects ("Return to shared defaults") and the list of projects with the open one marked. On the right, the project's name, "<n> overrides · <n> inherited settings", Reset all to defaults and a `…` menu holding Rename and Remove, then what stops its factory and what to do about it. A table with the columns Setting, All projects and the project's name has one row per setting, and under Effort a Council review row, whose default is the one set on Settings → Council Review Gate ([council-decisions.md](council-decisions.md)): the default's value, then "Inherited" with Override, or the project's own value with Use default. Override starts from the default's value and keeps it until it is changed, so a project can hold a value equal to the default and not follow it. Use default follows the default again, and Reset all to defaults does that for every setting. A Council review saved here counts as an override, and its Use default and Reset all to defaults clear it, also while the project's `.dw/config.yml` sets another one: the row then shows the file's value and names the saved one. Under it: "Overrides apply only to <name>. Choose Use default to follow future changes to All projects." The table's last row is Build workflow, which reads "Set per project" under All projects: a select of `factory-build` and the skills the project's allowed machines hold, or every machine's when none is ticked, with the machines that lack the chosen one named under it, and under that, when the chosen one is not `factory-build`, the machines with no `factory-build`, which a gate that runs its checks on a machine still needs ([P2-factory.md](P2-factory.md), `ProjectFactory.builder`). Under the table are the links GitHub logins, Factory settings and Workflow. Then the project's runs, its Director login with its coverage line, its allowed machines, its Vims settings, its merge queue and its factory config, as before.

A default changed on All projects goes through the review bar with the number of projects that follow it, and they follow it when it is saved. An override in the same save counts: that project is not among the followers.

Before the fleet has its defaults for GitHub login, Factory and Priority ([project-defaults.md](project-defaults.md), PD8), the three read "Not set yet" and are disabled, with the reason under them. Each project's own value of them is shown plain, neither inherited nor an override, and can be edited.

The Workflow page: the links under an open project's settings table include `Workflow`, which opens the region `<project> · Workflow`. The page shows how the factory takes an issue of this project to merged. It only reads, and links to the setting that decides each part.

- The stages in order: Intake, whose row is "Approval, triage", Build, Gate, Review, Land, Recover and Issues.
- Build names the skill that builds the project's issues, and `Change` opens the project's Build workflow row ([P2-factory.md](P2-factory.md), "The build workflow").
- Gate and Review come from the project's `.dw/config.yml`, and each reviewer reads `Decides` or `Advises`. A file that cannot be read shows the alert "The factory config cannot be read, so the gate and the reviewers are not shown." with the reason.
- `Factory config`, `Run settings` (the merge queue), `Director`, and in Review `Open Review Gate` and `Open Council` land on the setting that decides. `Director` lands on `Run needs info` when the Director does nothing for the project, and on `Run the Director` when it does.
- `Back to <project>` returns to the project.

Its pictures are in [workflow/](workflow/), in light and dark, as PNG and as pen.dev `html-css` with each layer's name in `data-pencil-name`: `workflow-light`, `workflow-dark`, `mobile-workflow-light` and `mobile-workflow-dark`. They are the frames `Settings · os-people-hub · Workflow` and `Mobile · os-people-hub · Workflow` of `~/Documents/foundry-board.pen`. The frame wins on looks and this spec on behaviour. Names and counts in them are samples, the menu they draw is not the app's (S1 has the groups), and the reviewers, tickets and edit buttons they show beyond this section are not built.

An Add project button at the top right opens the Add project form in a dialog. The project it adds opens.

The open project's GitHub login gets a coverage line, while its factory is on:

> os-factory · held on personal-mac, studio-mini · not on build-box

When every known machine holds the login, the line is the compact "held on 3/3 machines" instead, with the login as its title. The line comes from `held` on the events state (see "What reaches the browser"). It uses the saved login, matched whatever its letter case, until a changed login is saved. The line does not look at a machine's build: placement refuses a machine older than `LOGIN_CASE_SINCE` for a login it holds only in another letter case, but the line says that machine holds it. A machine with no held record shows as "unknown", not "not on". Each machine name links to that machine's page. When no online machine reports holding the login, the line is amber and reads "No online machine reports holding this login.", unless every known machine holds it, when the compact line shows, in amber. A project with no login has no line.

The Director login gets the same line under its field, from the same `coverage` and the same component, while the project's saved factory is on and has a saved Director login. A ruling reads the Director's token from the acting coordinator, and an answer or a retry reads none ([director.md](director.md), D10), so when the acting coordinator does not hold the login, or holds no record that says, the line is amber even when other machines hold it, and ends with that machine:

> fm-director · held on personal-mac · not on studio-mini · not on build-box, the acting coordinator

The acting coordinator is named only in that last part, not again under "not on" or "unknown". When it holds the login, or no machine is marked acting, the line is the factory logins' line, with its colours and wording. A project with no saved Director login has no line.

Machines is one list. Its first row, All machines, holds the fleet's default limits: Max sessions, Max load / core and Min free disk, each a stepper, saved from the review bar. A blank one is `none`. Under it is one row per machine in priority order, linking to the machine's page: its name, its standing (`Coordinator`, `Coordinator, paused`, `Online`, `Paused`, `Offline`, `Unknown`), its live sessions and load per core, whether each limit follows the fleet's or is the machine's own, and how many agent providers are signed in there. Dragging a row's handle, or `↑` and `↓` on it, moves the machine in the priority order. Add machine is at the top right. `Fleet overview`, under the list, opens `/machines`. On a phone the fleet's limits are three rows with their values, above the machines, and a tap on one opens its stepper. Add machine is beside the heading All machines. A machine's row is its name, its live sessions or `Paused`, and one line of what else matters. Under the machines, the list Manage fleet links to AI accounts, each integration's page and `/machines`.

A machine's limit is its own value where it has one, and the fleet's where its own is at the no-limit value. So a machine with no limits of its own follows the fleet, and a machine cannot turn a fleet limit off: `POST /api/machines/{id}/limits` answers 422, naming the field, to a value that would read back as following a limit the fleet has. A blank field follows the fleet. `fleet_limits` is an optional field of the shared settings, edited with `POST /api/machines/limits`, whose three values may each be null; all three null clears it. The edit needs an acting coordinator that speaks `FLEET_LIMITS_SINCE`, and until then the steppers are locked with the reason. Placement, the pause at Max sessions 0 and the alerts all read the limits in effect ([ADR 190](../adr/0190-a-machine-with-no-limit-of-its-own-follows-the-fleets.md)).

`review_gate` is an optional field of the shared settings with a stamp of its own: which review personas are on, and every review prompt a person edited ([review-gate.md](review-gate.md), "Wire"). `GET /api/review-gate/settings` answers every persona in order, the shared rules and the checker, each with its default prompt, its prompt in effect and whether it is edited. `POST` to the same path takes only what changes, with null for a text that goes back to its default, and answers the same as `GET`. An edit needs every listed machine at `REVIEW_PERSONAS_SINCE` ([ADR 207](../adr/0207-the-review-prompts-are-compiled-in-from-one-generated-file.md)). Settings → Review Gate reads and edits it.

Under the list are the release (the update checklist while one waits, which still installs on the machine serving the page last and keeps its waiting and restart feedback), the agent CLI updates while there are any, Other hosts, which links each integration's page (not on a phone, where Manage fleet does), and Credentials, which links to the Credentials page. That page (#2824) lists each GitHub login the fleet uses with the machines that hold its token, and stores one token on the machines a person checks. A menu in place of the heading `GitHub` changes it to the accounts of GitLab, Bitbucket or Other services (#2826), which are the `gitlab:<login>`, `bitbucket:<account>` and `service:<hostname>` names the machines report in `service_tokens`. They are stored in the same way, in lowercase, and checked by the daemon's name rule from `web/src/generated/limits.ts`. None is a project default. A machine whose record has no `service_tokens` reads `Update needed` there and is never sent one. Each machine that holds one has `Remove token`, which asks first and then calls `POST /api/machines/{id}/secrets/clear`. An account whose last token is removed leaves the list at once, and its machine rows, which read `No token`, stay until the person chooses something else.

On a wide screen a machine's page lists the other machines at its left, in coordinator order, with a link back to All machines above them. On a desktop it has the same parts in the same order for every machine:

1. Its name, with a rename, its standing, Take new work, and Reset to fleet defaults. Then one row per limit: the live value, the fleet's default, and `Inherited` with Override, or the machine's own value with Use default. Under them, one line for Take new work and one for each limit say what it does. On a phone the machine's name is the page's heading, and under it are its standing, the sessions running, the load and the free disk. Each limit is one row with its value: a tap opens its controls and what it does. The page does not say how many overrides the machine has.
2. AI accounts. One row per agent provider, with its sign-in on this machine and what starts one.
3. Update. Shown only while a release is ready on the machine: "v0.11.2 is ready", and Install, which sends that machine's ready tag to `POST /api/machines/{id}/update`. Installing on the machine serving the page restarts it, and the page says so before it sends.
4. On this machine. The factory runs and sessions there now, each linking to its terminal, under the sessions over the limit, such as `2 / 6`. `Open in Machines view →` opens `/machines`. On a phone the link reads `Open Machines view`, the sessions over the limit are at the top of the page instead, and a run that needs a person reads `Failed` or `Needs info`, not `failed` or `needs info`.
5. Kept on this machine. Each row says what is held, and its button opens the form that changes it.
   - GitHub logins: each login the machine holds, by name, with the default marked. "Make default" on any other held login. "Add token" takes a login and a token. Adding a login the machine already holds replaces its token. A login is the same whatever its letter case: adding `OCTO` while `octo` is held replaces `octo`'s token and keeps the name `octo`, unless `OCTO` is the machine's default login, which keeps its own spelling so its token can be added. A default set with the CLI for a login with no token shows as "default, no token held".
   - Session keys, one line that says how the machine's sessions get their model keys: "issued by the gateway, epoch 7", "issued or static, epoch 7", "static key", or "refused: not-enrolled". The epoch is "epoch unknown" until the first pool read answers, and the line says "unknown" when the machine reports nothing for it (see [scoped-session-credentials.md](scoped-session-credentials.md)).
   - Gateway key and gateway management key, each "set" or "not set", with Replace or Set. In `issued` key mode each also says "not used".
   - Model gateway, on or off, with Change.
6. Remove from fleet, which asks once more. It isn't offered on the machine serving the page, as today.

On a phone the parts are the same, in the order of the `mobile-machine` frame: the limits, AI accounts, Take new work, On this machine, Update, Kept on this machine, then Remove from fleet. In one list with Take new work is a link only the phone's page has: `Storage`, which opens `/machines/{id}/storage`. On a desktop the way to that page is the machine's card at `/machines`.

Landing on a control: a link to a machine's page can name one control in its hash, as `#update`, `#max_sessions`, `#max_load_per_core`, `#min_free_disk_gb`, `#gateway`, `#gateway-management`, an integration's token name such as `#vims`, or `#github:<login>`. The page scrolls that control into view once, focuses its field and lights its row for a moment. On a phone a limit's link opens that limit's controls first, and focuses its value, or Override when the machine inherits it. `#github:<login>` types the login into Add token and focuses the token field. While "Kept on this machine" is locked, a kept control's link lands on the banner that says why. The link only places focus: nothing is sent until the person sends it, by the rules under "Saving".

This browser: "Kept here only. Other browsers and other people keep their own.", then three sections. A button, "When nobody is watching →", opens `/settings/watching`, with the digest and webhook line beside it once that setting has been saved, such as `digest 07:30 · webhook on 2 of 7 · not on the coordinator`.

- Notifications: the three choices the bell has today (cards, desktop alerts, catch-up), each with the word On or Off, with the browser's permission state under desktop alerts while it is not granted, and the bell's note that the tab's title and icon always show news. In the menu's line they read `notifications`, or `notifications off` with all three off.
- Theme: dark, light or system, each a card with a small picture of Foundry in that theme's colours. Below 720px the pictures go and the three are one row of buttons. System follows the device's colour scheme, its card drawn half in the light theme and half in the dark, and is where a browser that never chose starts. The picked theme opens out from its card, as it does from the theme button.
- Keyboard: the keys of the KeySheet's Anywhere group, each with shorter words kept in `web/src/SettingsKeyboard.tsx`. "All shortcuts →" opens the sheet. It is at the foot of the page, beside "When nobody is watching →", and in the Keyboard heading below 720px.

When nobody is watching: the fleet's `away` key, as [unattended-work.md](unattended-work.md) says, with "This browser →" back.

Labs: first one card for each browser experiment, a feature a person tries in their own browser before it changes the page for everyone, then the section `On every machine`. The `experiments` table in `web/src/experiments.ts` lists them, and the head counts how many are on. Each is off in a browser that never chose. The choices are kept under `foundry.labs`, such as `{"unlocks":true,"clickAway":true}`: a missing, broken or unknown value reads as off, and an unknown key is ignored. When the browser refuses storage, a choice lasts until the page is reloaded. The first experiment, "What this unlocks", names the waiting issues under each blocker on the board, except one that itself waits on another issue, which shows only its count ([flow-board.md](flow-board.md), Unlocks). While it is off, its card reads `Turn on to see the issue names below each blocker on the board.` While it is on, the card reads `Open the board to see the issues under #{n}.`, where `#{n}` is the first card the board shows with names under it, looking in Up next, then Building, Gate, Ready for merge and Need you, and `Open the board to see the issue names below each blocker.` when there is none. Its button, `Open the board`, opens the board on the column that holds `#{n}`, or on Up next when there is none or the experiment is off. The second, "Click away to close", closes an open peek on a click on empty board space ([flow-board.md](flow-board.md), Selecting a card and the peek). Its card links to `Open the board`, at `/`.

`On every machine` holds the experiments the whole fleet shares. The line `Your choice applies only to this browser. Other people and machines keep their own settings.` stays above it, with the browser experiments, and the head's count leaves it out. Its one card, `Detailed sessions`, has no preview and no link. Its switch is the shared setting `detailed_sessions`: an optional boolean, where missing reads as off and off is not written. `POST /api/labs/detailed-sessions` sets it with `{"on": true}` or `{"on": false}` and answers 204, and any other body answers 422. It is edited, stamped and synced as `fleet_limits` is, behind `DETAILED_SESSIONS_SINCE`, and nothing of it is kept in the browser. While it is on, the settings file Foundry writes for each Claude session it starts on a fleet machine holds `"verbose": true` and `"showThinkingSummaries": true`, always both. While it is off the file holds neither. A session on Vims never holds them. The value is read when a session starts or is resumed, so a running session never changes ([ADR 220](../adr/0220-detailed-sessions-is-one-switch-for-the-fleet.md)).

## Saving

A value saves in one of three ways, depending on where it lives.

Shared settings (the factory settings, the fleet's limits, a machine's name and limits including Reset to fleet defaults, a project's factory switch, login and pause) collect in a review bar at the foot of the page. The bar lists each change as old → new:

> 2 changes · Claim new issues on → off · Runs at once 3 → 4 · Discard · Save 2 changes

Save sends today's requests, one per changed item: `POST /api/factory/settings` for the factory settings and the project defaults, `POST /api/projects/{id}/factory` for each changed project (before the defaults, after them, or once each, as [project-defaults.md](project-defaults.md), PD6, says), `POST /api/machines/limits` for the fleet's limits, `POST /api/machines/{id}/rename`, and `POST /api/machines/{id}/limits` or `/limits/clear`. Each is built from the newest values the page holds plus the edits, since these routes take whole objects. A change whose request succeeds leaves the bar. A refused one stays, with the daemon's reason beside its field, or beside Save when it names no field. Discard puts back the newest saved values.

The daemon checks the ranges: the page sends the values, and a refusal shows beside the field it names. A changed row is marked until it is saved or discarded. Leaving a page with unsaved changes asks first. Fields follow incoming settings while they are untouched, as `FleetSettings` does now. When an incoming change touches a field being edited, the row says so and the bar asks for a fresh look before Save.

Browser settings (notifications, theme, the browser experiments in Labs) save the moment they change, in this browser's storage, as today.

Three shared settings save the moment they change and never join the review bar: **Run the Director** and a machine's **Take new work**, because a pause is wanted now, and **Detailed sessions** in Labs, as every switch on that page does. Each of the first two is on while the Director or the machine works, and off means paused. Turning **Take new work** off sends `POST /api/machines/{id}/pause` with `{"paused": true}`, and turning it on sends `false` ([settings-clarity.md](settings-clarity.md), SC11). A refusal shows beside the switch, and the switch goes back to the saved value.

Values kept on one machine, and one-off actions (store a token, make a login the default, replace a key, install an update, add or remove a machine, add or remove a project, move a machine in the priority order), send right away from their own button. They never join the review bar, because a secret has no old value to show and an action has no undo.

## Machine states

A machine's page reads its state from the events state, and locks what it can't change. A pure function `machineAccess(machine, protocols, held)` returns, for each section, whether it is editable and the reason if not. The page and its tests use only that.

| State | Name and limits | Kept on this machine |
|-------|------------------------|----------------------|
| Online, link speaks protocol 7 or later | Editable | Editable |
| Offline (no open link) | Editable. Name and limits are fleet settings and apply through the coordinator at once | Locked. Logins, default and key flags show "as last reported", under one banner that says why |
| Online, link speaks protocol 6 or earlier | Editable | Locked: "Changing this from here needs a newer Foundry on <machine>." Followed by "Install the update above." only while the Update section shows |

The machine serving the page is always "online, protocol 7".

The third row is replaced by the protocol floor ([ADR 0114](../adr/0114-a-link-below-the-protocol-floor-is-refused.md)): a machine whose link speaks below `MIN_PROTOCOL` is refused at the hello, so it reads as offline and locks as the second row says.

A store answers as other carried calls do:

- `503` (offline, link down, protocol 6 or earlier): nothing was sent. The row says why.
- `504`, or no answer reaching the browser: "Save could not be confirmed. Check <machine>'s page once it reports again." A presence flag can't confirm a replacement, so the page doesn't claim one.

## Backend

### What a machine reports

`MachineHeld` gains two fields, both `#[serde(default)]`:

- `default: Option<String>`, the machine's default GitHub login.
- `gateway: Option<GatewayKeys>`, with `GatewayKeys { key: bool, management: bool }`. It says whether each key is set and never carries a value.

`None` from an older peer shows as "unknown". The held check in `factory/held.rs` stays the only writer of `MachineHeld`, on its 5-second loop. `MachineSample` gains nothing. A `204` confirms a store, and the page shows the new flags within one held check.

### What reaches the browser

`UiMessage::State` (`foundry-proto/src/messages.rs`) gains, both `#[serde(default)]`:

- `held`: each machine's `MachineHeld`, by machine id.
- `protocols`: for each peer with an open link, the protocol that link speaks, and for this machine, `PROTOCOL`. A machine with no open link has no entry.

The events socket sends a machine's `held` again when its held record changes, and sends `State` again when a link opens or closes, as it does today. The page fetches nothing new.

### Routes

`POST /api/machines/{id}/secrets` with `{ "name": ..., "value": ... }`. The name is `gateway`, `gateway-management`, `gateway-url`, `github:<login>`, `gitlab:<login>`, `bitbucket:<account>` or `service:<hostname>`, with the CLI's name rules. The last three are tokens for cloning and fetching a project on that host ([P1-core.md](P1-core.md), "Workspaces"). `POST /api/machines/{id}/secrets/clear` with such a name removes the token, and succeeds when the machine holds none. A machine reports the names it holds, never a value, in its record's `service_tokens`, and a call to store or clear one on a machine whose record has no `service_tokens` is refused before the value leaves the machine serving the page. `gateway-url` is the machine's own gateway URL, not a secret ([ai-accounts.md](ai-accounts.md), "The gateway"); `POST /api/machines/{id}/secrets/clear` with `{ "name": "gateway-url" }` clears it, and is `409` while `FOUNDRY_GATEWAY_URL` in the service's environment sets the URL. The body is read as raw bytes, at most 4 KiB, capped before the carry layer buffers it and again at the owner. Unknown fields are refused. The value must be one line, not blank, with no control characters. The handler stores the value through the secret store directly, not through `set_from`, which reads a line from stdin. Success is `204` with no body.

`POST /api/machines/{id}/github/default` with `{ "login": ... }`. A login that fails `is_login` is `400`. A login the machine holds no token for is `409`. It does what `foundryd github default` does. The CLI may still name a default with no token.

Every `400` and `409` on these routes is a fixed sentence that never contains what was sent. Malformed JSON and a store that can't be written get fixed sentences too.

Both routes are carried by `api/carry.rs` to the machine `{id}` names. `needs` in `sync/call.rs` returns `MACHINE_SETTINGS_SINCE = 7` for both paths, so a protocol 6 peer is `503` and the body never crosses its link. `UPDATES_SINCE` stays 6, and the pin `PROTOCOL == UPDATES_SINCE` becomes `PROTOCOL == MACHINE_SETTINGS_SINCE`. A request that reaches a machine whose id is not `{id}` is `421` and stores nothing. Only the owner writes the value. The machine serving the page holds it only in transit.

The factory's `422` that tells the reader to run `foundryd github default` names the machine's settings page too.

### Gateway key at each start

Today the daemon reads the gateway key once at start (`daemon.rs`). When the key is missing it drops `FOUNDRY_GATEWAY_URL` and sets `api.sessions_refused` for the life of the process.

Instead, the daemon keeps `FOUNDRY_GATEWAY_URL` whether or not the key is set. Each manual and factory session start reads the key from the secret store and decides there whether to refuse. A missing URL, with neither `FOUNDRY_GATEWAY_URL` nor the machine's `gateway-url` set, means each start runs on the account it chose (see [optional-gateway.md](optional-gateway.md), G1, and [ai-accounts.md](ai-accounts.md), A6). With a URL, a missing key refuses the start only while it is still missing. `api.sessions_refused` goes.

A running session keeps the key it started with. After a replace, the page says: "Sessions started from now on use the new key, unless the gateway issues theirs. Running sessions keep the old one until they end. Revoke the old key at the gateway."

`foundryd secret set gateway` no longer says a restart is needed.

### Hiding replaced secrets (S8)

A session that is still running can print a key that is no longer in the store, and sessions outlive a daemon restart (`Sessions::adopt`). So:

- Each session writes the gateway key it was given, and a factory session also its `GH_TOKEN`, to a `0600` file in its own folder, beside its curl config and with the same helper. `adopt` reads it back. The file is deleted with the session's other files: when it ends, when its start fails, and when an adopted session's terminal has already exited.
- One hider is used by `hide_known`, by `memory_secrets` (briefs, rename, turn files) and by the factory, API and ledger paths. It hides every value in the store, every value a live session was given, and every value this process replaced since it started. The last set is held in memory only.
- The comment on `Gateway.key` that the key is in no file changes to name this file and its lifetime.
- A session already running when this build first starts has no file. After that first upgrade, every session has one.

### Management key

The health reader (`gateway.rs`) keeps the management key it read. After a successful store of `gateway-management`, the reader's cache goes back to unread when it is `Unreadable` or holds a value different from the one stored. A cache in `Refused` with the same value keeps its backoff, because the gateway bans an address after five refused keys. When the cache was cleared, the page says the next health check uses the new key.

## Security

The access model is P1's (S7). Anyone who can open the UI can already open a shell on any machine through the carried `/shells` route, and read its secret store there. So these routes grant nothing new. Write-only is hygiene: values stay out of the browser, logs, answers and synced records.

What the routes guarantee:

- No route returns a secret value. No response, refusal or log line contains one. Errors go through the hider.
- The carry layer, the peer call (`Call`) and these handlers never log or format a body. `Call` gets a `Debug` that leaves the body out.
- The daemon's cross-site refusal (an `Origin` that is not the `Host`) covers both routes, as it covers every route. Both take JSON only.
- The browser reaches a daemon over Tailscale or loopback. A carried call goes over the authenticated peer link, which Tailscale encrypts.
- The token field is `type="password"` with `autocomplete="new-password"`. The form clears it after a send, whether it succeeded or not. The value never goes into browser storage or a query cache, and a failed send is not retried by itself.

`docs/install.md` says a token never leaves the machine that holds it. That changes to: a token is kept only on the machine that holds it, and passes through the machine serving the page on its way there.

## Testing

Tests first, per `AGENTS.md`.

Web unit tests:

- Nav summaries for each category, from fixtures.
- The review bar's diff: old → new for each changed field, unchanged fields left out, numbers typed as "05" equal to 5.
- The review bar's save: one request per changed item, a refused one stays, a saved one leaves.
- `machineAccess` for each row of "Machine states".
- `coverage(project, held, protocols)`: held on all, on some, on none online, unknown, and no login.

Web component tests:

- Each page renders today's values and sends what today's controls send.
- The review bar appears on the first change, Discard restores the page, and Save sends each change.
- A machine page locks "Kept on this machine" offline and on protocol 6 or earlier, with the reason.
- The token field is empty after a send, success or failure.
- The old spots render their summary and link, not the controls.
- The Composer's draft and a project added in Settings are there on return.

Rust tests:

- A stored value never appears in a response body, a refusal or a log line, raw or hex-encoded, on the local and the carried path.
- Only the owner's store holds the value. The serving machine's store and every record don't.
- Unknown names, unknown fields, blank, multi-line, control-character and oversized values are refused with fixed sentences.
- The default is refused for a login the machine doesn't hold, and set for one it does.
- A store carried to a protocol 6 peer is `503` and is never sent. A request for another machine's id is `421`.
- `MachineHeld` and `UiMessage::State` written before this change still parse, and new ones parse on a protocol 6 peer.
- A daemon started with no gateway key starts a session once the key is stored, with no restart.
- A session started after a replace gets the new key, and one started before keeps the old.
- After a replace and a restart, an adopted session's old key and old token stay out of a brief, a turn file, a ledger event and a factory answer. The session's file is gone when it ends.
- A management-key store clears an `Unreadable` or different cached key, and leaves an unchanged refused one on its backoff.

A two-daemon test: a store reaches only the machine named, a protocol 6 peer receives nothing, and the browser state shows the new flags without the value.

One Playwright journey, in issue 1: open Settings with `⌘,`, change "Runs at once", see the review bar, Save, see the nav summary change.

The gate is the four commands in `AGENTS.md`.

## Issues

| # | Issue | Depends on |
|---|-------|------------|
| 1 | Web: the routes with a slot for every page, the nav with summaries, the review bar (it takes a list of `{label, before, after}` and a save function from the page), the ways in, the shared theme state, the `held` and `protocols` types on the events state, and the Factory, Notifications, Appearance and Keyboard pages. The Factory fold, the bell and the header checklist keep their summary or link. The Playwright journey | none |
| 4a | Rust: the `MachineHeld` fields and `held` and `protocols` on the events state | none |
| 2 | Web: the Projects page with the coverage line. The dialog and the Factory view's project controls move in. The Composer's draft moves above the route and both its links open Settings | 1, 4a |
| 3 | Web: the Machines page and the machine pages without "Kept on this machine": priority, Add machine, update checklist, name, limits, Install, remove. The board, the sidebar rename and the header checklist become links | 1 |
| 4b | Rust: protocol 7 and `needs`, both routes, the gateway key read at each start, the session secrets file and the one hider, the management-key cache rule, the CLI line, and the `install.md` change | 4a |
| 5 | Web: "Kept on this machine" on machine pages, with `machineAccess` and its lock states | 3, 4b |

Issues 1 and 4a start together. 4a and 4b both touch `daemon.rs`, so 4b waits for 4a. The write routes land in the same issue as the hiding that makes Replace safe, never before it. Each issue keeps its new web API calls in its own file, not `api.ts`. Old entry points keep working until the issue that replaces them lands. The plan names each issue's files and the interfaces they share before the issues are filed.
