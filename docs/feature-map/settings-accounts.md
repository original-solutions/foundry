# Settings: AI accounts

A user sets the provider, model and effort new sessions start with, and signs Claude accounts in on a machine through Claude Code's own `claude auth login`, at `/settings/accounts`. A machine's page says whether that machine runs through a gateway instead.

Source: web/src/SettingsAccounts.tsx, web/src/AddAccount.tsx, web/src/ModelPicker.tsx, web/src/EffortPicker.tsx, web/src/accounts.ts, web/src/accountIcons.tsx, web/src/MachineGateway.tsx, crates/foundryd/src/api/accounts.rs, crates/foundryd/src/accounts.rs

## Sub-features

- **Nav entry**: under `Fleet` in navigation `Settings`, link `AI accounts` sits between `Machines` and `Integrations`, followed by a summary (`None` with no account).
- **Defaults for new sessions**: heading `Manual sessions and schedules start with`, then rows `Provider`, `Model` and `Effort`, each with a line of help, then `The factory keeps its own model and effort.` Button `Provider Claude` opens a menu with the one menuitemradio `Claude`. Button `Model <model>` opens the shared model picker: textbox `Search models`, group `Models` of toggle buttons, the aliases `opus`, `sonnet`, `haiku`, `fable`, then `claude-opus-5-6`, `claude-opus-5-5`, `claude-sonnet-5-6`, `claude-sonnet-5-5`, `claude-haiku-5-5`, `claude-haiku-4-5-20251001`, `claude-fable-5-2`, `claude-fable-5-1`, and `Custom model…` for a typed name. `Effort` is a select of `low`, `medium`, `high`, `xhigh`, `max`; an unknown stored effort shows as `<effort> (not a known effort)` with the help `Not a known effort, so a new session starts at high.` A pick is stored at once with `POST /api/accounts/defaults`, which sends all three.
- **Locked by an older coordinator**: when the acting coordinator speaks a protocol older than `ACCOUNTS_SINCE`, the rows and account actions are held and read `An account setting can be edited once the acting coordinator speaks protocol <n>`.
- **Claude list**: heading `Claude`, `Preferred where signed in, top to bottom`, and a note that each account is its own Claude Code home that does not carry `~/.claude`. With no account, no list shows, only button `Add Claude account`.
- **Add Claude account**: dialog `Add Claude account` says a terminal opens on the chosen machine running `claude auth login`, finished in Anthropic's own flow, and that Foundry never sees the token. It has radiogroup `Machine` and buttons `Cancel` and `Open sign-in terminal`.
- **Sign-in result**: `Open sign-in terminal` calls `POST /api/machines/<id>/accounts/sign-in` `{"provider":"claude"}`, which answers `{"sign_in":"<id>","terminal":"<id>"}`, then polls `POST /api/machines/<id>/accounts/sign-in/<sign_in>`. A failed sign-in shows its reason in the dialog with button `Done`.
- **Model gateway (machine page)**: region `Model gateway` on `/settings/machines/<id>` says `Off by default. Sessions on <machine> sign in with the AI accounts list.`, has radiogroup `Route this machine's Claude sessions through a gateway` (`Off · default`, `On · shown below`), group `Gateway URL`, the usage-policy warning, and the line that the AI accounts list does not apply while the gateway is on.
- **New session and New task**: their model, effort and account fields are mapped in [new-task](new-task.md) (`Stored defaults`, `New session`).

## How to get to it (user POV)

- URL `/settings/accounts`.
- Link `Settings` in the top bar (role `banner`), then link `AI accounts` in navigation `Settings`.
- The gateway section: `Settings`, then `Machines`, then the machine; or URL `/settings/machines/<id>`.

## Driving it

Preconditions:

- The app from the README's `Run the app`. Its machine is a gateway machine: `launch.sh` sets `FOUNDRY_GATEWAY_URL` and the `gateway` secret.
- No model or effort stored, or the ones this area's Cleanup and [new-task](new-task.md)'s leave: button `Model opus`, and combobox `Effort` holding `high`.
- No Claude account signed in.

