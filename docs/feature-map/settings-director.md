# Settings: Director

A user pauses the Director, sees which kinds of stop it may answer, turns rulings on disputed review findings on or off, sets how many answers it gives one issue, and keeps each project's learnings, at `/settings/director`.

Source: web/src/SettingsDirector.tsx, web/src/directorApi.ts, web/src/settingsNav.ts, crates/foundryd/src/api/director_settings.rs

## Sub-features

- **Page**: heading `Director` with `Drafts answers and retries for runs that stopped for you, and rules on disputed review findings. You send, edit or leave each draft.`
- **Run**: switch `Run the Director` with `While it is off, drafts stay, nothing is sent, and no ruling is asked.` It is on with `Running` and a green dot beside it while the Director works, and off with an amber `Paused` while it is paused. Off saves `paused: true`. It saves at once with `POST /api/director/settings`, sending the saved values with `paused` changed and the values it loaded as `loaded`, and never shows the save bar. A failed save turns the switch back and shows the reason in its row.
- **What it may answer**: section `What it may answer` (`Each kind of stop earns its own trust. Draft shows you the answer first. Send retries without you.`) with radiogroup `Run needs info` (`The run asked questions before building.`) radiogroup `Stuck on a fault that is not the run's` (`A server error from the model, or a required check that is red on main too. The factory writes the retry itself.`) and radiogroup `Disputed finding` (`When a build session disputes a review finding, the Director rules on it with no person: wrong, stands or unsure.`). `Run needs info` offers radios `Off` and `Draft`, `Stuck on a fault that is not the run's` offers `Off`, `Draft` and `Send`, and `Disputed finding` offers `Off` and `Rule`, each default `Off`. A stored mode the row does not offer still shows as its own radio, so it can be set back. Each help line ends `Default: <value>`, and a row whose value is not the default shows button `Use default` (`Use default for <label>`). `Rule` with `Run the Director` on is what turns rulings on: the pass asks for one only then, for a project with `review_gate` on and a Director login that is blank or is not one of its factory logins. The `factory.arbiter` key in `.dw/config.yml` does not turn rulings on. When a ruling is unsure, the council's voting members vote on the finding before a person is asked; that vote has had no browser drive, and one is owed.
- **Project**: select `Project` (`The learnings below belong to this project.`) under the Run switch, which also picks the project the counts beside each kind read, listing each project by name and then each removed project that still holds learnings as `<id> (removed)`, shown only when it has two or more entries. With one project that project is chosen, and with none the Learnings section is left out.
- **Counts**: beside the rows `Run needs info` and `Stuck on a fault that is not the run's`, not beside `Disputed finding`, the line `N of last M sent unchanged` with a thin bar (`data-count-bar`, `aria-hidden`) filled to N of M, or `no drafts decided yet` with no bar. It loads `GET /api/director/counts?project=<id>`, which answers `{"needs_info":{"decided":M,"unchanged":N},"stuck_retry":{...}}` from the project's director records on each request: the newest 20 drafts of each kind that a person decided, by the position of the write that set each decision, falling back to the record's own (generation, version) for records written before that position was stored, where `sent`, `sent_edited` and `left` count as decided and only `sent` as unchanged, and a `director` decision or none is in neither number. Nothing stores the counts. They disable no mode and block no save. A removed project asks for no counts.
- **Learnings**: section `Learnings` between `What it may answer` and `Limits`, with the count line `N learnings · you wrote each one` (`1 learning` for one) and, when the project has none, `No learnings yet. Add one, or add one after you edit an answer.` It loads `GET /api/director/learnings?project=<id>` and lists each learning's number and text, highest number first, the 20 highest shown and a `N more` button for the rest. Button `Add a learning` opens textbox `Learning` with `Save` and `Cancel`; Save sends `POST /api/director/learnings` with `project`, `text` and a client-made `id`, and a Save pressed again after a 504 or no answer sends the same `id` until the text changes, so the route numbers it once; after any other refusal the next Save sends a new `id`. The route answers 409 naming `id` when that `id` already added a learning with another project or text. A failed Save shows the reason beside the field, keeps the text and reloads the list. Each row's `Edit` turns it into the field and saves with `POST /api/director/learnings/<project>/<number>`. Its `Discard` asks `Discard learning N? Drafts that used it keep its text.` with `Cancel` focused and `Discard learning`, which sends `POST /api/director/learnings/<project>/<number>/remove`. A removed project's learnings can still be listed and removed, but not added to or changed: on the page the removed project shows no `Add a learning` and no `Edit`, only `Discard`.
- **Limits**: section `Limits` (`What stops it from going round in circles`) with spinbutton `Answers per issue` (`A run that stops again after the Director answered goes to you.`, `Default: 1`, and `Use default` when it differs) and buttons `Lower Answers per issue` and `Raise Answers per issue`, kept from 1 to 5. Below it, spinbutton `Compact at` (`The Director's conversation is built again from its records when it reaches this many tokens.`, `Default: 150000`) steps by 10000: its buttons stop at 50000 and 500000 and a typed number above 500000 becomes 500000, while one typed below 50000 stays as typed and Save refuses it. Then spinbutton `Days kept` (`Events older than this are summarised by a hand-off, then discarded.`, `Default: 7`) steps by 1, kept from 1 to 14. Both have `Lower`, `Raise` and `Use default` buttons as `Answers per issue` has. The acting coordinator reads both. It checks the size of the Director's conversation against `Compact at` when a reply ends and before each message, and builds the conversation again from its records once it is reached. A hand-off summarises the events older than `Days kept` and then discards them.
- **Save bar**: a change to a kind or to one of the three limits waits in region `Unsaved changes`, such as `Answers per issue 1 → 3`. Save sends all seven values whole: `paused`, the three kinds, `answers_per_issue`, `compact_at` and `days_kept`, with the values it loaded as `loaded`; the route lands only the fields that differ from them, and answers 422 when `loaded` is missing. A refusal shows in the row of the field it names.
- **Locked by an older coordinator**: when the acting coordinator speaks a protocol older than `DIRECTOR_SETTINGS_SINCE`, the Run switch, the modes, `Answers per issue`, `Compact at` and `Days kept` are disabled with `A Director setting can be edited once the acting coordinator speaks protocol <n>`; the learnings are held the same way below `LEARNINGS_SINCE` (`A learning can be edited …`).
- **Category summary**: the `Director` entry, after `Skills` in the settings list, reads `running`, or `off` while `Run the Director` is off.

