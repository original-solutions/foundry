# Settings: Council

A user sets who sits on the council that reviews each pull request: how many seats it has, and each seat's lens, agent, model and effort, at `/settings/council`.

Source: web/src/SettingsCouncil.tsx, web/src/settingSpots.ts, crates/foundryd/src/api/council_settings.rs

## Sub-features

- **Page**: heading `Council` with `Read-only sessions review each pull request on their own, one per seat, and must all agree. A seat with no model or effort of its own uses Settings → Factory's.`
- **Seats**: one region per seat, named for its lens, with the lens's question under the name. The default is three: `Correctness` (`Does the change work, and is it tested?`), `Shipping risk` (`What breaks if it is wrong, and how hard is it to undo?`) and `Intent` (`Does the change do what the issue asked, and nothing else?`). Seats that share a lens are numbered, `Correctness 1` and `Correctness 2`.
- **Lens**: select `Lens` (`What this seat looks for.`) with the three lenses. When no seat has one of them, the page says so above the seats, such as `No seat checks intent. The factory will not merge on its own.`
- **Agent**: select `Agent` (`The agent this seat reviews on.`) with `Claude`, `Codex` and `Grok`. When two or more seats all run on one agent, the page says `One vendor: these seats can share blind spots.`
- **Model**: on Claude, button `Model` (`The model this seat reviews with. Default: Factory's model, <model>`) opens a dialog with textbox `Search models`, the models and `Custom model…`. It reads `Factory's (<model>)` until the seat has its own.
- **Effort**: on Claude, select `Effort` (`The effort this seat reviews at. Default: Factory's effort, <effort>`) with `Factory's (<effort>)`, `low`, `medium`, `high`, `xhigh` and `max`. A seat with its own model or effort shows button `Use default` (`Use default for Correctness effort`).
- **Codex and Grok seats**: such a seat has `Codex model` and `Codex effort`, or `Grok model` and `Grok effort`, in place of `Model` and `Effort`. Neither takes the factory's value, so both must be chosen: Save sends nothing and shows `Choose a Codex model and an effort for this seat.` or `Choose a Grok model and an effort for this seat.`
- **Add a seat**: button `Add seat`, under the seats, adds a `Correctness` seat at the end of the list.
- **Remove a seat**: button `Remove seat` in each seat (`Remove seat Intent`), disabled when one seat is left. Focus moves to `Add seat`.
- **Save bar**: every change waits in region `Unsaved changes`, such as `Correctness effort Factory's → low`, `Correctness 2 seat not listed → added` or `Intent seat listed → removed`, with `Discard` and `Save 1 change`. Save sends the whole council to `POST /api/council/settings`: `correctness`, `shipping_risk` and `intent` while it is one seat per lens in the default order and no list is stored, else `seats`, a list of seats that each name their `lens`. A refusal shows in the row of the field it names.
- **Changed elsewhere**: when the saved council moves under an edit, the page says what it moved to, or `The list of seats changed elsewhere since you edited it. Save replaces it with this one; Discard shows it.`, and the bar asks for `Look again` before it saves.
- **Unknown lens**: a seat a newer build saved with a lens this one does not know is named `Unknown lens`, with `This build does not know this lens. Choose another before you save.`
- **Locked by an older coordinator**: when the acting coordinator speaks a protocol older than `COUNCIL_SETTINGS_SINCE`, every field, `Add seat` and `Remove seat` are disabled with `A council setting can be edited once the acting coordinator speaks protocol <n>`.
- **Category summary**: the `Council` entry, after `Director` in the settings list, reads `Factory's model` while no seat has its own model, else each seat's model joined by ` · `, with `Factory's` for a seat that has none.
- **Jump to**: each seat's agent, model and effort is found by `council seat`, and opens the page at that field, such as `/settings/council#correctness_agent`.

## How to get to it (user POV)

- Link `Settings` in the top bar, then `Council` in the settings list.
- Button `Jump to`, then a seat's setting, such as `Correctness agent`.
- URL `/settings/council`.

## Driving it

