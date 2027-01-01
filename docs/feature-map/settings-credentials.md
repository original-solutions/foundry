# Settings: Credentials

A user sees each GitHub account the fleet uses, which machines hold its token, and gives one token to many machines at once, at `/settings/credentials`.

Source: web/src/SettingsCredentials.tsx, web/src/githubAccounts.ts, web/src/machineAccess.ts, web/src/machineSecrets.ts

## Sub-features

- **Accounts**: section `GitHub`, list `GitHub accounts`, one button per login that a listed machine holds, and the default login of All projects even when no machine holds it. Names that differ only in case are one account. The default is first and reads `Project default`; the others follow by name and read `Available for project overrides`. Each has a bar with one segment per machine in coordinator order, and `<n> of <all>`. Link `Project login settings →` opens Settings → Projects.
- **Chosen account**: its login, `<n> of <all> machines confirmed`, and list `Machine access`, one item per machine reading `Token stored`, `No token`, `Offline` or `Update needed`. An offline machine reads `Offline` whatever it last reported. A machine that holds the token links to its page. The default also has link `Project defaults →`.
- **Notice**: `<n> machines can receive this login` with their names while some have no token, or `Default for new projects` for a default that none is missing.
- **Form**: button `Add token`, or `Manage tokens` when no machine is missing it, opens textboxes `GitHub login` (read only) and `Personal access token` and list `Choose machines`. Machines with no token start checked and read `Add token`; a checked one also shows `Selected`; those that hold one read `Already stored` and start unchecked, and `Manage tokens` checks none. An offline or outdated machine has a lock in place of a box. The button reads `Add token on <n> machine(s)` and is disabled with no token or no machine, and until the project default has been read: the form then reads `Loading…`, or `The project default login could not be read: ` and the reason. `Cancel` clears the token.
- **Add account**: button `Add account` opens the same form as `Add GitHub account` with an empty login, and the list shows `New account`, then `Added to the fleet` until the page is left. With no account at all the page opens on this form. A bad login shows `A GitHub login is letters, digits, - and _, at most 39 characters.` A login some machine already holds is stored in that machine's spelling, unless the machine's own default login is that account in another letter case: then it is stored in that default's spelling, and for the project default account in both. Every other spelling of the account the machine already holds is replaced too, one `POST` for each spelling, and each one already held is sent even when one before it fails. When the project default's spelling is not held and its `POST` fails, an own default's spelling the machine does not hold is not sent, so that a retry can still store both. The row reads `Save failed` when any was refused, else `Not confirmed` when any had no answer, and can still count for a token held before or for a spelling this save stored. Where both are stored, holding either makes the row read `Token stored` and count. Where only the own default's spelling is, the row reads `No token` and is not counted until the machine holds that one.
- **Results**: machines are stored in turn. After the last answer the form closes and the notice reads `Token saved on <n> machine(s)` and `The token field was cleared.`, with `Offline and outdated machines were skipped.` when some were, or `<n> saved · <n> failed` naming the machines that failed. Rows read `Token saved`, `Save failed` with the reason and button `Retry`, or `Not confirmed` when no answer came, until the machine reports again. With several spellings needed, a report that shows one arriving does not settle the others, and a row with a spelling held back keeps the status of the save that failed, `Save failed` when it was refused or `Not confirmed` when it had no answer, until the machine reports that spelling or the token is sent again. `Retry` opens the form with only that machine checked and an empty token; the notice's `Retry failed machine`, or `Retry failed machines` when several did, checks them all.
- **On a phone**: one column, the accounts first, and `<n> machines need a token` in place of `<n> machines can receive this login`. The form is titled `Share a token`. Once an account exists, below 720px wide the form takes the whole page, and the back link above it reads `‹ Credentials` and closes it. From 720px the Settings menu shows in place of that link, and the accounts stay above the form. Before the first account, `Project login settings →` is under the accounts. Its button reads `Add on <n> machine(s)`. The links under the machines read `Machine settings` and `Project logins`.

## How to get to it (user POV)