## How to get to it (user POV)

- Link `Settings` in the top bar, then `Director` in the settings list.
- Button `Jump to`, then the Settings entry for Director.
- URL `/settings/director`.

## Driving it

Only `Run the Director`, under **Run**, `Disputed finding`, under **What it may answer**, and `Compact at` and `Days kept`, under **Limits** and **Save bar**, have a browser drive that matches this build. The other sub-features come from the code and its tests. A browser drive is owed for each, including `Answers per issue`, the `Project` select, the `Learnings` section and the locked page, and only steps from that drive go here. `What it may answer` was once driven in a browser, before #1735 made the stuck row a radiogroup with `Off` and `Draft`, so those steps were removed. Its drive is owed again, except for `Disputed finding`: headless Chromium did not start on the machine that built #1735 (missing `libnspr4.so`).

`Run the Director` was driven in headless Chromium on the build of the branch for #2220, after doctor showed the served path was that checkout, with the Director settings at their defaults.

1. Open `/settings/director`. Switch `Run the Director` is checked.
2. Click it. It posts to `/api/director/settings` with `paused: true`, no save bar shows, the switch is unchecked with `Paused` beside it, and the `Director` entry starts with `paused · `. A reload keeps it unchecked.
3. From `/`, press `Jump to` and type `pause`. The option `Run the Director` reads `Paused`, and its preview shows the help and `Now: Paused`.
4. Back on `/settings/director`, click the switch. It posts `paused: false` and is checked again. The option now reads `Running`, and clicking it opens `/settings/director#paused` with the switch focused.

`Disputed finding` was driven in headless Chromium on the build of the branch for #2497, after doctor showed the served path was that checkout, with the Director settings at their defaults and no Director login on project `demo`. No ruling was asked: that needs a run on GitHub.

1. Open `/settings/director`. Switch `Run the Director` is checked, and radiogroup `Disputed finding` has `Off` checked.
2. Click `Rule`. The bar reads `1 change · Disputed finding Off → Rule`.
3. Click `Save 1 change`. It posts to `/api/director/settings` with `disputed_finding: "rule"` and answers 200. A reload shows `Rule` checked.
4. Open `/settings/projects` and click `Edit demo`. Textbox `Director login for demo` is still empty: `Rule` saves with no Director login.

`Compact at` and `Days kept` were driven in headless Chromium on the build of the branch for #1993, after doctor showed the served path was that checkout, with the Director settings at their defaults.

1. Open `/settings/director`. Region `Limits` shows `Compact at` at 150000 and `Days kept` at 7 after `Answers per issue`, each with its default.
2. Press `Raise Compact at` and `Lower Days kept`. The bar reads `2 changes · Compact at 150000 → 160000 · Days kept 7 → 6`, and both rows show `Use default`.
3. Press `Save 2 changes`. The route answers 200, the bar goes, and a reload still shows 160000 and 6.
4. Press `Use default for Compact at` and `Use default for Days kept`. The fields read 150000 and 7. Save.
5. Type 45000 in `Compact at` and press `Lower Compact at`: it reads 50000. Type 700000: it reads 500000. Type 0 in `Days kept`: it reads 1. Type 20: it reads 14.
6. Type 7 in `Days kept` and 2000 in `Compact at`, then press `Save 1 change`. The row and the bar show `compact_at takes a whole number of tokens from 50000 to 500000, not 2000`. `Discard` clears it.
7. From `/`, press `Jump to` and type `Compact at`. The preview shows the help and `Now: 150000`. Enter opens `/settings/director#compact_at` with the field focused. `Days kept` does the same with `Now: 7` and `#days_kept`.

