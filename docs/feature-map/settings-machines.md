# Settings: Machines

A user adds a machine to the fleet, orders the coordinator, renames a machine, sets or clears its limits, pauses it, stores its tokens and keys, installs a waiting release and removes it, all under Settings → Machines.

Source: web/src/SettingsMachines.tsx, web/src/SettingsMachine.tsx, web/src/MachineKept.tsx, web/src/machineAccess.ts, web/src/machineSecrets.ts

## Sub-features

- **Side by side**: section `Side by side` with table `Machines side by side`: one column per machine in coordinator order, each heading a link to its page with the marks `coordinator`, `offline` or `paused`; rows `Version`, `Max sessions`, `Max load per core`, `Min free disk (GB)`, one per GitHub login any machine reports (`default`, `held`, `not held`, `default, no token`), `Gateway key`, `Gateway management key` and `Vims token` (`Set`, `Not set`), `unknown` for a machine with no held record. Login, key and token rows carry a count such as `1/3`. With no login anywhere, the table reads `No machine reports a GitHub login.` Each limit, login, key and token cell, and a version with a waiting release, is a link named `<row> on <machine>: <text>` (for example `billing-bot on studio: not held`) to `/settings/machines/<id>#<control>`.
- **Coordinator order**: list `Coordinator order` with one item per machine, its place number, a link to its page and the mark `Coordinator` on the one that coordinates now. With two or more machines, each item has buttons `Move <machine> up in the coordinator order` and `Move <machine> down in the coordinator order`.
- **Add machine**: button `Add machine` opens dialog `Add machine`: type the new machine's Tailscale name, click `Add`, get one command to run there, a note that the code expires, and `Waiting for <name> to join…`, then `<name> joined`.
- **Install the waiting release**: section `Install the waiting release` with list `Machines with a release waiting`, one ticked row per machine, button `Install`, and `No machine has a release waiting.` when none.
- **Machine page**: `/settings/machines/<id>` titled with the machine's name, with sections `Update`, `In the shared settings`, `Kept on this machine` and `Remove from the fleet`. An unknown id reads `No machine <id> in this fleet` with link `Settings → Machines`.
- **Landing on a control**: a hash of `#update`, `#max_sessions`, `#max_load_per_core`, `#min_free_disk_gb`, `#gateway`, `#gateway-management`, `#vims` or `#github:<login>` scrolls that control into view once, focuses it and lights its row; `#github:<login>` fills `Login` and focuses `Token`. With `Kept on this machine` locked, a kept control lands on the lock's banner. Source: `web/src/landing.ts`.
- **Rename**: textbox `Name` and the bar's button `Save 1 change`.
- **Limits**: spinbuttons `Max sessions`, `Max load per core` and `Min free disk (GB)`, saved from the bar at the foot (section `Unsaved changes`, buttons `Discard` and `Save N changes`).
- **Clear limits**: button `Clear limits` empties the three fields. The bar shows it as one change.
- **Pause**: Max sessions `0`, with or without the other two limits. The page shows the note `Paused` with `Placement starts no new runs here, but gates still come.` and a hint to resume
- **Update**: button `Install` under `Update` on one machine's page, shown only while a release waits on it.
- **Kept on this machine**: `GitHub logins` (login rows, each with button `Make <login> default` whose text is `Make default`, form with textboxes `Login` and `Token` and button `Add token`; a login that is not letters, digits, `-` and `_`, at most 39 characters, shows alert `A GitHub login is letters, digits, - and _, at most 39 characters.` and keeps `Add token` disabled, and a login already held reads `<login> already has a token here; Add token replaces it.`, also when typed in another case, naming the held spelling, except for the machine's default login typed in its own spelling: that shows no warning, and `Add token` stores it under that spelling beside the other case, reporting `Token stored for <login>.`), `Keys` (groups `Gateway key` and `Gateway management key`) and `Integration tokens` (group `Vims token`). Each key group has a password field labelled `New <name>` (for example `New gateway key`) and a button named `Set <name>` or `Replace <name>`, and reads `Set` or `Not set`. `Gateway key` reads `Set` on the fresh app. No review bar; each sends at once.
- **Remove**: on a machine other than the one serving the page, button `Remove from fleet` opens dialog `Remove <machine>`, whose own button `Remove from fleet` confirms and whose button `Cancel` keeps the machine. Never seen live (needs a second machine).

## How to get to it (user POV)

- The sliders icon at the right of the top bar, then `Machines` in the Settings list. URL `/settings/machines`.
- `Cmd+,` (Mac) or `Ctrl+,` opens Settings. In the jump palette, `Settings: Machines`.
- In the jump palette, type `max sessions` (or `load`, `disk`): one option per listed machine under section `Settings`, reading `Machines › <name>` and its limit or `No limit`, opens `/settings/machines/<id>#max_sessions` (`#max_load_per_core`, `#min_free_disk_gb`) with that field focused.
- The sliders icon opens `Machines` directly while a release waits (a blue dot shows).
- A machine's page: click its name in list `Coordinator order`, or link `Settings` on its card at `/machines`, or URL `/settings/machines/<id>`.

## Driving it

Preconditions:

- The app from the README's `Run the app`: one machine, `fm-machine`, which is this machine and the coordinator. No second machine, no waiting release.
- Start from `/settings/machines`. `fm-machine`'s page has no limits and no `Paused`.

- **Side by side.** Open `/settings/machines`. Table `Machines side by side` has one column, headed by link `fm-machine` (to `/settings/machines/<id>`) marked `coordinator`. Row `Version` shows the running version, the three limit rows read `none`, the logins read `No machine reports a GitHub login.`, row `Gateway key` reads `Set` with `1/1`, and `Gateway management key` and `Vims token` read `Not set` with `0/1`. After the Kept-on-this-machine step below adds a login, a row `fm-settings-machines-login` reads `held` (`default` after Make default).
- **Land on a control.** In `Side by side`, click link `Gateway management key on fm-machine: Not set`. The URL is `/settings/machines/<id>#gateway-management`, the page scrolls to `Keys`, the `Gateway management key` row lights for a moment and the field labelled `New gateway management key` has focus. Go back and click `Max sessions on fm-machine: none`: spinbutton `Max sessions` has focus and no bar shows. After the Kept-on-this-machine step below, open `/settings/machines/<id>#github:fm-settings-machines-other`: `Login` reads `fm-settings-machines-other` and `Token` has focus; leave it unsent. (Driven on a three-machine seed, where an offline machine's login cell lands on the banner `<name> is offline. …`.)
- **Coordinator order.** Open `/settings/machines`. List `Coordinator order` has one item `fm-machine` with place `1`, link `fm-machine` and the mark `Coordinator`. It has no `Move` buttons, since they need two machines.
- **Add machine (refused).** Click button `Add machine`. In dialog `Add machine`, fill textbox `Name` with `fm-settings-machines-add` and click `Add`. An alert reads `no machine named "fm-settings-machines-add" was found; type the name Tailscale shows for it`, the typed name stays, and no machine joins. Click `Cancel`. The list still has one item.
- **Add machine (duplicate).** Click `Add machine`, fill `Name` with `fm-machine` and click `Add`. An alert reads `a machine named "fm-machine" is already in the fleet`. Click `Cancel`. Reopening `Add machine` shows an empty `Name` (button `Add` is disabled until a name is typed).
- **Install the waiting release.** Section `Install the waiting release` says `No machine has a release waiting.`
- **Machine page.** In `Coordinator order`, click link `fm-machine`. The URL is `/settings/machines/<id>`, the heading is `fm-machine`, and the sections `In the shared settings` and `Kept on this machine` show. There is no `Update` and no `Remove from the fleet`. Under `Keys`, `Gateway key` reads `Set` and `Gateway management key` and `Vims token` read `Not set`.
- **Rename.** Fill textbox `Name` with `fm-settings-machines-renamed`. The bar `Unsaved changes` lists `Name fm-machine → fm-settings-machines-renamed` and shows `Save 1 change`. Click it. The bar leaves and the heading reads `fm-settings-machines-renamed`, as do the `Coordinator order` item and the article on `/machines`.
- **Limits.** Fill `Max sessions` `5`, `Max load per core` `4`, `Min free disk (GB)` `1`. The bar reads `Save 3 changes`. Click it. The bar lists each change (`Max sessions none → 5` and so on) and leaves after saving. On `/machines` the card reads `At most 5 sessions · load 4 per core · 1 GB disk free`.
- **Pause.** With the three limits set, fill `Max sessions` `0` and click `Save 1 change`. The page shows `Paused` with `Placement starts no new runs here, but gates still come.`, and the card at `/machines` shows a `Paused` chip and `At most 0 sessions · load 4 per core · 1 GB disk free`. Fill `Max sessions` `5` and save to resume. `Paused` leaves.
- **Clear limits.** Click button `Clear limits`. The three fields empty and the bar lists one change, `Limits At most 5 sessions · load 4 per core · 1 GB disk free → none`. `Clear limits` is already disabled, since the fields are blank. Click `Save 1 change`. The fields show the placeholder `No limit` and the card reads `No limits`.
- **Discard.** Fill `Max sessions` `9`, then click `Discard` in the bar. The field returns to its saved value (empty here, after Clear limits) and the bar is gone.
- **One limit alone.** On a machine with no limits, fill only `Max sessions` `0` and click `Save 1 change`. The bar leaves, `Max load per core` and `Min free disk (GB)` show `No limit`, the page shows `Paused`, and the card at `/machines` reads `At most 0 sessions`.
- **Persistence.** Fill all three limits (`3`, `4`, `1`), click `Save 3 changes`, reload `/settings/machines/<id>`. The fields read `3`, `4`, `1`.
- **Leave with unsaved edits.** Fill `Max sessions` `7`, then click link `Machines` in the top bar. The browser asks `You have unsaved changes. Leave and lose them?`; cancelling it keeps the page and the edit. Click `Discard`.
- **Kept on this machine.** Under `GitHub logins` (reads `None`), fill textbox `Login` with `fm-settings-machines-login` and the field labelled `Token` with a fake token, click `Add token` (disabled until both are filled). Status `Token stored for fm-settings-machines-login.` shows and both fields clear. The login row appears in the list after a few seconds, once the machine reports again, and survives a reload. Do not set `Gateway management key`: storing it raises a fleet alert within about 10 seconds, `The gateway at http://gateway.invalid:8317 does not answer: …`, which the page cannot clear, since it has no control to unset the key.
- **Make default.** Click `Make fm-settings-machines-login default` beside the login (it shows even with one login). Status `fm-settings-machines-login is the default once fm-settings-machines-renamed reports again.` shows; a few seconds later the row is marked `default` and the button is gone.
- **Cleanup.** On the page, click `Clear limits` and `Save 1 change`, fill `Name` with `fm-machine` and click `Save 1 change`. Card `fm-machine` reads `No limits`. A stored GitHub token has no delete control and goes with `stop.sh`.

## Gotchas

- Joining needs a second machine running `foundryd join`, so the join command, `<name> joined`, a second place in `Coordinator order` and the `Move` buttons cannot be reached. The isolated stack's Tailscale resolves no names, so `Add` always refuses an unknown name.
- Not drivable here: `Install the waiting release` with a release waiting, `Update` on a machine page (needs `<tag> is ready`), and `Remove from fleet` (needs a second machine). Their behaviour above is from source only.
- `Remove from the fleet` is hidden on the machine serving the page, and on a machine not yet in the machine list. Never remove `fm-machine`.
- A saved rename returns to the name `fm-machine` in Cleanup; leaving it renamed breaks later areas that look for the name.
- Clearing limits needs all three fields blank. A single blank field beside set values saves as no limit for that field: it shows `No limit`, and the card leaves it out (`At most 3 sessions · load 4 per core`).
- `Clear limits` is disabled while all three fields are blank.
- The name is trimmed on save, and a name typed with the same text around it counts as no change.
- Leaving the page with unsaved edits raises a browser confirm; dismissing it stays.
- A stored GitHub login has no delete control in the app; it stays until `stop.sh`.
- A saved login shows in the list only after the machine reports again (a few seconds).
- `Kept on this machine` is editable on the machine serving the page. Another machine is locked while offline or older.
- Tokens and keys are never shown; an input empties whatever the answer.
- The `Vims token` group belongs here, but Vims is not drivable.
- The `Name` field's accessible name is `Name`; the Add dialog's textbox is also `Name`, so scope by the dialog.
