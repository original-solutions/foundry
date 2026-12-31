# Settings: Integrations

A user lists the hosts runs can build on besides the fleet's machines at `/settings/integrations`, and sets Vims's login, vCPU limit and relay switch at `/settings/integrations/vims`.

Source: web/src/SettingsIntegrations.tsx, web/src/integrations.ts, web/src/settingsNav.ts

## Sub-features

- **Integration list**: list `Integrations` has one link per integration (Vims is the only one) with its one-line summary, such as `8 vCPU`.
- **Nav entry**: (link names are the integration then its summary) under `Integrations` in the settings list, a link per integration with the same summary.
- **Vims page**: region `Vims` with rows `Login`, `vCPU limit` (a number field) and `Relay` (a checkbox), each with a line of help.
- **Review bar**: edits wait in region `Unsaved changes` as `Vims vCPU limit 8 → 12` style old → new entries (an empty value reads `empty`), with buttons `Discard` and `Save <n> change(s)`. A value put back to what was saved leaves the bar.
- **Save**: `Save <n> change(s)` sends login, vCPU limit and relay together. Login is trimmed. A blank login saves as none.
- **vCPU check**: a vCPU limit that is empty, not a whole number or below 1 is refused beside the row with `The vCPU limit must be a whole number, 1 or more`, and one over 4,294,967,295 with `The vCPU limit must be a whole number, 1 or more, and at most 4,294,967,295`; nothing is sent.
- **Token**: row `Token` lists each machine in the fleet (list `Vims token on each machine`) as a link to its page at `#vims`, reading `Set`, `Not set` or `unknown`; the link lands on that page's `New Vims token` field under `Kept on this machine`, or on the lock's banner while that section is locked.
- **Locked by an older coordinator**: when the acting coordinator speaks a protocol older than `MIN_PROTOCOL`, `Login`, `vCPU limit` and `Relay` are disabled, each with `A host setting can be edited once the acting coordinator speaks protocol <n>` under it.
- **Refusal**: a refusal from the daemon shows beside the row it names, or at the top of the form as an alert when it names none.
- **Changed elsewhere**: an edited row whose saved value changes meanwhile reads `This changed elsewhere, to <value>, since you edited it.`, and the save button reads `Look again` once.
- **Leave guard**: leaving with unsaved edits asks `You have unsaved changes. Leave and lose them?`
- **Unknown integration**: `/settings/integrations/<name>` for a name not listed reads `No integration <name>` with link `Settings → Integrations`.
- **Summary elsewhere**: the same summary shows in the settings list and on the list page, and every project whose repo is on GitHub gets a Vims block in Settings → Projects (not mapped here); there is no owners list.

## How to get to it (user POV)

- URL `/settings/integrations` for the list, `/settings/integrations/vims` for Vims.
- Link `Settings` in the top bar (role `banner`), then `Integrations` in the settings list (fleet group), then link `Vims` in list `Integrations` or under `Integrations` in the settings list. On a narrow screen the categories are a row above the page, with no entries under `Integrations`; use list `Integrations` on the page, or button `All settings` at the row's end, then link `Vims` in dialog `All settings` (it reads the Vims summary and closes on the pick).
- Button `Jump to`, then the settings row for Integrations if listed.
- Button `Jump to`, then type `vcpu`: option `vCPU limit` under section `Settings`, reading `Integrations › Vims` and the limit, opens `/settings/integrations/vims#vcpu_limit` with that field focused. `Login` and `Relay` open `#login` and `#relay` the same way.

## Driving it

Preconditions:

- The app from the README's `Run the app`, desktop width, Vims settings never saved (login empty, vCPU limit 8, relay off); record them first.

