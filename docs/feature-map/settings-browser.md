# Settings: this browser

A user sets how this browser tells them about sessions, which theme it shows and reads the list of every key Foundry answers. Each choice is kept in this browser only and takes effect the moment it is made.

Source: web/src/SettingsNotifications.tsx, web/src/SettingsAppearance.tsx, web/src/SettingsKeyboard.tsx, web/src/notify.ts, web/src/theme.ts, web/src/KeySheet.tsx

## Sub-features

- **Notification switches**: switches `Cards in the page`, `Desktop alerts` and `Catch-up when you come back`, each with a line saying what it does.
- **Browser permission**: the line `Browser permission: …` reads `not asked yet`, `allowed`, `blocked` or `not supported`. `Desktop alerts` is disabled while it reads `blocked` or `not supported`.
- **Nav summary**: under link `Notifications` in navigation `Settings`, a line lists what is on (`cards · desktop · catch-up`, in that order, only the ones on, or `all off`).
- **Theme**: radiogroup `Theme` with radios `Dark`, `Light` and `System`, each a card holding a small picture of Foundry drawn in that theme's colours; `System` shows the device's theme and follows it. Each picture's top bar is drawn in its own theme too. A browser that never chose starts on `System`.
- **Appearance summary**: under link `Appearance`, a line reads the current choice (`dark`, `light` or `system`).
- **Keyboard list**: every key Foundry answers, grouped by where it works. Read-only.

## How to get to it (user POV)

- Link `Notifications`, `Appearance` or `Keyboard` under `This browser` in navigation `Settings`, once Settings is open.
- Settings opens from the sliders link `Settings` in the top bar, `Cmd+,` (`Ctrl+,` on a non-Mac keyboard) with focus outside a field, or the jump palette (`Settings`, `Settings: Notifications` and so on).
- URLs `/settings/notifications`, `/settings/appearance`, `/settings/keyboard`.
- In the jump palette, type a choice's words (`desktop`, `catch-up`): option `Desktop alerts` under section `Settings`, reading `Notifications` and `On`, `Off` or `Blocked`, opens `/settings/notifications#desktop` with its switch focused. `#cards` and `#away` land on the other two. Option `Theme` (`Appearance`, `Dark`, `Light` or `System`) opens `/settings/appearance`.
- Theme also switches from the jump palette command `Switch to light theme` or `Switch to dark theme`.
- Keyboard list also opens as dialog `Keyboard` by pressing `?` with focus outside a field, or from the jump palette command `Keyboard shortcuts`.

## Driving it

Preconditions:

- The app from the README's `Run the app`, in a fresh browser profile so nothing is stored yet.
- Open `/settings/notifications` first. The page's own `Notifications` heading shows.

