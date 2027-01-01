# Settings: Council

A user sets who votes on a question put to the council, sees what is missing before it can answer, and sets the seats that review each pull request, at `/settings/council`.

Source: web/src/SettingsCouncil.tsx, web/src/CouncilMembers.tsx, web/src/councilVote.ts, web/src/memberFields.ts, web/src/settingSpots.ts, crates/foundryd/src/api/council_settings.rs, crates/foundryd/src/factory/council/ready.rs

## Sub-features

- **Page**: heading `Council` with `Members vote independently on each question sent to Council. The decision goes back to whoever asked.` and button `Add member`. The voting members come first, and the seats in region `Review seats`, with `Read-only sessions review each pull request on their own, one per seat, and must all agree. A seat with no model or effort of its own uses Settings → Factory's.`
- **Voting members**: list `Voting members`, one numbered row per member, each with selects `Agent & account` and `Effort`, `Model` and button `Remove <member>`. `Model` is a button on a Claude row, and a select on a Codex or Grok row, or a text field when no machine reports a model for it. It starts as `No voting members yet.` A change posts the whole list as `members` to `POST /api/council/settings` at once, not through the save bar. A Codex or Grok row that lacks a model or an effort posts nothing and shows `Choose a Codex model and an effort for this member.` or `Choose a Grok model and an effort for this member.` Changing the agent clears the model and effort, and so does changing to an account whose machines do not report the model.
- **Add member**: dialog `Add member` with `Agent & connected account`, `Model on <agent or account>`, `Effort`, link `AI accounts`, `Cancel` and `Add member`. Claude offers the models Foundry knows and `Custom model…`, whatever the account. Codex and Grok offer the models the machines report, narrowed to the machines of a named account, and a typed model when none is reported. When the members change while the dialog is open, `Add member` posts nothing and it shows `The members changed since you opened this. Close it and check the list.` A refusal shows in the dialog, which stays open.
- **What is missing**: the line under the page's head comes from `GET /api/council/members`, such as `The council cannot answer questions: it needs at least two members on different models.`, and names the account or agent that is not ready. With nothing missing it reads `Ready for questions`. It reads `Checking the members…` until the first answer, and `Foundry could not check the members.` when the read fails.
- **Example vote**: shows while no question has been asked. After a member is added or changed, `<member> will vote on the next question sent to Council.` stands in its place until a member is removed or the page is opened again.
- **Newest decision**: stands in place of the example vote once a question has been asked. It shows the newest question the council decided, or the newest asked when it has decided none, with each member's model, choice and reason.
- **Council Review Gate**: says whether the gate is off, advises or decides. When a project's own value differs, it reads `Council Review Gate is off by default` and names the project, such as `On shop it advises.` On a phone it is under heading `Shadow review` and reads `Off`, `Advises` or `Decides`, with `by default` after it in the same case. It has no control here.
- **On a phone**: each member is one button, `Edit <member>`, that opens `Edit member` over the whole screen, with `Remove member`, `Cancel` and `Save member`. When the members change while it is open, both post nothing and it shows `This member changed elsewhere. Close this and open it again.`, or, when the change was to another member, the words `Add member` shows.
- **Members locked by an older coordinator**: when the acting coordinator speaks a protocol older than `COUNCIL_MEMBERS_SINCE`, the members are disabled with `A council member can be edited once the acting coordinator speaks protocol <n>`. The seats stay open.
- **Seats**: one region per seat, named for its lens, with the lens's question under the name. The default is three: `Correctness` (`Does the change work, and is it tested?`), `Shipping risk` (`What breaks if it is wrong, and how hard is it to undo?`) and `Intent` (`Does the change do what the issue asked, and nothing else?`). Seats that share a lens are numbered, `Correctness 1` and `Correctness 2`.
- **Lens**: select `Lens` (`What this seat looks for.`) with the three lenses. When no seat has one of them, the page says so above the seats, such as `No seat checks intent. The factory will not merge on its own.`
- **Agent**: select `Agent` (`The agent this seat reviews on.`) with `Claude`, `Codex` and `Grok`. When two or more seats all run on one agent, the page says `One vendor: these seats can share blind spots.`
- **Model**: on Claude, button `Model` (`The model this seat reviews with. Default: Factory's model, <model>`) opens a dialog with textbox `Search models`, the models and `Custom model…`. It reads `Factory's (<model>)` until the seat has its own.
- **Effort**: on Claude, select `Effort` (`The effort this seat reviews at. Default: Factory's effort, <effort>`) with `Factory's (<effort>)`, `low`, `medium`, `high`, `xhigh` and `max`. A seat with its own model or effort shows button `Use default` (`Use default for Correctness effort`).
- **Codex and Grok seats**: such a seat has `Codex model` and `Codex effort`, or `Grok model` and `Grok effort`, in place of `Model` and `Effort`. Neither takes the factory's value, so both must be chosen: Save sends nothing and shows `Choose a Codex model and an effort for this seat.` or `Choose a Grok model and an effort for this seat.`
- **Add a seat**: button `Add seat`, under the seats, adds a `Correctness` seat at the end of the list.
- **Remove a seat**: button `Remove seat` in each seat (`Remove seat Intent`), disabled when one seat is left. Focus moves to `Add seat`.
- **Save bar**: every change to a seat waits in region `Unsaved changes`, such as `Correctness effort Factory's → low`, `Correctness 2 seat not listed → added` or `Intent seat listed → removed`, with `Discard` and `Save 1 change`. Save sends the whole council to `POST /api/council/settings`: `correctness`, `shipping_risk` and `intent` while it is one seat per lens in the default order and no list is stored, else `seats`, a list of seats that each name their `lens`. A refusal shows in the row of the field it names.
- **Changed elsewhere**: when the saved council moves under an edit, the page says what it moved to, or `The list of seats changed elsewhere since you edited it. Save replaces it with this one; Discard shows it.`, and the bar asks for `Look again` before it saves.
- **Unknown lens**: a seat a newer build saved with a lens this one does not know is named `Unknown lens`, with `This build does not know this lens. Choose another before you save.`
- **Locked by an older coordinator**: when the acting coordinator speaks a protocol older than `COUNCIL_SETTINGS_SINCE`, every field, `Add seat` and `Remove seat` are disabled with `A council setting can be edited once the acting coordinator speaks protocol <n>`.
- **Category summary**: the `Council` entry, after `Director` in the settings list, reads `1 voting member` or `2 voting members` once there are any. With none it reads `Factory's model` while no seat has its own model, else each seat's model joined by ` · `, with `Factory's` for a seat that has none.
- **Jump to**: each seat's agent, model and effort is found by `council seat`, and opens the page at that field, such as `/settings/council#correctness_agent`.

