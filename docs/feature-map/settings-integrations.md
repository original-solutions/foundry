# Settings: Vims

A user sees how much of the Vims pool is in use, sets Vims's login, vCPU limit and relay switch, and sees which machines hold a Vims token, at `/settings/integrations/vims`.

Source: web/src/SettingsIntegrations.tsx, web/src/VimsCapacity.tsx, web/src/vimsUse.ts, web/src/integrations.ts, web/src/settingsNav.ts

## Sub-features

- **Nav entries**: under `Integrations` in navigation `Settings`, after link `Credentials` ([settings-credentials.md](settings-credentials.md)), link `Vims` with its summary, such as `Vims 8 vCPU`. `Director` and `Council` are under `Intelligence`.
- **Pool capacity**: region `Pool capacity` reads `<n> of <limit> vCPU in use` against the saved limit, over a bar (meter `vCPU in use`) with one part per running Vims workspace. List `Running on Vims` names each part's issue and size, such as `#2406 · 2 vCPU`, or the workspace's own name and size when it has no issue, as for one started by hand, and then `Available <n> vCPU`. Use above the limit shows the true number, a full bar and no `Available`. When the use is not known, it reads `vCPU in use not known` with each reason, such as `No vCPU known for <workspace>, so it is not counted` or `Vims has not said whether <workspace> is running, so the vCPU in use is not known`, and shows no bar and no number.
- **Project overflow**: link `Project overflow →` opens Settings → Projects.
- **Vims page**: region `Vims` holds region `Host settings` with rows `Login`, `vCPU limit` (a number field) and `Relay` (role `switch`, with the word `On` or `Off` beside it), each with a short line of help. Note `About these settings`, under the cards, says in full what the page and each setting does.
- **Review bar**: edits wait in region `Unsaved changes` as `Vims vCPU limit 8 → 12` style old → new entries (an empty value reads `empty`), with buttons `Discard` and `Save <n> change(s)`. A value put back to what was saved leaves the bar.
- **Save**: `Save <n> change(s)` sends login, vCPU limit and relay together. Login is trimmed. A blank login saves as none.
- **vCPU check**: a vCPU limit that is empty, not a whole number or below 1 is refused beside the row with `The vCPU limit must be a whole number, 1 or more`, and one over 4,294,967,295 with `The vCPU limit must be a whole number, 1 or more, and at most 4,294,967,295`; nothing is sent.
- **Token**: region `Tokens by machine` lists each machine in the fleet (list `Vims token on each machine`), reading `Token set`, `No token stored` or `unknown`, each with a link to its page at `#vims`: `Set token →` (named `Set token on <machine>`) where none is stored, else `Manage →` (named `Manage token on <machine>`). The link lands on that page's `New Vims token` field under `Kept on this machine`, or on the lock's banner while that section is locked.
- **Locked by an older coordinator**: when the acting coordinator speaks a protocol older than `MIN_PROTOCOL`, `Login`, `vCPU limit` and `Relay` are disabled, each with `A host setting can be edited once the acting coordinator speaks protocol <n>` under it.
- **Refusal**: a refusal from the daemon shows beside the row it names, or at the top of `Host settings` as an alert when it names none.
- **Changed elsewhere**: an edited row whose saved value changes meanwhile reads `This changed elsewhere, to <value>, since you edited it.`, and the save button reads `Look again` once.
- **Leave guard**: leaving with unsaved edits asks `You have unsaved changes. Leave and lose them?`
- **Unknown integration**: `/settings/integrations/<name>` for a name not listed reads `No integration <name>` with link `Settings → Vims`.
- **Summary elsewhere**: the settings list's `Vims` entry has the limit and relay, and every project whose repo is on GitHub gets a Vims block in Settings → Projects (not mapped here); there is no owners list.

## How to get to it (user POV)

- URL `/settings/integrations/vims`, which `/settings/integrations` and `/settings/vims` open too.
- Link `Settings` in the top bar (role `banner`), then `Vims` under `Integrations` in the settings list. On a narrow screen, use the back link `‹ Settings` above the page (button `All settings`), then link `Vims` in dialog `All settings` (it reads the Vims summary and closes on the pick).
- Button `Jump to`, then type `vcpu`: option `vCPU limit` under section `Settings`, reading `Vims` and the limit, opens `/settings/integrations/vims#vcpu_limit` with that field focused. `Login` and `Relay` open `#login` and `#relay` the same way.

## Driving it

Preconditions:

- The app from the README's `Run the app`, desktop width, Vims settings never saved (login empty, vCPU limit 8, relay off); record them first.

The steps were driven in headless Chromium on the build of the branch for #2878, after doctor showed the served path was that checkout. A Vims run cannot be made here, so the bar with workspaces in it, use above the limit and use not known were not driven: `web/e2e/settings-vims.spec.ts` and `web/src/SettingsIntegrations.test.tsx` cover them.

