# Settings: Director

A user pauses the Director, sees which kinds of stop it may answer, and sets how many answers it gives one issue, at `/settings/director`.

Source: web/src/SettingsDirector.tsx, web/src/directorApi.ts, web/src/settingsNav.ts, crates/foundryd/src/api/director_settings.rs

## Sub-features

- **Page**: heading `Director` with `Drafts the answer to a run that stopped for you. You send, edit or leave each draft.`
- **Pause**: switch `Pause Director` with `Drafts stay. Nothing is sent.` It saves at once with `POST /api/director/settings`, sending the saved values with `paused` changed and the values it loaded as `loaded`, and never shows the save bar. A failed save turns the switch back and shows the reason in its row.
- **What it may answer**: section `What it may answer` (`Each kind of stop earns its own trust. Draft shows you the answer first.`) with radiogroup `Run needs info` (`The run asked questions before building.`) and radiogroup `Stuck on a fault that is not the run's` (`A server error from the model, or a required check that is red on main too. The factory writes the retry itself.`). Each offers only radio `Off` until its draft is built.
- **Limits**: section `Limits` (`What stops it from going round in circles`) with spinbutton `Answers per issue` (`A run that stops again after the Director answered goes to you.`) and buttons `Lower Answers per issue` and `Raise Answers per issue`, kept from 1 to 5.
- **Save bar**: a change to a kind or to `Answers per issue` waits in region `Unsaved changes`, such as `Answers per issue 1 → 3`. Save sends all four values whole, with the values it loaded as `loaded`; the route lands only the fields that differ from them, and answers 422 when `loaded` is missing. A refusal shows in the row of the field it names.
- **Category summary**: the `Director` entry, after `Factory` in the settings list, reads `needs info: off · retry: off · 1 answer per issue`, with `paused · ` in front while paused.

## How to get to it (user POV)

- Link `Settings` in the top bar, then `Director` in the settings list.
- Button `Jump to`, then the Settings entry for Director.
- URL `/settings/director`.

## Driving it

Not driven yet. Nobody has driven this page on a build of the branch that added it. The sub-features above come from the code and its tests. A drive is owed, and only steps from that drive go here.

## Gotchas

- `Pause Director` applies at once, not through the save bar. An edit waiting in the bar stays there when the switch is pressed.
- The daemon refuses `draft` for `needs_info` with `The draft is not built yet.` and `draft` or `send` for `stuck_retry` with `The retry draft is not built yet.`, so the page offers only `Off`.
