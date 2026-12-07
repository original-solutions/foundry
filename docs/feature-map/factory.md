# Factory

A user watches what the factory is doing at `/factory`: the line of issues, the run and gate slots, the fleet's settings line and one section per project. They can stop a live run, open a run's workspace or changes, and jump to the settings that turn a project's factory on.

Source: web/src/FactoryView.tsx, web/src/FactoryLine.tsx, web/src/FactorySlots.tsx, web/src/FactoryStop.tsx, web/src/FactoryRun.tsx, web/src/factory.ts

## Sub-features

- **The line**: ordered list `The line` with the five stations `Ready`, `Building`, `In review`, `Held up` and `Finished`, each with a count across every project whose factory is on.
- **Slot counts**: a line such as `Run slots 0 of 2 · Gate slots 0 of 2`; the run count turns amber when every run slot is taken.
- **Line note**: `across 1 project` or `across 2 of 3 projects`, plus `Claims are paused for every project` while the fleet's claims are paused.
- **Empty line**: with no project on, `Nothing is on the line yet.` and a short explanation with a link `Settings → Machines`.
- **Slots**: region `Slots` listing every run that holds a run or gate slot (project, issue, step, machine, minutes, session state, slot), or `No slots held`.
- **Dead run and Stop dead runs**: a `dead` mark on a building row whose session has failed or finished, and a button `Stop <n> dead runs` that asks once, then lists each answer under list `Stop answers`.
- **Fleet settings line**: one line such as `opus · high effort · 2 runs at once · 2 gates at once · looks every 30s · feedback every 300s` and a link `Factory settings` to Settings → Factory.
- **Project section**: one region per project, named for the project, with its head, its `Factory settings` link and (when the factory is on) its own line `Line for <project>`, `Claims paused`, the lease and idle lines, an amber `Factory idle` explanation, `GitHub credential: …` and the model pool line.
- **Factory off**: a project whose factory is off reads `Factory off` and shows no stations.
- **Project stations**: groups `Ready`, `Building`, `In review`, `Held up` and `Finished` inside a project that is on, each reading `Nothing ready`, `Nothing building`, `Nothing in review`, `Nothing held up` or `Nothing finished yet` when empty.
- **Ready queue**: issue links with the reason each waits, and list `Feedback waiting` for pull requests with new feedback.
- **Live run**: issue link, title, step, machine, `attempt n`, `gate retries n`, minutes, and a link to its workspace (or `workspace not here yet`).
- **Stop a run**: button `Stop #<issue>` on a live run asks `Stop run #<issue>? It goes stuck on the holder's next pass.`; `Stop the run` confirms, `Cancel` backs out, tag `Stop pending` follows.
- **Held up**: stuck or needs-info runs with the reason, a workspace link and a button `Changes in <workspace>`.
- **Finished**: the last 20 finished runs with outcome and a `PR` link.
- **Runs on Vims**: a run whose project builds on Vims shows the Vims workspace name and `waits on …` in place of a machine.
- **Workspaces still to be removed**: list of workspaces the factory has yet to remove.
- **Read error**: an alert `Could not read the factory` when the overview cannot be loaded.

## How to get to it (user POV)

- Link `Factory` in navigation `Foundry` (the top bar). It carries a badge and the hidden text `, <n> held up` while runs are held up.
- On a phone, tab `Factory` in the bottom navigation `Home`.
- Button `Jump to`, then `Factory` in its `Views` row.
- URL `/factory`.
- Link `Factory settings` on a project section opens `/settings/projects` at that project; the link in the fleet settings line opens `/settings/factory`.

## Driving it

Preconditions:

- The app from the README's `Run the app`: project `demo` with its factory off, no GitHub token, one machine `fm-machine`, no runs.

- **Reach the page.** Click link `Factory` in navigation `Foundry`. URL is `/factory`, heading `Factory` shows, and the link has `aria-current` page. The top-bar link has no badge. A link `1 alert` (the fresh fleet alert) sits above the heading.
- **Empty line.** Ordered list `The line` shows `Ready`, `Building`, `In review`, `Held up` and `Finished`, each `0`. Text `Nothing is on the line yet.` shows with the explanation of `factory:ready`, `https://github.com/…` and `.dw/config.yml`.
- **Slot counts.** Text reads `Run slots 0 of 3 · Gate slots 0 of 2` with the run count not amber. No `across …` line shows, since no project is on.
- **Slots.** Region `Slots` reads `No slots held` and has no button `Stop …`.
- **Fleet settings line.** The line shows `opus · high effort · 3 runs at once · 2 gates at once · looks every 30s · feedback every 600s`. Click link `Factory settings` (the one outside region `demo`). URL is `/settings/factory`. Go back.
- **Factory off.** Region `demo` shows heading `demo` and text `Factory off`. It has no `Claims paused` tag, no `GitHub credential` line and no stations.
- **Project settings link.** In region `demo`, click link `Factory settings for demo`. URL is `/settings/projects` with hash `#project-<id>`. Go back.
- **Empty-line link.** Click link `Settings → Machines` in the empty-line text. URL is `/settings/machines`. Go back.
- **Jump entry.** Click button `Jump to` in the top bar, then button `Factory` in navigation `Views` of dialog `Jump to`. URL is `/factory`. (Open the palette from another page first so the move shows.)
- **Persistence.** Reload `/factory`. The page opens on the same state: heading `Factory`, `Nothing is on the line yet.` and `Factory off` for `demo`.
- **Cleanup.** None: this area creates no record.

## Gotchas

- Not driven (never seen live; each needs a GitHub-backed project with its factory on): the project section with its lease, credential and station groups, a live run and `Stop #<issue>` / `Stop the run` / `Cancel` / `Stop pending`, `Stop <n> dead runs` with list `Stop answers`, Held up with `Changes in <workspace>`, Finished with its `PR` link, the Ready queue, `Slots` rows and Vims runs. Expected end states are in Sub-features and are drafts only.
- The fresh stack has `demo` with its factory off, so the project section, stations, lease, credential and pool lines all stay hidden. Only the empty line, slots, settings line and `Factory off` can be driven.
- The page shows nothing until the daemon has synced; wait for heading `Factory` and the line before reading.
- `demo`'s factory cannot be turned on here: its repo is a local path, not a `https://github.com/<owner>/<repo>` URL, so Settings → Projects refuses the switch (`the factory of "demo" cannot be turned on: its repo URL does not start https://github.com/ …`) and nothing is saved. So a project section with the factory on (lease, credential, stations) stays unreachable on this stack, with or without a GitHub login.
- Two links read `Factory settings`: the one in the fleet settings line, and one per project whose accessible name is `Factory settings for <project>` (visible text `Factory settings`). Match by the full name.
- The link `Settings` in the top bar (and the fresh alert's link) is unrelated; scope with `role=banner` where needed.
- Live runs, `Stop`, `dead`, Held up, Finished, the Ready queue, `Slots` rows and the Vims run all need a real run: a GitHub project with the factory on, a token for its login, `factory:ready` issues and the build skill. A project on Vims also needs the Vims integration.
- The `Factory` nav badge counts held-up runs only; it is absent at zero.
- A `dead` row can be a session that has just finished; the dead mark may clear on the factory's next pass.
- Station groups inside a project need something to show, otherwise no groups render at all (not even the `Nothing …` placeholders).
- The fleet's settings values (model, effort, slots, intervals) come from Settings → Factory; read them from the page instead of assuming defaults.
- `HostRunCard` is a board and terminal card for runs on Vims, not part of this page's own controls.