## How to get to it (user POV)

- Link `Settings` in the top bar, then `Council` in the settings list.
- Button `Jump to`, then a seat's setting, such as `Correctness agent`.
- URL `/settings/council`.

## Driving it

These have a browser drive: **Page**, **Voting members**, **Add member**, **Example vote**, **On a phone**, **Seats**, **Lens**, **Effort**, **Add a seat**, **Remove a seat**, **Save bar** and **Jump to**, `Agent` set to `Codex`, and the `Model` dialog opened and closed. The other sub-features come from the code and its tests. A browser drive is owed for each: a model picked in the dialog, a Codex seat saved, a Grok seat, a refusal from the daemon shown in its row, **Changed elsewhere**, **Unknown lens**, **Locked by an older coordinator** and **Members locked by an older coordinator**, which need a second machine, a **Category summary** of seats' own models, a member on a named account, `Ready for questions`, the line that stands where the example vote was after a member is added (step 2, whose words changed since it was driven), **Newest decision**, a **Council Review Gate** that is not off or that a project differs from, and members changed while `Add member` is open.

The voting members were driven in headless Chromium on the build of the branch for #2786, after doctor showed the served path was that checkout, with the council settings at their defaults.

1. From `/`, click link `Settings`, then link `Council`. The page reads `The council cannot answer questions: it needs at least two members on different models.`, shows the example vote, and reads `Council Review Gate is off`.
2. Click `Add member`. In the dialog, `Agent & connected account` offers `Claude`, `Codex` and `Grok`. Click `Model on Claude`, pick `opus` and click `Add member`. It posts `{"members":[{"account":"","model":"opus"}]}`. `Claude will vote on the next question sent to Council.` stands where the example vote was, and the `Council` entry reads `1 voting member`.
3. Click `Add member`, choose `Codex` and click `Add member`. Nothing is posted, and the dialog shows `Choose a Codex model and an effort for this member.` Click `Cancel`.
4. Add a second Claude member on `sonnet`, then set `Effort` in its row to `low`. Each posts at once, and no save bar shows. On a machine that cannot start the sandbox the page now reads `The council cannot answer questions: the sandbox cannot start on this machine: it needs bwrap, socat and user namespaces.`
5. Reload. Both members are there, the second at `low`, and the example vote is back.
6. In the second row, set `Agent & account` to `Grok`. Nothing is posted, and the row shows `Choose a Grok model and an effort for this member.` Reload: the row is back on Claude.
7. At 390 wide, click the second `Edit Claude`. `Edit member` covers the screen. Click `Remove member`. The page reads again that it needs at least two members on different models.
8. At 1440 wide, click `Remove Claude`. It posts `{"members":[]}`, and the `Council` entry reads `Factory's model`.

Changing and discarding a seat was driven in headless Chromium on the build of the branch for #2700, after doctor showed the served path was that checkout, with the council settings at their defaults.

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

## Gotchas

- A member row and a seat both have a select named `Effort`. Look inside list `Voting members` or the seat's region.
- Seats are renumbered as lenses change, so a handle such as region `Correctness` becomes `Correctness 1` once a second seat has that lens.
- Once a seat has its own effort, `Use default for Correctness effort` also matches the label `Effort`. Match the select by its exact name.
- The three default seats saved as a list are stored as no council settings at all, so the answer is `{"settings":{}}`.
