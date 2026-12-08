# Board

The home page at `/`: one card per workspace, grouped by what needs you, with the Shipping and Timeline lenses, a peek panel, the Sessions list and the jump palette.

Source: web/src/Board.tsx, web/src/BoardList.tsx, web/src/BoardPeek.tsx, web/src/lanes.ts, web/src/staged.ts, web/src/Shipping.tsx, web/src/Timeline.tsx, web/src/SessionList.tsx, web/src/JumpPalette.tsx, web/src/AlertsBell.tsx, web/src/Toasts.tsx, web/src/Away.tsx, web/src/attention/AttentionList.tsx, web/src/SettingsNotifications.tsx

## Sub-features

- **Cards**: one card per workspace with its title link, project face, `project · branch`, a row per terminal, and button `Archive <workspace>`.
- **Lanes**: `/` groups cards into regions such as `Needs you`, `Working` and `Quiet`, leaving empty ones out. Factory runs use `Triage`, `Building`, `Gate` and `Waiting for merge` (unreachable here).
- **Shipping**: `/shipping` groups cards by how far their work has got, such as `No changes yet`.
- **Timeline**: `/timeline` shows a row per session with a bar per turn, over radiogroup `Window` (`15m`, `1h`, `4h`, `12h`).
- **Cards or List**: group `Show workspaces as`, buttons `Cards` and `List`, kept in this browser.
- **Peek**: clicking a terminal row opens complementary `Peek at <session> in <workspace>` with the live terminal.
- **Card menu**: right-click a card for `Changes in`, `New session in`, `New shell in` and `Archive <workspace>`, with `…` when something is still running.
- **Tidy**: region `Quiet` has buttons `Archive N empty` and `Clear N ended` while there is work for them.
- **Machine filter**: `/?machine=<id>` shows one machine, with a chip naming it and button `Show every machine`.
- **Sessions list**: region `Sessions` lists every terminal, with combobox `Group by` and button `Dock beside the page` / `Undock`. Grouped by `Status`, ended terminals get a `Clear N` button on `Ended`.
- **Jump palette**: dialog `Jump to` finds sessions, shells and actions.
- **Fleet alerts**: region `Fleet alerts` under `Needs you`, and a grey dot on the `Board` link (named `Board , N fleet alert`).
- **Notification choices**: switches `Cards in the page`, `Desktop alerts` and `Catch-up when you come back` at `/settings/notifications`.
- **Toasts and catch-up**: cards in section `News from your sessions`, and the `While you were away` card.

## How to get to it (user POV)

- Link `Foundry`, or link `Board` in navigation `Foundry` (the top bar). On a phone, `Board` is in the bottom bar.
- Navigation `View` above the cards: links `Lanes` (`/`), `Shipping` (`/shipping`) and `Timeline` (`/timeline`).
- Button `Sessions` in the top bar, or `⌘B` anywhere, or `Ctrl B` outside a terminal.
- Button `Jump to` in the top bar, button `Jump to a session or shell` beside the task line, or `⌘K` anywhere, or `Ctrl K` outside a terminal.
- Peek: click a terminal row. `⌘`-click opens the terminal instead.
- Notification choices: Settings, then `Notifications`.

## Driving it

Preconditions:

- The app from the README's `Run the app`, with no `fm-board-*` workspace.
- One session started from dialog `New task` with task `fm-board-create` and project `demo` (see [new-task](new-task.md)). Then click link `Board` in navigation `Foundry` and wait for its row to read `Ready`.