- **Integration list.** Open `/settings/integrations`. Region `Integrations` with heading `Integrations` shows, and list `Integrations` has a link named `Vims 8 vCPU` (name then summary).
- **Nav entry.** In navigation `Settings`, `Integrations` is a link and the entry beneath it is the link `Vims 8 vCPU`. Click it. The URL is `/settings/integrations/vims`.
- **Vims page.** Region `Vims` with heading `Vims` shows. Textbox `Login` is empty, spinbutton `vCPU limit` reads `8`, checkbox `Relay` is unchecked, and no region `Unsaved changes` shows.
- **Review bar.** Fill `Login` with `fm-integrations-bot`, fill `vCPU limit` with `12`, check `Relay`. Region `Unsaved changes` reads `3 changes` with `Vims login → fm-integrations-bot`, `Vims vCPU limit 8 → 12` and `Vims relay off → on`, and buttons `Discard` and `Save 3 changes`. Set `vCPU limit` back to `8`: the bar reads `2 changes`. Click `Discard`: the bar goes and the fields return to their saved values.
- **vCPU check.** Fill `vCPU limit` with `0`, click `Save 1 change`. An alert `The vCPU limit must be a whole number, 1 or more` shows beside the row (and again in the bar's `Vims vCPU limit` entry); nothing is saved. Click `Discard`: the alert goes and `vCPU limit` reads `8`.
- **Leave guard.** Fill `Login` with `fm-integrations-guard`, then click link `Machines` in navigation `Foundry` and dismiss the native confirm (`You have unsaved changes. Leave and lose them?`). The URL stays `/settings/integrations/vims` and the bar stays. Click `Discard`.
- **Save.** Fill `Login` with `fm-integrations-bot`, `vCPU limit` with `12`, check `Relay`, click `Save 3 changes`. The bar goes and the fields keep `fm-integrations-bot`, `12`, checked.
- **Summary elsewhere.** Click link `Integrations` in navigation `Settings` (or open `/settings/integrations`). Link `Vims` reads `fm-integrations-bot · 12 vCPU · relay`.
- **Unknown integration.** Open `/settings/integrations/fm-integrations-nope`. Region and heading `fm-integrations-nope`, text `No integration fm-integrations-nope`, and link `Settings → Integrations`; click it and the URL is `/settings/integrations`.
- **Token link.** In list `Vims token on each machine`, click link `fm-machine`. The URL is `/settings/machines/<id>#vims` and the field labelled `New Vims token` under `Kept on this machine` has focus. Go back.
- **Persistence.** Reload `/settings/integrations/vims`. The fields still read the saved values and the list summary is unchanged.
- **Cleanup.** Fill `vCPU limit` with `8`, uncheck `Relay`, click `Save 2 changes`. The list reads `fm-integrations-bot · 8 vCPU`. Reload `/settings/integrations/vims`: `vCPU limit` `8`, `Relay` unchecked. The login `fm-integrations-bot` stays until `stop.sh`.

## Gotchas

- Saving Vims settings writes only to the coordinator's own settings, so it works with no Vims token. Nothing here reaches Vims: the token lives under Settings → Machines → `Kept on this machine` and is not read or set on this page. The `Vims token` row and any run on Vims need a real Vims account and are not drivable here.
- A save sends all three fields, not only the edited ones, and never partial. The bar counts changed fields only.
- `vCPU limit` is typed as a number: `12.0` or `012` counts as no change from `12`. The login starts empty.
- The bar's per-field names (`Vims login`, `Vims vCPU limit`, `Vims relay`) differ from the row labels (`Login`, `vCPU limit`, `Relay`). Scope a click to region `Unsaved changes`.
- A project whose repo is on GitHub gets a Vims block in Settings → Projects, whatever this page holds. The demo project's repo is a local bare repo, not a GitHub URL, so no block shows. Turning Vims on for a project needs a template and a real Vims.
- The `Look again` state needs the saved value to change while a row is being edited (a second browser or machine). It is not reachable with one tab.
- The daemon's own refusals (other than the vCPU check) depend on its validation. A refusal not tied to a row shows as a red alert above the first row.
- `Relay` on also blocks a machine on an older build from joining. Leave it off unless a step sets it, and restore it in Cleanup.
- The page has no add or remove for integrations. Vims is the only entry, and `/settings/integrations/<other>` is the only way to see the unknown-integration text.
- On the settings list, `Integrations` has no line of its own (the summary shows on the entry beneath it).