- **Other addresses.** Open `/settings/integrations`. Heading `Vims` shows, and `Vims` is the entry marked open. Open `/settings/vims`. Heading `Vims` shows, and `Vims` is the entry marked open.
- **Phone.** At 390 wide, the back link `‹ Settings` (button `All settings`) opens a dialog with the groups `Operations`, `Intelligence`, `Review Gates`, `Integrations` and `Personal`. Click `Vims` in it: the dialog closes on Vims's page.
- **Nav entry.** In navigation `Settings`, the entry after `Credentials` is the link `Vims 8 vCPU`. Click it. The URL is `/settings/integrations/vims`.
- **Vims page.** Region `Vims` with heading `Vims` shows. Textbox `Login` is empty, spinbutton `vCPU limit` reads `8`, switch `Relay` is unchecked, and no region `Unsaved changes` shows.
- **Pool capacity.** Region `Pool capacity` reads `0 of 8 vCPU in use` over an empty bar, with `Available 8 vCPU`.
- **Project overflow.** Click link `Project overflow`. The URL is `/settings/projects`. Go back.
- **Review bar.** Fill `Login` with `fm-integrations-bot`, fill `vCPU limit` with `12`, check `Relay`. Region `Unsaved changes` reads `3 changes` with `Vims login empty → fm-integrations-bot`, `Vims vCPU limit 8 → 12` and `Vims relay off → on`, and buttons `Discard` and `Save 3 changes`. Region `Pool capacity` still reads `0 of 8 vCPU in use`. Set `vCPU limit` back to `8`: the bar reads `2 changes`. Click `Discard`: the bar goes and the fields return to their saved values.
- **vCPU check.** Fill `vCPU limit` with `0`, click `Save 1 change`. An alert `The vCPU limit must be a whole number, 1 or more` shows beside the row (and again in the bar's `Vims vCPU limit` entry); nothing is saved. Click `Discard`: the alert goes and `vCPU limit` reads `8`.
- **Leave guard.** Fill `Login` with `fm-integrations-guard`, then click link `Machines` in navigation `Foundry` and dismiss the native confirm (`You have unsaved changes. Leave and lose them?`). The URL stays `/settings/integrations/vims` and the bar stays. Click `Discard`.
- **Save.** Fill `Login` with `fm-integrations-bot`, `vCPU limit` with `12`, check `Relay`, click `Save 3 changes`. The bar goes, the fields keep `fm-integrations-bot`, `12`, checked, and region `Pool capacity` reads `0 of 12 vCPU in use`.
- **Summary elsewhere.** Link `Vims` in navigation `Settings` reads `12 vCPU · relay`.
- **Unknown integration.** Open `/settings/integrations/fm-integrations-nope`. Region and heading `fm-integrations-nope`, text `No integration fm-integrations-nope`, and link `Settings → Vims`; click it and the URL is `/settings/integrations/vims`.
- **Token link.** List `Vims token on each machine` reads `fm-machine` and `No token stored`. Click link `Set token on fm-machine`. The URL is `/settings/machines/<id>#vims` and the field labelled `New Vims token` under `Kept on this machine` has focus. Go back.
- **Persistence.** Reload `/settings/integrations/vims`. The fields and region `Pool capacity` still read the saved values and the navigation's summary is unchanged.
- **Cleanup.** Fill `vCPU limit` with `8`, uncheck `Relay`, click `Save 2 changes`. Link `Vims` in the navigation reads `8 vCPU`. Reload `/settings/integrations/vims`: `vCPU limit` `8`, `Relay` unchecked. The login `fm-integrations-bot` stays until `stop.sh`.

## Gotchas

- Saving Vims settings writes only to the coordinator's own settings, so it works with no Vims token. Nothing here reaches Vims: the token lives under Settings → Machines → `Kept on this machine` and is not read or set on this page. A token that is set and any run on Vims need a real Vims account and are not drivable here.
- A save sends all three fields, not only the edited ones, and never partial. The bar counts changed fields only.
- `vCPU limit` is typed as a number: `12.0` or `012` counts as no change from `12`. The login starts empty.
- The bar's per-field names (`Vims login`, `Vims vCPU limit`, `Vims relay`) differ from the row labels (`Login`, `vCPU limit`, `Relay`). Scope a click to region `Unsaved changes`.
- A project whose repo is on GitHub gets a Vims block in Settings → Projects, whatever this page holds. The demo project's repo is a local bare repo, not a GitHub URL, so no block shows. Turning Vims on for a project needs a template and a real Vims.
- The `Look again` state needs the saved value to change while a row is being edited (a second browser or machine). It is not reachable with one tab.
- The daemon's own refusals (other than the vCPU check) depend on its validation. A refusal not tied to a row shows as a red alert above the first row.
- At 390 wide the phone copy is shorter: no line under the heading, the name `Pool capacity` and the help of `Login` and `vCPU limit` are for a screen reader only, a stored token reads `Set` and a missing one `Set token`, and `Project overflow` follows the tokens.
- `Relay` on also blocks a machine on an older build from joining. Leave it off unless a step sets it, and restore it in Cleanup.
- Vims is the only integration, and `/settings/integrations/<other>` is the only way to see the unknown-integration text.
- `Integrations` in the settings list is a group name, not a link. Link `Vims`'s name carries its summary, so match it by prefix.