- **Cards.** The board's card has title link `fm-board-create`, text `demo · fm-board-create`, a row link `opus Ready <1m` (with a second terminal in the workspace it reads `opus fm-board-create Ready <time>`), and button `Archive fm-board-create`. The line above reads `1 session · 0 shells · 1 workspace · 1 machine`.
- **Lanes.** The card sits in region `Quiet`. Region `Needs you` shows only because of the environment's fleet alert (see Gotchas).
- **Shipping.** Click link `Shipping` in navigation `View`. The URL is `/shipping`, the text `No workspace has changed anything yet.` shows, and the card sits in region `No changes yet`.
- **Timeline.** Click link `Timeline`. The URL is `/timeline`, radio `1h` is checked in radiogroup `Window`, the text `In the last hour: 1 turn · <1s of agent work · 0 tool calls` shows, and group `opus · fm-board-create` has a turn button starting `“fm-board-create”, no tools, took <1s`. Click link `Lanes`.
- **Cards or List.** Click button `List` in group `Show workspaces as`. It is pressed and the workspace shows as one line. Click button `Cards`.
- **Peek.** Click the card's row link `opus … Ready …`. The URL stays `/`, complementary `Peek at opus in fm-board-create` opens with link `Open terminal` and button `Close peek`, and its terminal shows `PROMPT="fm-board-create"`. Click `Close peek` and the panel goes.
- **Card menu.** Right-click the card's text `demo · fm-board-create`. A menu shows menuitems `Changes in fm-board-create`, `New session in fm-board-create`, `New shell in fm-board-create` and `Archive fm-board-create…`. Choose `New shell in fm-board-create`. The browser opens the shell at `/terminals/<id>`. The menu shows `Archive fm-board-create…` because the session is running. Back on the board, the line reads `1 session · 1 shell · 1 workspace · 1 machine`.
- **Sessions list.** Click button `Sessions` in the top bar. Region `Sessions` has heading `Sessions`, combobox `Group by`, button `Dock beside the page`, and group `Ready` with links `fm-board-create / opus: Ready` and `fm-board-create / shell: Open`. Select `Project` in `Group by`; group `demo` replaces `Ready`. Click `Dock beside the page`; it becomes button `Undock`.
- **Jump palette.** Click button `Jump to` in the top bar and type `fm-board`. Options include `fm-board-create / opus …`, `fm-board-create / shell Open`, `New shell in fm-board-create` and `New task “fm-board”`. Replace the text with `zzzz`; the text `Nothing matches` shows. Press `Escape`.
- **Notification choices.** Open `/settings/notifications`. Switch `Cards in the page` is checked, `Desktop alerts` is not, and `Catch-up when you come back` is checked. Click `Catch-up when you come back` and reload; it stays unchecked. Click it again to restore it.
- **Machine filter.** Open `/?machine=<id>` with the id from `/api/machines`. A chip `fm-machine` and button `Show every machine` show; click it and the query goes.
- **Persistence.** On the board, click button `List`, then reload. Button `List` is still pressed, the Sessions list is still open with button `Undock`, and group `demo` still shows.
- **Tidy.** Click button `Cards`, select `Status` in `Group by` and click `Undock`; the list stays open over the page, so click button `Sessions` in the top bar to close it. Click the shell's row link, then `Open terminal` in its peek, open button `More`, choose `End shell…` and click `End` in dialog `End shell?`; the shell's tab goes and the session's tab is selected. Open button `More` again, choose `End fm-board-create…` and click `End` in dialog `End fm-board-create?`. Back on the board the line reads `0 sessions · 0 shells · 1 workspace · 1 machine`, the Sessions list reads `No sessions or shells yet.`, and region `Quiet` has button `Archive 1 empty`. The card menu's last item is now `Archive fm-board-create` with no `…`.
- **Cleanup.** Click button `Archive fm-board-create` on the card. It archives at once, with no dialog, because nothing is running. With no workspace left, `/` shows the first-run heading `What should Claude work on?`.

## Gotchas

- Cards are `article` elements with no accessible name. Find a card by its title link or its `project · branch` text.
- The fresh app shows one fleet alert, `The gateway cannot be checked: the secret gateway-management is not set`, so region `Needs you` and `Fleet alerts` always show here, and the `Board` link reads `Board , 1 fleet alert`. Match it with a pattern such as `/^Board/`.
- The alert has its own link `Settings`. Scope the top bar's `Settings` link to role `banner`.
- Toasts are not driven here. Sessions started from the board (`Start 2` in a split task) reached `Ready` with no toast in section `News from your sessions`. The `While you were away` card needs two minutes away from the page.
- `Desktop alerts` needs browser permission, so it is not driven.
- The jump palette's `Views` row shows only before you type. With nothing typed the first option is the first session, not `New task`.
- `/shipping` and `/timeline` show a link `1 alert` at the top of the page while the fleet alert is up.
- `⌘K` and `⌘B` still work while focus is in a terminal. `Ctrl K` and `Ctrl B` go to the terminal there, so use `⌘` or the buttons.
- With one machine, cards and lists never show a machine name.
- `PR #N` badges, pull request lines and factory cards need GitHub or the factory, so none show here.
- `End` removes a terminal from the board and the Sessions list at once. Only a shell that exits by itself (`exit`) stays as ended, so `Clear N ended` and `Clear N` need one of those. This run did not drive them from the board; [terminal](terminal.md) drives `Clear`.