- **Notification switches.** Switch `Cards in the page` is checked, `Desktop alerts` is not, `Catch-up when you come back` is checked. Click `Cards in the page`. It becomes unchecked and the other two keep their state.
- **Nav summary.** In navigation `Settings`, link `Notifications` reads `cards · catch-up` before the click above and `catch-up` after it. Click `Cards in the page` again to turn it back on and the line returns to `cards · catch-up`. Click `Catch-up when you come back` and `Cards in the page` so both are off: the line reads `all off`. Click both again so both are on: the line reads `cards · catch-up`.
- **Browser permission.** On a fresh profile, text `Browser permission: not asked yet` shows between `Desktop alerts` and `Catch-up when you come back`, and switch `Desktop alerts` is enabled and unchecked. Read it only: do not click the switch (see Gotchas).
- **Theme.** Open `/settings/appearance`. Radio `Dark` is checked in radiogroup `Theme`, with the line `Kept in this browser. Switch to light theme in the jump palette (⌘K) sets the same choice.` Each radio holds a picture of Foundry: `Dark`'s has a dark body under a dark top bar (`rgb(14, 15, 17)`), `Light`'s a light body under a light top bar (`rgb(245, 246, 247)`), whatever the page's theme. Click radio `Light`. The light theme opens out in a circle from that card, then it is checked, `Dark` is not, and `<html>` carries `data-theme="light"`. The banner turns light (`rgb(245, 246, 247)`), and no line says the Flow board stays dark. Clicking `Light` again changes nothing. Link `Appearance` in navigation `Settings` reads `light`.
- **Appearance summary.** Press `Cmd+K` (`Ctrl+K`), type `theme`, and the option `Switch to dark theme` shows. Choose it. Radio `Dark` is checked again and the link reads `dark`. The palette's command and the radios are one setting.
- **Keyboard list.** Open `/settings/keyboard`. Heading `Keyboard` shows with text `You cannot change them here`, and headings `Anywhere`, `A terminal`, `The Flow board, with a card selected`, `A peek's steps, with the keyboard on them`, `The Flow board`, `What holds work back`, `Going through what needs you`, `The Flow board, when something changed since you looked`, `The task box`, `The jump palette`, `Find in a terminal`, `A workspace's changes`, `A name being edited, a machine's or a session's` and `A reply box, on a card or a toast`. Under `Anywhere`, term `Esc` is defined as `Close what is on top: a dialog, sheet or card`, term `?` as `This list, while the keyboard is not in a field or a terminal` and term `⌘,` as `Settings, while the keyboard is not in a field or a terminal`. The headings show in capitals but their names are as listed.
- **Keyboard dialog.** Open `/`, click link `Foundry` in banner so focus is outside a field, and press `?`. Dialog `Keyboard` opens with the same groups. Press `Esc` and it closes.
- **Settings shortcut.** From `/`, click link `Foundry` in banner and press `Meta+Comma` (`"$PWCLI" press Meta+Comma`). The page goes to `/settings` and region `Factory` shows. Open the jump palette (`Cmd+K`) and type `settings`: the options include `Settings` (with `⌘,` shown), `Settings: Factory`, `Settings: Notifications`, `Settings: Appearance`, `Settings: Keyboard` and the rest.
- **Persistence.** Click `Notifications`, turn `Catch-up when you come back` off, open `Appearance`, pick radio `Light`, and reload the page. Radio `Light` is still checked, and on `Notifications` only `Cards in the page` is checked and the summary reads `cards`.
- **Cleanup.** Pick radio `Dark` on `Appearance`. On `Notifications` turn `Catch-up when you come back` back on, so `Cards in the page` and `Catch-up when you come back` are checked and `Desktop alerts` is not. The summaries read `cards · catch-up` and `dark`.

## Gotchas

- `Desktop alerts` needs the browser's permission prompt, which a headless browser cannot answer. Seen: one click on the switch makes the headless browser deny at once. The switch stays off, `Browser permission:` flips from `not asked yet` to `blocked` for the rest of the session (it survives a reload), the switch becomes disabled and its line reads `Blocked for this site: allow notifications in the browser's site settings.` So read the line before touching anything and do not click the switch; a driver that did needs a new browser profile to see `not asked yet` again. `allowed` and `not supported` were not seen.
- `Meta+Comma` opens settings in the automated browser (it reports a Mac platform), from `/` after clicking link `Foundry` in banner. `Control+Comma` did nothing there; the shortcut is the Mac one in that browser. On the first-run screen the task box is focused on load, so pressing it straight after opening the page does nothing: the shortcut is ignored while a field has focus. Click a plain link first. The Flow board focuses no field on load, so there it works at once.
- Each switch is a button with role `switch`, not a checkbox. Read `checked`, not `selected`.
- `Desktop alerts` also reads checked only while permission is `allowed`. A stored `on` with permission not granted shows unchecked.
- Nothing in these pages is sent to the daemon. State lives in this browser's localStorage (`foundry.notify`, `foundry.theme`), so a new profile starts at the defaults and another browser is unaffected.
- No `Save` bar: unlike the fleet categories, a change here saves on click. A reload is the only persistence check.
- Cards, desktop alerts and the catch-up card are not driven here. What they show is outside this file (see [flow](flow.md) § Toasts and While you were away, which were not driven either).
- The keyboard page cannot rebind keys. `?` types into a focused field or terminal instead of opening the list, so click a plain link (such as `Foundry` in banner) first. `⌘` shortcuts such as `⌘K` still work with the terminal focused (see [terminal](terminal.md)).
- `/settings` itself lands on the `Factory` page, not on a browser setting.
- The three switches' stored value is `foundry.notify` (`{"cards":true,"desktop":false,"away":true}` after any click) and `foundry.theme` is `dark`, `light` or `system`; both are absent until a first change, so Cleanup leaves them at the defaults rather than absent.
- The theme help line reads `Switch to light theme in the jump palette (<key>)` and flips with the theme, so match it by pattern.
- `Settings` appears twice on the page only while a fleet alert shows, and the fresh app shows none (`GET /api/attention` answers `{"items":[]}`). Scope the top-bar link to role `banner`.
