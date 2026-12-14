# Flow

The home page at `/`: the slots strip, the New task box and five columns of cards: `Need you`, `Up next`, `Building`, `Gate` and `Ready for merge`. Each card is one workspace, one factory run or one alert. Clicking a card opens a peek beside the board, and the keys Space, Enter, J, K and Esc work the board without the mouse. The jump palette finds every session and shell, and archives a workspace that no card shows.

Source: web/src/flow/FlowPage.tsx, web/src/flow/FlowTopBar.tsx, web/src/flow/SlotsStrip.tsx, web/src/flow/FlowColumn.tsx, web/src/flow/FlowCard.tsx, web/src/flow/NeedYou.tsx, web/src/flow/CardMenu.tsx, web/src/flow/FlowPeek.tsx, web/src/flow/place.ts, web/src/flow/attention.ts, web/src/flow/useFlowBoard.ts, web/src/Composer.tsx, web/src/Launchpad.tsx, web/src/JumpPalette.tsx, web/src/jump.ts, web/src/Archive.tsx, web/src/Toasts.tsx, web/src/Away.tsx, web/src/absence.ts

## Sub-features

- **Top bar**: navigation `Foundry` holds links `Foundry` and `Flow` (both to `/`), `Machines` and `Settings`, then button `Jump to` (`Jump to anything ⌘K`) and button `New task`. Link `Flow` is named `Flow, <n> needs you` / `Flow, <n> need you` while something needs you, or `Flow, could not read what needs you`. A visible badge with the count shows only off `/`.
- **Slots strip**: region `Slots` reads `SLOTS <taken>/<max>` and has list `Machines`, one listitem per machine named for it. The item shows the machine's short name and a bar per slot, or `paused` when the machine has no held login or a session limit of 0. A qualifier follows when it applies: `<n> start as slots free`, `<n> held back`, `<n> wait on other issues`, `claims paused`, or the model pool when it is spent.
- **New task box**: textbox `New task` (placeholder `Give Claude a new task…`). Typing opens the task fields (radiogroup `Project`, textbox `Base`, combobox `Model`, textbox `Workspace name`, button `Start`). See [new-task](new-task.md).
- **Launchpad**: with no workspace, run or ready issue, heading `What should Claude work on?` shows in place of the columns, with a task box of its own (textbox `What should Claude work on?`).
- **Columns**: regions `Need you`, `Up next`, `Building`, `Gate` and `Ready for merge`. Each has a heading in capitals (`NEED YOU`, `UP NEXT` and so on) and its count. `Gate` adds `gates <n> of <max>`.
- **Cards**: article named for the workspace (or the run's title, or the alert's title). A workspace card has its project chip (`DE` for `demo`), heading, list with one row per terminal (`claude opus Idle 3m`, `shell Open`) and link `Open` to its lead terminal. A session row reads `Starting`, `Working`, `Waiting for you`, `Failed`, `Stuck`, `Idle`, `Ended` or `Unreachable`. A shell row reads `Open`, `Ended` or `Unreachable`. A factory run's card adds its issue, `PR #<n>`, a `dead` mark when its session has gone, a status line and progressbar `<n> of a typical <m> minutes`.
- **Need you**: the column holds what waits on you: a session that is idle, waiting, stuck or failed, a held-up run, and fleet alerts. A workspace whose pull request merged with nothing unpushed is not listed while its sessions are idle, ended or unreachable. An alert card names its machine, project or fleet, its title and detail, and a link to where it is fixed (`Open Settings`, `Open Machines`) or button `Dismiss` / `Retry` / `Changes` / `Close terminal`, as its kind allows.
- **More rows**: `Up next` shows 5 cards and `Building` 6. Beyond that a dashed button reads `<n> more ready · <m> blocked` or `<n> more building`.
- **Card menu**: right-click a card for menuitems `Changes in <workspace>`, `New session in <workspace>`, `New shell in <workspace>` and `Archive <workspace>…`, plus `Stop` on a live factory run at its building step, which asks in dialog `Stop this run`.
- **Peek**: click a card. Complementary `Peek at <title>` opens beside the board with button `Close peek` (`esc`), heading `Workspace`, `<n> sessions · <machine> · <branch>`, list `Terminals` (each row expands to textbox `Terminal input` and link `Attach`), `Changes` (`+<a> −<r> · <n> files`) and link `Open workspace`. A run's peek adds ordered list `Stages` (`Claimed`, `Built`, `Gate`, `Merge`). Its foot reads `space peek · ↵ open · J/K next card`.
- **Keys**: Space opens or closes the peek on the selected card, Enter opens its lead terminal, J and K select the next and previous card (and move an open peek with them), Esc closes the peek. Keys do nothing while you type in a field, while a dialog is open, or with ⌘, Ctrl or Alt held. ⌘-click or Ctrl-click on a card opens its lead terminal.
- **Jump palette**: dialog `Jump to` lists every session and shell as `<workspace> / <name> … <state>`, the views `Flow`, `Machines` and `Settings`, and actions such as `New task`, `New shell in <workspace>` and `Settings: <category>`. Tab (or a row's button `Actions for <workspace> / <name>`) lists what can be done with the row, ending with `Archive <workspace>…`. A number that matches nothing (`4242`, `#4242`) offers no `New task “…”` row and reads `No issue or pull request #4242 is on the Flow board.`; a number that matches a row, such as one in a workspace's name, keeps `New task “<n>”` (see [new-task](new-task.md)).
- **Toasts**: section `News from your sessions` holds a card per session that moved, an article named `<title>: <body>` with button `Dismiss` (`Esc`). It shows on every page, not only on `/`, and leaves out the terminals on screen. Switch `Cards in the page` turns it off (see [settings-browser](settings-browser.md)).
- **While you were away**: complementary `While you were away`, shown when you come back after two minutes or more away from the page. It reads how long you were gone and `<n> sessions · <n> turns · <n> tool calls · <n> need you`, lists a button `Open <session> in <workspace>: <state>` per session that moved, and has button `Dismiss` (`Esc`). Switch `Catch-up when you come back` turns it off.
- **Notification choices**: switches `Cards in the page`, `Desktop alerts` and `Catch-up when you come back` at `/settings/notifications` decide which of the above show. They are driven in [settings-browser](settings-browser.md).
- **Read errors**: `Could not read the factory` in `Up next` and `Could not read what needs you` in `Need you` when the daemon does not answer.

## How to get to it (user POV)

- Link `Foundry` or link `Flow` in navigation `Foundry` (the top bar), or URL `/`.
- Link `Open the Flow board` on a machine's card at `/machines`.
- Button `Jump to` in the top bar, or `⌘K`; its `Views` row has button `Flow`.
- Peek: click a card. Ctrl-click or ⌘-click opens the lead terminal instead.

## Driving it

Preconditions:

- The app from the README's `Run the app`, with no `fm-flow-*` workspace. `/` shows the launchpad.

- **Top bar.** Open `/`. Navigation `Foundry` has link `Foundry`, link `Flow, 1 needs you` (the fleet alert) with `aria-current` `page` and no visible badge, links `Machines` and `Settings`, button `Jump to` and button `New task`.
- **Slots strip.** Region `Slots` reads `SLOTS 0/3`, and its list `Machines` has listitem `fm-machine` reading `fm paused` (the machine holds no Claude login).
- **Launchpad.** Textbox `New task` shows with placeholder `Give Claude a new task…`, then heading `What should Claude work on?` and textbox `What should Claude work on?`. No column shows.
- **New task box.** Click textbox `New task` and type `fm-flow-create`. Radiogroup `Project` (radio `demo` checked), textbox `Base`, combobox `Model` (`opus`), textbox `Workspace name` and button `Start` appear under it. Click that `Start`, the first in `main`. The URL becomes `/terminals/<id>`.
- **Columns.** Open `/`. Regions `Need you` (`NEED YOU`, `2`), `Up next` (`0`), `Building` (`0`), `Gate` (`0`, `gates 0 of 2`) and `Ready for merge` (`0`) show. Link `Flow` now reads `Flow, 2 need you`.
- **Cards.** In `Need you`, article `fm-flow-create` has chip `DE`, heading `fm-flow-create`, one row `claude opus Idle 0m` and link `Open` to `/terminals/<id>`. Article `The gateway cannot be checked` reads `fm machine`, `the secret gateway-management is not set` and has link `Open Settings` to `/settings/machines/<id>`.
- **Card menu.** Right-click the card's heading. Menu lists `Changes in fm-flow-create`, `New session in fm-flow-create`, `New shell in fm-flow-create` and `Archive fm-flow-create…`. Press `Escape`; it closes.
- **Peek.** Click the card's heading. The URL stays `/`. Complementary `Peek at fm-flow-create` shows button `Close peek`, heading `Workspace`, `1 sessions · fm-machine · fm-flow-create`, list `Terminals` with button `claude opus Idle 0m` (expanded, with textbox `Terminal input` and link `Attach`), `Changes` `+0 −0 · 0 files`, link `Open workspace` and `space peek · ↵ open · J/K next card`.
- **Esc and Space.** Press `Escape`: the peek closes. Press `Space`: it opens again on the same card. Press `Space`: it closes. Open it again and click `Close peek`: it closes.
- **Enter.** With the card selected and no peek, press `Enter`. The URL is the card's terminal, `/terminals/<id>`.
- **Ctrl-click.** Open `/` and Ctrl-click heading `fm-flow-create`. No peek opens; the URL is the same `/terminals/<id>`.
- **Flow badge.** Open `/machines`. Link `Flow, 2 need you` shows the badge `2`, and article `fm-machine` reads `1 workspace · 1 session` beside link `Open the Flow board`. Click it. The URL is `/`.
- **J and K.** Click button `New task` in the top bar, fill textbox `What should Claude work on?` in dialog `New task` with `fm-flow-second`, and click `Start`. Open `/`: `Need you` reads `3` with both cards. Click heading `fm-flow-create`, then press `J`: the peek is `Peek at fm-flow-second`. Press `K`: it is `Peek at fm-flow-create` again. Press `Escape`.
- **Keys in a field.** Click textbox `New task` and type `j` and a space. The box holds `j ` and no peek opens. Empty it.
- **Jump palette.** Click button `Jump to`. Dialog `Jump to` has navigation `Views` (buttons `Flow`, `Machines`, `Settings`) and listbox `Sessions, shells, views and actions` with options `fm-flow-create / opus fm-flow-create Ready` and `fm-flow-second / opus fm-flow-second Ready`, `New task`, `Settings: Factory` and the rest. Type `fm-flow`: `Views` goes, and options `New shell in fm-flow-create`, `New shell in fm-flow-second` and `New task “fm-flow”` join the two sessions. Type `4242`: the listbox is empty and reads `No issue or pull request #4242 is on the Flow board.`
- **Archive from the palette.** Replace the text with `fm-flow-second` and press `Tab`. Listbox `Actions for fm-flow-second / opus` lists `Open`, `Steps`, `Rename`, `Changes in fm-flow-second`, `New session in fm-flow-second`, `New shell in fm-flow-second`, `End fm-flow-second…` and `Archive fm-flow-second…`. Type `arch`: only `Archive fm-flow-second…` remains. Press `Enter`. Dialog `Archive fm-flow-second?` lists `opus fm-flow-second Ready` under `Stops`. Click `Archive`. The card goes and `Need you` reads `2`.
- **Open from the palette.** Click button `Jump to`, type `fm-flow-create` and press `Enter`. The URL is the session's `/terminals/<id>`.
- **Shell row.** Open `/`, right-click heading `fm-flow-create` and choose `New shell in fm-flow-create`. The browser opens the shell at `/terminals/<id>`. Click link `Flow` in the top bar. The card now has rows `claude opus Idle <n>m` and `shell Open`, and link `Open` still goes to the session's terminal.
- **Persistence.** Reload `/`. Card `fm-flow-create` is still in `Need you` with both rows, and `fm-flow-second` is still gone.
- **Cleanup.** Right-click heading `fm-flow-create` and choose `Archive fm-flow-create…`. Dialog `Archive fm-flow-create?` lists `opus fm-flow-create Ready` and `shell Open` under `Stops`. Click `Archive`. `/` shows the launchpad again and link `Flow` reads `Flow, 1 needs you`.

## Gotchas

- Not drivable here: factory runs, so `Up next`, `Building`, `Gate` and `Ready for merge` stay at `0`, and run cards, their `PR #<n>`, `dead` mark, status line and progressbar, the peek's `Stages`, `Stop` and dialog `Stop this run`, the `More` rows, `Could not read the factory` and the jump palette's section `Issues and pull requests`, which finds a card by its issue or pull request number, were not seen. They need a GitHub project with its factory on (see [settings-factory](settings-factory.md)). A held machine (a held login, bars in the slots strip) needs a Claude login, and the `vims` group in the slots strip needs Vims.
- `fm-machine` always reads `paused` in the slots strip: the stack's machine holds no Claude login, even though sessions still start on it.
- The fresh app has one fleet alert, so `Need you` holds card `The gateway cannot be checked` and link `Flow` reads `Flow, 1 needs you`. Match the link as `/^Flow/`. An idle session also counts, so each new task adds one to the name.
- The columns do not show while the launchpad does, even with the alert up.
- Cards have no `Archive <workspace>` button. Archive from the card menu or the jump palette.
- The fleet alert card has link `Open Settings`; scope the top bar's `Settings` link to role `banner`. Two controls are named `New task`: the top bar's button and the board's textbox.
- J and K also stop on the alert card, which has no peek, so an open peek closes there.
- The peek's machine line reads `1 sessions` for one session.
- Toasts, the `While you were away` card and desktop alerts were not driven here. The fake agent's sessions reached `Ready` and `Idle` without a toast being seen, the catch-up card needs two minutes away from the page, and desktop alerts need the browser's permission. Their lines above come from `web/src/Toasts.tsx` and `web/src/Away.tsx`, not from a drive.
- The palette matches what you type against each row as a whole, so `fm-flow-create / opus` matches nothing and offers only `New task “…”`. Type the workspace name.
- The palette's `Views` row shows only before you type.
- While the launchpad shows, `main` has two task boxes and two buttons `Start`: the New task box's and the launchpad's, which stays disabled until its own textbox has text.
- Archive keeps the branch, so a second run on the same data names the new workspace `fm-flow-create 2` (branch `fm-flow-create-2`). The card's heading still reads `fm-flow-create`, but its menu reads `Archive fm-flow-create 2…`. Match menuitems as `/^Archive fm-flow-create/`, or start from a fresh `launch.sh`.