These have a browser drive: **Page**, **Seats**, **Lens**, **Effort**, **Add a seat**, **Remove a seat**, **Save bar** and **Jump to**, `Agent` set to `Codex`, and the `Model` dialog opened and closed. The other sub-features come from the code and its tests. A browser drive is owed for each: a model picked in the dialog, a Codex seat saved, a Grok seat, a refusal from the daemon shown in its row, **Changed elsewhere**, **Unknown lens**, **Locked by an older coordinator**, which needs a second machine, and a **Category summary** other than `Factory's model`.

Changing and discarding was driven in headless Chromium on the build of the branch for #2700, after doctor showed the served path was that checkout, with the council settings at their defaults.

1. From `/`, click link `Settings`, then link `Council` in the settings list. It opens `/settings/council` with regions `Correctness`, `Shipping risk` and `Intent`, and `One vendor: these seats can share blind spots.`
2. In `Correctness`, set `Effort` to `low`. The bar reads `1 change · Correctness effort Factory's → low`. Click `Discard`: the bar goes and `Effort` is back at `Factory's (high)`.
3. In `Intent`, set `Lens` to `Correctness`. The seats read `Correctness 1`, `Shipping risk` and `Correctness 2`, the page says `No seat checks intent. The factory will not merge on its own.`, and the bar reads `1 change · Correctness 2 lens Intent → Correctness`. `Discard` brings the three seats back and the line goes.
4. Click `Add seat`. A fourth seat, `Correctness 2`, is last, and the bar reads `1 change · Correctness 2 seat not listed → added`. `Discard`.
5. Click `Remove seat Intent`. The bar reads `1 change · Intent seat listed → removed` and `Add seat` has the focus. Click `Remove seat Shipping risk`: the button of the one seat left is disabled. `Discard` brings all three back.
6. In `Shipping risk`, set `Agent` to `Codex`. The seat shows `Codex model`, empty, and `Codex effort` at `Choose an effort`. Click `Save 1 change`: nothing is posted, and the seat and the bar show `Choose a Codex model and an effort for this seat.` `Discard`.
7. From `/`, press `Jump to` and type `council seat`. The options are the agent, model and effort of each seat. Enter opens `/settings/council#correctness_agent`.

Saving was driven the same way, on another fresh launch.

1. In `Correctness`, set `Effort` to `low` and click `Save 1 change`. It posts `{"correctness":{"effort":"low"},"shipping_risk":{},"intent":{}}` to `/api/council/settings` and answers 200 `{"settings":{"correctness":{"effort":"low"}}}`. A reload shows `low`, and the `Council` entry still reads `Factory's model`.
2. Click `Use default for Correctness effort`. The bar reads `1 change · Correctness effort low → Factory's`. Save answers 200 `{"settings":{}}`.
3. In `Correctness`, click `Model`. The dialog shows `Search models`, the models with `opus` pressed, and `Custom model…`. Close it: no bar shows.
4. Click `Add seat` and `Save 1 change`. It posts `seats` with four lenses, and a reload shows `Correctness 1`, `Shipping risk`, `Intent` and `Correctness 2`.
5. Click `Remove seat Correctness 2` and save. It posts `seats` with three lenses and answers 200 `{"settings":{}}`, and a reload shows the three default seats.

The save route's refusals were driven over HTTP on that same launch, with `POST http://127.0.0.1:$API_PORT/api/council/settings`.

1. `{"seats":[]}` answers 422 `{"error":"The council needs at least one seat.","field":"seats"}`.
2. `{"seats":[{"lens":"nope"}]}` answers 422 `{"error":"A seat's lens is one of correctness, shipping_risk or intent.","field":"seats_0_lens"}`.
3. `{"correctness":{}}` answers 422 `{"error":"the council settings are sent whole; this edit leaves out shipping_risk"}`.
4. `{"seats":[{"lens":"intent","agent":{"provider":"antigravity","model":"x"}}]}` answers 422 `{"error":"This build cannot run Antigravity seats yet.","field":"seats_0_agent"}`.

## Gotchas

- Seats are renumbered as lenses change, so a handle such as region `Correctness` becomes `Correctness 1` once a second seat has that lens.
- Once a seat has its own effort, `Use default for Correctness effort` also matches the label `Effort`. Match the select by its exact name.
- The three default seats saved as a list are stored as no council settings at all, so the answer is `{"settings":{}}`.