- URL `/settings/credentials`.
- Link `Settings` in the top bar (role `banner`), then `Credentials`, first under `Integrations` in the settings list. On a narrow screen, use the back link `‹ Settings` above the page (button `All settings`), then `Credentials` in dialog `All settings`.
- Button `Jump to`, then type `credentials`: option `Settings: Credentials`.
- Settings → Machines, section `Credentials`, link `Manage accounts →`.

## Driving it

Preconditions:

- The app from the README's `Run the app`, desktop width, on a fresh data folder: no login stored, no default login set, one machine `fm-machine`.

The steps were driven in headless Chromium on the build of the branch for #2877, after doctor showed the served path was that checkout.

- **Empty page.** In navigation `Settings`, click link `Credentials`. The URL is `/settings/credentials`. The page opens on `Add GitHub account`, the list has `New account` with `0 of 1`, `Choose machines` has `fm-machine` checked reading `Add token`, and `1 selected`.
- **Bad login.** Type `bad login!` in `GitHub login` and any text in `Personal access token`. An alert reads `A GitHub login is letters, digits, - and _, at most 39 characters.` and `Add token on 1 machine` is disabled.
- **Add an account.** Type `fm-credentials-bot` in `GitHub login` and click `Add token on 1 machine`. `POST /api/machines/<id>/secrets` sends `{"name":"github:fm-credentials-bot","value":"<token>"}` and answers `204`. The notice reads `Token saved on 1 machine`, the row `fm-machine` reads `Token saved`, and the account reads `Added to the fleet`, with `1 of 1` once the machine reports.
- **Reload.** The row reads `Token stored`, the account `Available for project overrides`, and the head `1 of 1 machines confirmed`.
- **Manage tokens.** Click `Manage tokens`. `fm-machine` reads `Already stored` and is not checked, and `Add token on 0 machines` is disabled. Type a token, click `Cancel`, then `Manage tokens` again: `Personal access token` is empty.
- **A machine's own default in another case.** Add `fm_bot` with `Add account`, wait for `1 of 1 machines confirmed`, then run `fd github default FM_BOT`. Within a few seconds the row reads `No token` and the head `0 of 1 machines confirmed`. `Add token` sends two `POST`s, `github:FM_BOT` then `github:fm_bot`, so the copy already held is replaced too. After a reload the account reads `FM_BOT` and the row `Token stored`.
- **The project default in another case.** On a fresh data folder, add `fm_bot`. In Settings → Projects choose `fm_bot` in `Default GitHub login` and click `Save 1 change`, then run `fd github default FM_BOT`. On Credentials, `fm_bot` reads `Project default`, the row `Token stored` and the head `1 of 1 machines confirmed`. `Manage tokens`, with `fm-machine` ticked, sends two `POST`s, `github:fm_bot` then `github:FM_BOT`. The row still reads `Token stored` after a reload.
- **Links.** Link `fm-machine` in `Machine access` opens `/settings/machines/<id>`, `Machine settings →` opens `/settings/machines` and `Project login settings →` opens `/settings/projects`.
- **On a phone.** At 390 wide, click `Add account`. The list `GitHub accounts` is gone, the heading is `Share a token`, the button reads `Add on 1 machine` and the only link above the page is `‹ Credentials`. Click it: the accounts are back, under `‹ Settings`.

## Gotchas

- A machine whose own default is `FM_BOT` and that holds only `FM_BOT` reads `Token stored` for a project default `fm_bot`, but cannot get the `fm_bot` spelling from this page: both `POST`s answer `204`, and the daemon stores each under the held `FM_BOT` (`held_name` in `crates/foundryd/src/secrets.rs`). Runs do not need it: a lookup of `fm_bot` finds the `FM_BOT` token (`github_token` in the same file). To list both spellings all the same, `fd github default fm_bot` makes the row read `No token`; `Add token` then stores `fm_bot`, and after `fd github default FM_BOT` the row reads `Token stored`. Driven with the project default's letter case set through `POST /api/factory/settings`.
- The API cannot clear a GitHub login, so a stored one stays until `stop.sh` deletes the data folder. Use a new login for a second try.
- Combobox `Default GitHub login` in Settings → Projects is disabled until the daemon has set the project defaults, about a minute after a fresh launch.
- One machine shows no failed, offline or outdated row. `web/src/SettingsCredentials.test.tsx` covers those, the retry and the lost answer.
