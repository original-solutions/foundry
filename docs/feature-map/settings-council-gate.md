# Settings: Council Review Gate

A user turns the council's advisory reviews of pull requests on or off, and sets the seats and the lenses they review with, at `/settings/council-gate`.

Source: web/src/SettingsCouncilGate.tsx, web/src/gateParts.tsx, web/src/gateSeats.ts, web/src/LensDialog.tsx, web/src/SeatDialog.tsx, web/src/settingSpots.ts, crates/foundryd/src/api/council_settings.rs, crates/foundryd/src/api/council_settings/lenses.rs, crates/foundryd/src/factory/council/ready.rs

## Sub-features

- **Page**: heading `Council Review Gate`, under `Review Gates` in the settings list, with buttons `Add lens` and `Add seat`. While the gate is off it reads `Run Council in shadow mode alongside Review Gate. Only Review Gate decides whether a pull request passes.`, and while it is on `Each seat reviews the pull request independently in a read-only session. Review Gate makes the final decision.`
- **Switch**: `Council Review Gate` moves the default between `off` and `advises`, and posts `{"gate":"advises"}` or `{"gate":"off"}` to `POST /api/council/settings` at once. It can be turned on only while the council can answer and a machine can run at least one seat.
- **Set up Council first**: with no voting members, or while the council cannot answer, link `Set up Council` stands where the switch would be. On a phone the switch shows, disabled, above the link.
- **What is missing**: a notice names it, such as `No machine can run the council's seats.` with the reason under it. A gate that is already on stays on, with `Council cannot answer questions. This gate stays on until you turn it off.` or `No machine can run these seats, so no review can start.` While some seats can run and others cannot, the switch works and a notice reads `2 of 3 seats can run now. Grok: no machine is signed in.` The members have the same notice here.
- **Projects that differ**: under the switch, `On <project> it is off.` or `it advises.`, with link `Projects`. Only a project's own value is named.
- **Review seats**: one row per seat, numbered, with selects `<lens> lens`, `<lens> agent and account` and `<lens> effort`, and buttons `<lens> model` and `Remove <lens>`. Seats that share a lens are numbered too, `Correctness 1` and `Correctness 2`. The last seat left cannot be removed.
- **Add a seat**: dialog `Add review seat` with a radio per lens, `Agent & connected account`, the model and `Effort`. `Add seat` puts it in the list, unsaved.
- **Pending changes**: a seat change waits in region `Pending changes`, with a sentence each, `Discard` and `Save 1 change`. Save posts the whole list as `seats`. A Codex or Grok seat that lacks a model or an effort posts nothing and shows `Choose a Codex model and an effort for this seat.` or `Choose a Grok model and an effort for this seat.`
- **Changed elsewhere**: `The list of seats changed elsewhere since you edited it. It is now Intent. Look again before you save over it; Discard shows it.` A line follows for each seat that is new or runs on something else, such as `Seat 01 is now Correctness on Claude, the factory’s model, max.` **Look again** takes the place of Save in the bar. Once pressed, Save is back and replaces the new list. A seat dialog that was open when the seats shown on the page changed does not apply its edit, and says `The seats changed since you opened this. Close it and check the list.` While a seat edit waits in the save bar the page keeps showing that edit's list, so the dialog still applies. A lens dialog refuses only when that lens itself was edited or removed elsewhere, with `This lens changed elsewhere. Close this and open it again.`
- **One provider**: `All seats use Claude` with `Another provider may catch issues these seats miss.`, or `2 providers across 3 seats`.
- **Review lenses**: one button per lens, hidden while a seat change waits. Dialog `Add lens` has `Lens name` and `Review question`, and posts `{"lenses":[…]}` at once. A built-in lens opens with its question to read only. One of your own opens with the question to edit and `Remove lens`, disabled with `Change its seats first.` while a seat uses it.
- **No seat on a lens**: `No seat checks <lens>. <project> can merge without it.` shows for a project the council decides for whose merge queue is on `Automatic`.
- **Locked by an older coordinator**: the controls are disabled while the acting coordinator speaks a protocol older than `COUNCIL_GATE_SINCE`.
- **On a phone**: each seat is one button, `Edit <lens>`, that opens the seat over the whole screen with `Remove seat`, `Cancel` and `Done`. Link `Council members` at the end opens `/settings/council`.
- **Category summary**: the entry reads `Off · requires Council`, `Off · optional`, or `Shadow · 3 seats · 3 lenses`.
- **Jump to**: each seat's agent, model and effort is found by `council seat`, and opens the page at that field, such as `/settings/council-gate#correctness_agent`.