The save route was driven with `curl` on the build of the branch for #1993, after doctor showed the served path was that checkout, with the Director settings at their defaults. Set `A=http://127.0.0.1:$API_PORT`.

1. `curl -s -X POST -H 'content-type: application/json' -d '{"paused":false,"needs_info":"off","stuck_retry":"draft","disputed_finding":"off","answers_per_issue":1,"compact_at":150000,"days_kept":7,"loaded":{"paused":false,"needs_info":"off","stuck_retry":"off","disputed_finding":"off","answers_per_issue":1,"compact_at":150000,"days_kept":7}}' $A/api/director/settings` answers 200 `{"settings":{"answers_per_issue":1,"compact_at":150000,"days_kept":7,"disputed_finding":"off","needs_info":"off","paused":false,"stuck_retry":"draft"}}`.
2. The same with `"stuck_retry":"send"` and `"stuck_retry":"draft"` under `loaded` answers 200 with `"stuck_retry":"send"`, and so does `"stuck_retry":"send"` with `"stuck_retry":"off"` under `loaded`.
3. The same with `"stuck_retry":"draft"` and `"stuck_retry":"send"` under `loaded` answers 200 with `"stuck_retry":"draft"`.
4. The same with `"needs_info":"send"` and `"needs_info":"off"` under `loaded` answers 422 `{"error":"needs_info takes off or draft, not \"send\"","field":"needs_info"}`.
5. The same with `"compact_at":200000`, and 150000 under `loaded`, answers 200 with `"compact_at":200000`; `"days_kept":10`, and 7 under `loaded`, answers 200 with `"days_kept":10`.
6. The same with `"compact_at":49999` answers 422 `{"error":"compact_at takes a whole number of tokens from 50000 to 500000, not 49999","field":"compact_at"}`, and with `"days_kept":15` answers 422 `{"error":"days_kept takes a whole number of days from 1 to 14, not 15","field":"days_kept"}`.
7. The same without `compact_at` beside `loaded` answers 422 `{"error":"compact_at is missing; it takes a whole number of tokens from 50000 to 500000","field":"compact_at"}`.

The learnings routes were driven with `curl` on the build of the branch that added them, after doctor. Set `A=http://127.0.0.1:$API_PORT`, and take a project's id from `curl -s $A/api/state`, under `settings.projects`.

1. `curl -s "$A/api/director/learnings?project=<demo id>"` answers `{"learnings":[]}` on a fresh launch.
2. `curl -s -X POST -H 'content-type: application/json' -d '{"project":"<demo id>","text":"fm-settings-director-add"}' $A/api/director/learnings` answers `{"number":1}`. A second add answers `{"number":2}`.
3. The same add with `"text":"   "`, or with 501 characters, answers 422 `{"error":"a learning is 1 to 500 characters","field":"text"}`.
4. `POST $A/api/director/learnings/<demo id>/1` with `{"text":"fm-settings-director-edit"}` answers `{}`, and the list shows the new text under number 1.
5. `POST $A/api/director/learnings/<demo id>/1/remove` with `{}` answers `{}`. Removing it again, or changing it, answers 404 `{"error":"no learning 1 here"}`.
6. The next add answers `{"number":3}`: a discarded number is never given again. The list answers numbers 2 and 3, lowest first.
7. A second project added with `POST $A/api/projects` lists `{"learnings":[]}`: learnings belong to one project.
8. An unknown project id, or one that is not a UUID, answers 404 `{"error":"no project \"<id>\" here"}` on the list and on an add.
9. `curl -s $A/api/state` shows `protocol` at `LEARNINGS_SINCE` and the learnings under `settings.learnings`, keyed by project id and then by number.

The counts route was driven with `curl` on the build of the branch that added it, after doctor showed the served path was that checkout. A browser drive of the count line and bar is owed: headless Chromium did not start on that machine.

1. `curl -s "$A/api/director/counts?project=<demo id>"` answers `{"needs_info":{"decided":0,"unchanged":0},"stuck_retry":{"decided":0,"unchanged":0}}` on a fresh launch.
2. An unknown project id, or `project=nope`, answers 404 `{"error":"no project \"<id>\" here"}`.
3. With no `project` parameter it answers 400 ``Failed to deserialize query string: missing field `project` ``.

## Gotchas

- `Run the Director` applies at once, not through the save bar. An edit waiting in the bar stays there when the switch is pressed.
- The daemon takes `off`, `draft` and `send` for `stuck_retry`, and refuses `send` for `needs_info` with 422 naming `needs_info`. It refuses a `disputed_finding` other than `off` or `rule` with 422 naming `disputed_finding`.