- **Open.** Click link `Settings` in the top bar, then link `AI accounts` (it reads `AI accounts None`). The URL is `/settings/accounts`. Heading `AI accounts` reads `Which model new sessions start with, and which accounts they run on.` Heading `Manual sessions and schedules start with` has buttons `Provider Claude` and `Model opus`, and combobox `Effort` holding `high`. Heading `Claude` has `Preferred where signed in, top to bottom` and button `Add Claude account`, and no list.
- **Menus.** Click button `Provider Claude`: the menu holds menuitemradio `Claude`, checked. Press `Escape`. Button `Model opus` opens toggle buttons for the four aliases (`opus` pressed), then the eight ids, and button `Custom model…`. Filling textbox `Search models` with `opus` leaves `opus`, `claude-opus-5-6` and `claude-opus-5-5`; with `5-5` it leaves `claude-opus-5-5`, `claude-sonnet-5-5` and `claude-haiku-5-5`. Press `Escape`. Combobox `Effort` holds `high` and offers `low`, `medium`, `high`, `xhigh`, `max`.
- **Pick a version.** Click button `Model opus`, then button `claude-opus-5-5`. `POST /api/accounts/defaults` sends `{"provider":"claude","model":"claude-opus-5-5","effort":"high"}` and answers `200`. Reload and click button `Model claude-opus-5-5`: that row is pressed and `Custom model…` is still a button. Click button `opus` (exact name: it also matches `claude-opus-5-6` and `claude-opus-5-5`): the button reads `Model opus`.
- **Pick.** Click button `Model opus`, then button `sonnet` (exact name: it also matches `claude-sonnet-5-6` and `claude-sonnet-5-5`). `POST /api/accounts/defaults` sends `{"provider":"claude","model":"sonnet","effort":"high"}` and answers `200`, and the button reads `Model sonnet`. Select `medium` in combobox `Effort`. The call sends `{"provider":"claude","model":"sonnet","effort":"medium"}`.
- **Persistence.** Reload. The button still reads `Model sonnet`, and combobox `Effort` holds `medium`.
- **Add dialog.** Click button `Add Claude account`. Dialog `Add Claude account` reads `Pick the machine to sign in on. A terminal opens there running claude auth login. Finish the sign-in in your browser, in Anthropic's own flow. Foundry never sees your token.` Radiogroup `Machine` has radio `fm-machine` (`fm-machine online`), checked and focused. Click button `Cancel`: the dialog closes.
- **Sign-in against the fake agent.** Click button `Add Claude account`, then button `Open sign-in terminal`. `POST /api/machines/<id>/accounts/sign-in` answers `200` with `{"sign_in":"<id>","terminal":"<id>"}`, and the poll of `/accounts/sign-in/<sign_in>` answers `{"state":"failed","reason":"The sign-in could not be checked, so no account was added. Start it again; if it fails again, this machine's daemon log says why."}`. The dialog shows that reason with button `Done`. Press `Escape`: the page is as before, with no account listed.
- **Model gateway.** Open `/settings/machines/<id of fm-machine>`. Region `Model gateway` reads `Off by default. Sessions on fm-machine sign in with the AI accounts list.` Radiogroup `Route this machine's Claude sessions through a gateway` has radio `On · shown below` checked, and both radios are disabled, because `FOUNDRY_GATEWAY_URL` set it at install. Group `Gateway URL` reads `Set`, with the line `Set at install (FOUNDRY_GATEWAY_URL), so it cannot be changed here.` under it. Below: `Gateway key: under Kept on this machine.`, `A gateway is for upstreams you are permitted to call. Anthropic's Usage Policy prohibits services that route requests through consumer subscriptions. Foundry does not check what is behind it.` and `While the gateway is on, this machine's sessions use it and the AI accounts list does not apply here. Model and effort defaults still do.`
- **Cleanup.** On `/settings/accounts`, click button `Model sonnet`, then button `opus` (exact name), and select `high` in combobox `Effort`. The button reads `Model opus` and the combobox holds `high`.

## Gotchas

- The fake agent stands in for `claude`, so `claude auth login` and `claude auth status` fail and a sign-in never succeeds here. An account row, its sign-in lines (`Ready`, `Signed out`, `At limit`, `Failed`), reordering, `Disable`, `Enable` and `Remove`, the default login, and New session's refusals (`Try again`, `Sign in again`, `Pick another account`) cannot be driven in this app. Their behaviour is in `docs/specs/ai-accounts.md` and the unit tests.
- The launch machine is a gateway machine, so New session's `Account` reads `Gateway` and the gateway radios are locked. A machine with no `FOUNDRY_GATEWAY_URL` takes the radios and the `Gateway URL` input; this app does not have one.
- Names match by substring: an alias also finds its family's versions (`opus` finds `claude-opus-5-6` and `claude-opus-5-5`), and `high` also finds `xhigh`, so pick a model or an effort with an exact match.
- A model or effort pick is saved at once: there is no review bar and no `Save` button on this page.