## How to get to it (user POV)

- Link `Settings` in the top bar, then `Council Review Gate` in the settings list.
- Link `Shadow review settings` on `/settings/council`.
- Button `Jump to`, then a seat's setting, such as `Correctness agent`.
- URL `/settings/council-gate`.

## Driving it

These have a browser drive: **Page**, **Set up Council first**, **What is missing** while the gate is off, **Review seats**, **Add a seat**, **Pending changes**, **One provider**, **Review lenses**, **On a phone**, **Category summary** with the gate off, and **Jump to**. `web/e2e/council-review-gate-daemon.spec.ts` drives the **Switch** and **Projects that differ** against a running daemon. The other sub-features come from the code and its tests, and a browser drive is owed for each.

The steps were driven in headless Chromium on the build of the branch for #2787, after doctor showed the served path was that checkout, with the council settings at their defaults. The machine could not start the sandbox, so the gate could not be turned on there.

1. From `/`, click link `Settings`, then link `Council Review Gate`. The page reads `Set up Council first`, `No machine can run the council's seats.` and `All seats use Claude`. The entry reads `Off · requires Council`.
2. Click `Remove Intent`. The bar reads `1 pending change` and `Removed seat 03 (Intent).`, and `Add seat` has the focus. Click `Remove Shipping risk`: one `Remove` button is left, disabled. Click `Discard`.
3. In `Intent agent and account`, choose `Codex`. The page reads `2 providers across 3 seats`. Click `Save 1 change`: nothing is posted, and it shows `Choose a Codex model and an effort for this seat.` Click `Discard`.
4. Click `Add lens`, fill `Lens name` with `Accessibility` and `Review question` with `Can everyone use it?`, and click `Add lens` in the dialog. It posts `{"lenses":[{"name":"Accessibility","question":"Can everyone use it?"}]}`, and the page reads `Accessibility is ready. Assign a seat to include it in pull request reviews.` A second lens of the same name answers 422, and the dialog shows `A lens with this name exists.`
5. Click `Add seat`, choose radio `Accessibility` and click `Add seat` in the dialog. The bar reads `Added an Accessibility seat using Claude and the factory’s model.` Click `Save 1 change`. It posts four `seats`, and the page reads `Shadow review settings saved.`
6. Click `Accessibility` under `Review lenses`. `Remove lens` is disabled with `Change its seats first.` Press `Escape`, click `Remove Accessibility` and save, then open the lens again and click `Remove lens`. It posts `{"lenses":[]}` and the lens goes.
7. Set `Correctness effort` to `low` and save. It posts `seats`, and a reload shows `low`.
8. Set `Intent lens` to `Correctness`. The seats read `Correctness 1`, `Shipping risk` and `Correctness 2`. Click `Discard`.
9. From `/`, press `Jump to`, type `council seat` and press Enter. It opens `/settings/council-gate#correctness_agent` with `Correctness agent and account` in focus.
10. At 390 wide, click `Edit Intent`. `Edit seat 03` covers the screen, and the page has no sideways scroll.

## Gotchas

- `Add lens` and `Add seat` are also the names of the buttons in their dialogs. Look inside the dialog.
- Seats are renumbered as lenses change, so `Correctness effort` becomes `Correctness 1 effort` once a second seat has that lens.
- The three default seats saved as a list are stored as no council settings at all, so the answer is `{"settings":{}}`.
- A lens radio in `Add review seat` is covered by its card. Check the radio, not its text.
