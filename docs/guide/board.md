# The board and the Sessions list

The board is the home of Foundry once any workspace exists. It shows every workspace as a card, with what each session is doing and how far its work has got. The **Sessions** list lists every terminal, and can stay beside the page when you open one.

![The board in Lanes: the task line, the counts, two cards under Needs you with the Fleet alerts group beneath them, and two workspace cards under Working](images/board-attention.png)

To get back to the board from anywhere, click **Foundry** or **Board** in the bar across the top of every page. On a phone, **Board** is in the bar at the bottom.

## Project faces

Every project has a face: two letters from its name on a small coloured tile, such as **ST** for storefront and **BA** for billing-api. Its workspaces carry it wherever they show: on a board card and a list line, and beside the workspace name in a terminal's bar. The task box shows it on each project button. So in a long list you can tell which project a workspace belongs to without reading it. Point at a face to see the project's name.

The colours keep clear of the state colours, so a face never reads as a state. Each project keeps its colour when another is added, and every machine shows the same one. With more than six projects, colours repeat, and the letters tell them apart.

## Reading a card

Each workspace is one card. The coloured bar on its left edge takes the colour of its most urgent terminal.

- **Title.** The workspace name. Click it to peek at its most urgent terminal (see [Peek at a session](#peek-at-a-session)). Below it, the project and the branch, led by the project's face. A workspace that sits on a commit, with no branch, shows the first 7 characters of that commit instead, such as `demo · fedcba9`.
- **A factory run's card** is headed by its project instead, led by the project's face, since the workspace's name only repeats the issue. Below it are the issue as a violet **#N**, which opens the issue on GitHub, **PR #N** once its pull request is open (see **Pull request** below), which opens the pull request, and the machine it runs on. Where the run stands is the name of its lane, so the card does not repeat it. A screen reader still names the card by its workspace, so a run's gate card and its build card stay apart.
- **Pull request.** A card shows **PR #N** when its workspace's branch has an open pull request, draft or not, on any machine of the fleet. It sits beside the title, or beside the **#N** badge on a factory run's card, and opens the pull request on GitHub. A merged or closed pull request shows nothing there. A factory run whose status names its pull request takes the link from there. Every other card asks the machine that owns its workspace, which asks GitHub. It asks when the card comes on screen and when one of the workspace's terminals changes state, and never for a card off screen. The Shipping lens is the exception: to sort the workspaces of this machine, it asks for each of them, on screen or not, and again every minute while its pull request's checks run. A card of another machine's workspace never asks on a timer. A card of this machine shares the read with the line at its foot (see [Where the work has got to](#where-the-work-has-got-to)), so its link also follows that line's own reads, such as one every minute while the pull request's checks run. A workspace that machine says it does not have is not asked again, and nor is one being archived.
- **Machine name.** Shown at the right of the title when the fleet has more than one machine.
- **Terminals.** One row per session or shell, most urgent first. A row has its state glyph, its name, its state label and, for a session, how long it has held that state, such as `14m` or `2h 5m`. That time takes the state's colour once a session has needed you for half an hour. A session shows no time when its machine's Foundry is older than this one, when it is a Vims session, when it started before its machine was updated and has not changed state since, while its machine is unreachable (except an ended session you can resume, which keeps its state and its time while its machine is offline), and when its row shows its factory run's step instead of its own state. For a session on this machine, the row also has the title it took from its first prompt, and underneath what it is doing right now, such as "Edit src/auth/redirect.ts" or the question it asked you. Click a row to peek at that terminal; `⌘`-click it (`Ctrl`-click on Windows and Linux) to open it. A card shows four rows, then "+N more". A workspace with none left names its newest ended session instead, such as "opus Failed 11h 4m", so a build whose session died reads as dead; with none ever, it says "No terminals". Either way it offers **New session** and **New shell** beside it, for a workspace on this machine or on any online machine.
- **Right-click.** Right-click a card anywhere but its rows (press and hold on a touch screen) for its workspace's menu: **Changes**, **New session**, **New shell**, **Clear ended** when it has ended terminals, and **Archive**. While the workspace is archiving, the menu leaves out the new terminals and **Archive**. A row keeps its own terminal menu, also on a press and hold. New sessions and shells are offered for a workspace on this machine or on any online machine; the daemon starts them on the machine that owns the workspace.
- **What Claude said.** When a session on this machine is **Ready** or **Ended**, what Claude said at the end of its last turn shows under its row, three lines at a time. Click it to read it all.
- **Reply.** For a **Ready** session, reading it all also opens a reply box. Type and press `Enter` to answer without leaving the board. The reply goes into the session's terminal as if you typed it there. Since what Claude said shows only for sessions on this machine, so does the box.
- **Next step.** The first **Ready** session of a workspace on this machine also gets buttons under its row, such as **Commit 1 file**, **Push 1 commit**, **Open a PR**, **Fix failing checks** or **Address the review**. Press one and Foundry types that instruction to Claude for you. [Next steps for an idle session](sessions.md#next-steps-for-an-idle-session) lists them all.
- **Archive.** The small box button at the top right of a card. With a mouse it shows when you point at the card. See [End, clear and archive](sessions.md#end-clear-and-archive).

### Peek at a session

Clicking a session or shell on a card, or a card's title, opens a panel over the right side of the board instead of leaving it. It shows the terminal itself, live, under its state and workspace. It works for a terminal on any machine. Click into the screen to type in it. While the panel is open the terminal takes the panel's width, as it does on any screen that shows it. On a wide screen the board makes room beside the panel: click another session to peek at that one instead, or the same session again to close the panel. The expand icon opens the full terminal. `Esc`, the **✕** button, or a click anywhere outside the panel closes it. `Esc` closes it even after you have clicked into the screen, so it never interrupts the session; to interrupt one, open the full terminal with the expand icon beside **✕**. The keyboard moves to the expand icon as the panel opens, and back to the session you opened it from as it closes. On a phone it covers the board, and the board behind it takes no keyboard until it closes.

![The board with a peek open: the live terminal of a working session on the right, and the cards narrowed to the left](images/board-peek.png)

### What a workspace changed

A card does not list what its workspace changed. To see it, right-click the card and choose **Changes**, or open the workspace's [changes](sessions.md#changes) from one of its terminals. In the list, each workspace's line still shows its lines added and removed (see [Cards or a list](#cards-or-a-list)).

A card of a workspace on this machine still reads its changes while one of its sessions is idle, for that session's next-step buttons. A card whose agents all work or wait on you reads none. It reads them only while the card is on screen: when a session goes idle or the card comes on screen, whenever one of the workspace's terminals changes state, and every 30 seconds while another agent in it is working. A card for another machine's workspace reads none of its changes, only its pull request (see **Pull request** above). The Shipping lens reads the changes of every workspace on this machine to sort them, whether its card is on screen or not, again every 30 seconds while an agent in it is working. Nothing on the board reads them while the workspace is being archived, and its card says "Archiving…" at its foot instead. When the daemon answers that it does not have the workspace, its changes are not read again when its terminals change state, nor every 30 seconds.

### Where the work has got to

On cards of this machine, a line at the foot of the card says how far the branch has travelled. It reads, for example, **Not pushed** with "1 commit only here", **Pushed** with "No PR yet" (or "GitHub not reachable" when the machine cannot ask GitHub), or the pull request number with its checks and review, such as "Checks pass" and "Approved". The pull request number links to GitHub. When the pull request is merged and no commit came after it, the line offers **Archive**. Foundry also [archives such a workspace by itself](sessions.md#what-foundry-tidies-by-itself) once it has been quiet for an hour.

## Group the board

Two of the board's links sort the cards, and each has an address of its own, so a reload or a shared link keeps the grouping. See [Counts and views](#counts-and-views).

**Lanes** (`/`) is the default. It sorts by what each workspace needs, and leaves out empty groups. A live factory run's workspace goes by its run's step. Every other workspace goes by its sessions.

- **Needs you.** A session asked something, is stuck or failed.
- **Working.** An agent is working or starting.
- **Triage.** The factory claimed the issue and is setting up its workspace.
- **Building.** An agent builds the issue, or fixes what the gate or a review sent back.
- **Gate.** The session opened a draft pull request, and the factory is gating it or waiting on its required checks. The gate's own workspace, named `fac/<issue>-<attempt>-g<k>`, sits here beside the build's, and its shell is named **gate**, not **shell**. A failed gate sends the run back to **Building**, in the same session.
- **Waiting for merge.** The factory's work is done, and merging or closing the pull request ends the run. The gate and the required checks passed, and the factory took the pull request out of draft and archived the build workspace. The card comes from the run: **Merge on GitHub**, its title and **PR #N** open the pull request, and the **#N** badge opens the issue. It also shows the project, the minutes the run took and, when the fleet has more than one machine, the machine it built on. The run holds no slot or session here, and nothing stops a review, a merge or a push to the branch. An instructor's comment on the pull request or the issue starts a feedback round, which puts the pull request back in draft and the run back in **Building**, then **Gate**. The card leaves when the pull request merges or the issue closes.
- **Quiet.** Nothing is happening.

A run on Vims has a card of its own in its step's lane, since no session of the fleet carries it. It is headed by the run's title, which opens the pull request once there is one, with the issue as **#N**. Below it are the project, **PR #N**, the minutes the run has taken and, when the fleet has more than one machine, the machine that placed it. A line then names **Vims**, the Vims workspace and its power, such as `running`. It adds "Waits on …" with what the run waits for, such as the quota, or "Waits on Vims, which is not answering" when the workspace cannot be read. The command that opens the workspace, `vims shell <name>`, has a **Copy** button. While the workspace is not `running`, a note says the command works only while it runs. In **Gate**, and in **Building** once a gate has failed, the card shows the gate's last 20 lines of output under **Gate output**, with the exit code of a failed gate, and in **Gate** it reads them again every 10 seconds. [Runs on Vims](factory.md#runs-on-vims) says how a project builds there.

A factory run's card follows its run, not its sessions. While the run is live, the factory tends its sessions, so the card stays in its step's lane even when one of them waits or fails, and a session with ten minutes of no output reads **Quiet 10+ min** instead of **Stuck**. When the run itself is stuck or needs answers on its issue, it is held up: the Factory view lists it under **Held up**, and its card leaves the Lanes lens (Shipping still shows it) unless one of its terminals waits, is stuck or failed. Only then is the card under **Needs you**, and the tab's count and the amber strip count that terminal, not the run. While the run is held up, a stuck session in it reads **Stuck** again, and its ended terminals, its **Ready** sessions and its open shells read **Stuck** or **Needs info** with the reason the factory gave, cut to fit; hover the label to see all of it. In a live run an ended terminal, a **Ready** session and an open shell read the run's step instead, such as **Building**, **Gate** or **Waiting for merge**. See [Session states](sessions.md#session-states).

Inside a group, the most urgent card comes first. On the Lanes lens the **Needs you** section is the queue. On every other page the amber strip at the top opens the first session that needs you, and from there leads to the rest; **⌘J** (**Ctrl J**) does the same anywhere. See [Go through what needs you](sessions.md#go-through-what-needs-you).

**Shipping** (`/shipping`) sorts by how far each workspace's work has gone on its way to the main branch.

![The board grouped by shipping, with a count line and workspaces in Only here and Pushed](images/board-shipping.png)

- **Only here.** Edits or commits GitHub does not have yet.
- **Pushed.** The branch is on GitHub with no open pull request.
- **In review.** A pull request is open.
- **Merged.** Its pull request merged.
- **No changes yet.** No edits or commits since the workspace left its base branch.
- **Not read from here.** Another machine's workspace, or one whose changes could not be read.

Above the cards, a line counts each stage and sums the work, for example "2 only here › 1 pushed › 0 in review › 0 merged · +89 −0 · 2 commits". While Foundry is still reading the workspaces it says "Reading where each workspace's work stands…".

## Cards or a list

**Cards** and **List**, at the right above the cards, switch how each workspace is drawn. The choice is kept in this browser.

A card shows everything above. The list puts each workspace on one line, so a fleet of dozens fits on a screen, in the same groups and order:

- **Glyphs.** One per terminal, in the same order as a card's rows. Click one to peek at that terminal, `⌘`-click it to open it, or right-click it for its menu. With more than three terminals, the line shows two and "+N".
- **Name.** Click it to peek at the most urgent terminal. Beside it, **PR #N** while its branch has an open pull request, read as a card's is. Below it, the project and the branch. A factory run's line is named by its project, with its **#N**, **PR #N** and machine below it, as its card is.
- **What it is doing.** The most urgent terminal's state, then the question it asks you, the tool it runs, or the first line of what Claude said last. Point at that line to read all of it.
- **Changes.** Lines added and removed and how many files are uncommitted, or "No changes". Click it to open the changes sheet. The line reads them while it is on screen, whatever its sessions are doing: when it comes on screen, whenever one of the workspace's terminals changes state, and every 30 seconds while an agent in it is working. A line for another machine's workspace has no changes, and says "Archiving…" there while that workspace is being archived. A failed read says "Not read".

On a phone the line takes two rows: the name on the first, and what it is doing and its changes on the second.

To reply to Claude, use a next-step button or see the pull request line, switch back to **Cards**.

## Counts and views

Under the task line, a line counts what the fleet holds, such as "5 sessions · 0 shells · 5 workspaces · 1 machine". When a machine is offline, it adds "1 offline". The line is hidden on a narrow screen.

At its right, three links choose how the board is read. Each has an address of its own, so a reload or a shared link lands on it.

- **Lanes** (`/`). The cards described above, sorted by what each needs.
- **Shipping** (`/shipping`). The same cards, sorted by how far their work has gone. See [Group the board](#group-the-board).
- **Timeline** (`/timeline`). Every session's turns on one clock.

The task line stays where it is while the lens changes, so a task half written survives a switch.

A bar across the top of every page, a terminal and Settings included, holds the places. From the left:

- **Foundry** goes to the board.
- **Board**, **Factory** and **Machines**. The link of the page you are on is marked, and **Board** is marked on all three lenses. **Board** carries an amber count of the terminals that need you, the same number the strip at the top of the page uses. **Factory** carries a count of the runs held up. **Machines** carries a red dot while a machine is offline. See [The factory](factory.md) and [Machines](machines.md). **Machines** is a page of its own at `/machines`, with no task line.
- **Sessions**, **Jump to** and **New task**. **Sessions** shows its key and opens [the Sessions list](#the-sessions-list).
- **Settings**, the three sliders. A blue dot on it says a release is waiting, and then it goes to Settings → Machines, where [the checklist](settings.md) installs it.

On a narrow screen the top bar keeps only the mark, **Jump to**, **New task** and **Settings**.

## Timeline

The timeline answers "what has each agent been doing". Each session in the fleet that took a turn in the window gets a row, whichever machine it runs on, and each turn is a bar from its prompt to its end.

![The timeline: a row per session with a bar for each turn and tick marks along the clock](images/board-timeline.png)

- A bar that is still going runs up to the **now** edge, in its session's colour. A finished turn is paler.
- A tick on a bar is a tool Claude ran. An amber dot is a question it asked.
- From a question to the step after it, the bar has amber stripes: the turn was waiting on you, not working. While a session still waits, its stripes run to the **now** edge and its row says for how long, for example "Needs you for 12m".
- Point at a bar to see what the turn was and did, and how long it waited on you. Click it to open the terminal with its steps column.
- The line above the rows sums the window: turns, agent time, time waiting on you, tool calls and questions. Time waiting on you is not counted as agent time.
- **Time waited**, the first row, lays every session's waits on top of each other. It is taller where more sessions waited at once, so you can see when you held the fleet up. While any session waits, click its name to open the one that has waited longest. The row only shows when something waited on you in the window.
- **15m**, **1h**, **4h** and **12h** pick the window. The choice is kept in this browser.
- Sessions with no turn in the window are counted below, for example "1 more session took no turns in the last hour".

The timeline keeps turns from when each machine's daemon started.

## The Sessions list

The board is the directory of workspaces. The **Sessions** list is the one list of terminals: every session and shell of the fleet, grouped by state unless you choose otherwise.

Press **Sessions** in the top bar, or `Cmd+B` (`Ctrl+B` on Windows and Linux, outside a terminal), to open it, and again to close it. The button shows the key.

![The Sessions list floating over the board at the left: Needs you, Working and Ready groups, a row for each terminal with its project, workspace, state and what it is doing, and the Group by menu at the top](images/board-sessions.png)

By default rows are grouped by state: **Needs you**, **Working**, **Ready**, **Ended** and **Unreachable**, with empty groups left out. **Group by** also groups them by project or machine, or not at all; **Needs you** is always first, and the choice is kept in this browser. **Needs you** holds exactly what the board's Needs you lane holds. Each row shows its state, its project and its workspace. A factory run's row shows the issue as **#N** instead of the workspace, whose name only repeats the issue. The second line has the terminal's name with what it is doing or its title, and its machine when there is more than one, except under a machine's own heading. A row is a link to its terminal. Grouped by state, **Ended** has a **Clear N** button that clears the terminals in it, and it works while the group is collapsed.

A group's header collapses or expands it, except **Needs you**, which always shows its rows; a collapsed group shows only its header and count. This browser remembers which groups are collapsed for each grouping.

### Docked or floating

The list floats over the page at the left. Picking a session, opening a terminal from elsewhere, `Esc` or a click in the main pane closes it. **Dock beside the page** keeps it open as a column instead, and picking a session leaves it open; **Undock** floats it again. Whether it is docked is kept in this browser. A docked list is open when the page loads.

Opened by you, the list starts on the terminal you are in, or on its first row. It is one Tab stop, docked or not.

### Using the keyboard

- `Up` and `Down` move between rows.
- `Home` and `End` go to the first and last.
- `Enter` opens the terminal.

Right-click a row, or press and hold it on a touch screen, for the terminal's menu. The same menu is on a board card and in a tab. [The terminal's menu](sessions.md#the-terminals-menu) lists what it offers. Its **Rename** renames the session, not the workspace: it opens the terminal and edits the name in its tab ([Rename a session](sessions.md#rename-a-session)).

### A workspace's actions

A workspace's own actions are on its terminal's menu, on its tab strip and on its Board card.

- **Changes** opens the changes sheet. It is in the terminal's bar and on the menu, including a Board card's right-click menu.
- **New session** and **New shell** start another terminal in the workspace. They are behind the **+** in the tab strip, on the menu, and on the card of a workspace with no terminals.
- **Archive** is the box button on the Board card, and is on the menu too.

[End, clear and archive](sessions.md#end-clear-and-archive) says what clear and archive do.

### Tidy the fleet

The header of the Board's **Quiet** lane has two buttons for the whole fleet, or for the one machine when the board is filtered to it. The lane shows, with no cards, whenever either button has something to do.

- **Clear N ended** clears every terminal that ended, in any workspace. It does not ask first.
- **Archive N empty** archives every workspace with no terminals left, except one a live factory run still builds in (a held-up run's, stuck or needing answers on its issue, is swept once its build session has ended: its next attempt starts a new workspace from what is on `origin`, its pull request, its branch or the base, never from the old worktree), and, until the factory's status has arrived, any of a project whose factory is on. It does not ask first, and it never forces: a workspace with uncommitted or unpushed work is kept, and so is one a factory session still runs in, a held-up run's included, even with no terminals shown ([Archive a workspace](sessions.md#archive-a-workspace)). A line says how many were kept. Branches stay.

While the page shows the fleet this browser remembered, or the link to the daemon is lost, both buttons wait for the daemon's word.

## Jump to anything

The jump palette is how you reach any session or shell without going through the lists, and any view or action of the app. Press `Cmd+K` on a Mac, or `Ctrl+K` elsewhere. Inside a terminal the shell keeps `Ctrl+K` for itself, so use the **Jump to** button in the top bar there, or the one in the terminal's header on a phone. The search icon in the board's task line opens it too.

![The jump palette with the query "retry", one match, and a preview of that session on the right](images/board-jump.png)

Type a few words. A row matches when it holds every word, in any of its workspace name, session or shell name, first prompt, state, project, branch or machine. So `storefront working` finds working sessions in that project.

- `Up` and `Down` move through the list and `Enter` opens the picked terminal.
- `Shift+Enter`, or `Shift` and a click, opens it beside the terminal you already have open, in a split. See [Two terminals side by side](sessions.md#two-terminals-side-by-side).
- `Tab` lists what you can do with the picked terminal, as its right-click menu does. Type to narrow that list and press `Enter` to do the picked one. `Esc`, `Shift+Tab` or `Backspace` in an empty box goes back.
- On a wide screen, a preview beside the list shows what the highlighted session was asked, its last turn, what Claude said and what its workspace changed. For a session on another machine it says which machine keeps them.
- With nothing typed, the views sit in a row over the list: **Board**, **Shipping**, **Timeline**, **Machines**, **Factory** and **Settings**, the one you are on marked **Here**. Pick one to go there, from a terminal or a phone too.
- **Do** lists the app's actions, each with the key that does it from anywhere: **New task**, **Next that needs you** (with how many need you), **Changes in** the open terminal's workspace while a terminal is open, **Sessions**, which opens or closes the Sessions list, **Switch to light theme** or **Switch to dark theme**, and **Keyboard shortcuts**. After them, **Settings: Factory**, **Settings: Notifications** and the like open each page of Settings. They come after the sessions and shells.
- After the actions come **New shell in** each workspace. Pick one to open a shell there.
- Once you type, the views and actions that match come first, so `mach` then `Enter` opens the machines view and `keys` the list of keys.
- The last row, **New task "your words"**, opens the New task dialog with what you typed. If nothing matches, the palette says "Nothing matches" and that `Enter` makes it a task for Claude.

`Esc` closes the palette.

## Notifications

You do not have to watch the board. Foundry tells you once when a session finishes its turn, and once when one needs you. A session needs you when it is waiting for you, stuck after ten minutes with no output, or failed. A session in a live factory run never needs you, since the factory tends it. It raises no toast or alert when it waits, is stuck or failed, the tab does not count it, and the **While you were away** card shows it as the board does. You are still told when it finishes its turn. If its run is then held up, a session in it that already waits, is stuck or failed needs you, and you are told then. You get no toast for a terminal that is on screen.

[**Settings → Notifications**](settings.md) is where you choose how the news reaches you. Open it from Settings' own list, or pick **Settings: Notifications** in the jump palette. A change there takes effect at once.

![Settings → Notifications with Cards in the page and Catch-up when you come back on, Desktop alerts off, and the browser's permission not asked yet](images/settings-notifications.png)

- **Cards in the page.** On by default. While you are at Foundry, a toast slides in at the top right, with what Claude said or is doing.
- **Desktop alerts.** Off by default. When Foundry is in the background, you get a desktop alert instead of a toast. Turning it on asks your browser for permission. A click on the alert opens that session. Returning to the page clears the alerts. If your browser blocks them, the switch is disabled and says to allow notifications in the site settings. **Browser permission**, under the switch, says what your browser allows: allowed, blocked, not asked yet or not supported.
- **Catch-up when you come back.** On by default. After two minutes away, a card says what each session did meanwhile.

The three choices are kept in this browser.

The tab always carries the news. Its title counts what needs you first, such as "(2) Foundry · 2 need you", then what works, "Foundry · 3 working", and is plain "Foundry" when all is calm. Its icon is the fleet's most urgent state, and ripples while an agent works. A screen reader hears each piece of news too.

### Toasts

A toast shows the workspace, the session and what happened, then what Claude said or what it is doing. **Open** goes to its terminal.

![A toast at the top right for a session that needs you, with its question and an Open button](images/board-toast.png)

If the session is **Ready** and on this machine, the toast also has a reply box. Type and press `Enter`, and your reply goes into the session as if you typed it in its terminal, without leaving where you are.

![A toast for a session that finished its turn, with a reply box and Open](images/sessions-toast.png)

Up to three toasts show at once, the newest on top. A toast for a finished turn goes away after 12 seconds, unless the pointer or the keyboard is on it, or you started a reply. A toast for a session that needs you stays until the session moves on. The X button, or `Esc` with the toast focused, closes it. A toast also leaves once you open the terminal or the session moves on.

### The catch-up

Come back to the page after two minutes or more, in another tab or app, or after closing it, and a **While you were away** card heads the stack. It says how long you were away, then gives one line for each session that changed or needs you, most urgent first. A line shows the state, the turns and tool calls since, and the question or last words. A session that started while you were away is marked **New**. Click a line to open it. The X button, or `Esc`, closes the card. If nothing moved, nothing shows.

## When something needs you

What needs you is the **Needs you** section at the top of the board's Lanes lens. Its count is the terminals that wait for you, are stuck or failed: the same ones **⌘J** (**Ctrl J**) goes through, and the amber strip leads to. The strip heads every page but the Lanes lens, where the section is the queue. See [Go through what needs you](sessions.md#go-through-what-needs-you). A held-up factory run's card is in the section only while one of its terminals is in that state.

Under the session cards, a **Fleet alerts** group lists what needs a person and is not a session's question, with its own count. That count is not added to the section's amber count, and the section shows while either has something in it. If Foundry cannot read the list, the group says so and that it tries again every 10 seconds, rather than showing nothing, and the section shows for that too. Each of these kinds is one line: what happened, the machine it is about, then its link or button.

- **Machine offline** and **Disk low** have a **Machines** link to the Machines page.
- **Gateway unhealthy** has a **Settings** link to its machine's page in **Settings → Machines**, where its gateway keys are set.
- **Update refused** has a **Settings** link to **Settings → Machines**.
- **Claude Code logged out** names a machine that has no gateway, so its sessions run on Claude Code's own login, and the login is gone. The line reads "sessions cannot start: Claude Code is not logged in on this machine" and says to run `claude auth login` on that machine as the user `foundryd` runs as. It has no link or button. Foundry checks the login again within 5 minutes and at each start, and the item clears once it holds. If the check itself fails, the line says the login could not be checked and points to the daemon log.
- **Setting overwritten** has a **Dismiss** button.
- **Setup failed** has **Close terminal**: its setup terminal has already exited, so closing it clears the item and stops nothing. Like **Clear**, it does not ask first, and the setup output goes with the terminal, so read it before you close.

Hover over a line to read all of what happened and what to do, or click it to open both under it. **Gate could not run** and **Foreign claim** (see [The factory](factory.md#when-a-run-needs-you)), and an item of a kind this version of Foundry has no title for, show as a card of their own: a title, the machine, what happened and what to do. An item shows **Open terminal**, **Issue** or **Pull request** only when it has one; a Gate could not run item has **Issue**, which opens in a new tab, and a Foreign claim item has no link. An unknown kind shows its raw kind as its title. Items of one kind that say the same thing to do share a card, titled with their count such as "3 gates could not run". It says what to do once and gives each item a line of its own. The items clear themselves when the cause is gone, except those with a button.

While the fleet has alerts, the **Board** link in the top bar carries a grey dot, on every page including the board. On every page but the board's Lanes lens, an **N alerts** chip beside the strip (**1 alert** for one) goes to the board. When the list could not be read, the dot stays and the chip says **Alerts unread**. The dot and the chip count the alerts and nothing else. On the first-run page, which has no board, the "waiting for a machine" card and the Fleet alerts group sit at the head of the page instead of the chip.

Under the task box on the board, on every lens, a card "N waiting for a machine" lists the tasks you asked Foundry to place that no machine can take yet, each with **Cancel**, or **Dismiss** once its start has failed. [Let Foundry choose a machine](machines.md#let-foundry-choose-a-machine) explains it.

## Theme

The sun or moon button on the connection error page switches between dark and light. In the jump palette, **Switch to light theme** or **Switch to dark theme** does the same, and [**Settings → Appearance**](settings.md) sets the same choice. Each shows a change made in the others at once. Dark is the default. The choice is kept in this browser.

## When the connection drops

Foundry says so on screen in a card at the top right, so you never read a frozen board as a quiet one.

- **Connecting…** When you reopen the page, it shows the fleet this browser saw last, greyed. After a second of waiting, it says "Connecting…" and when it was last seen.
- **Can't reach the daemon at** the address, with "Showing what this browser last saw" and a countdown. The daemon did not answer. States are frozen until it does.
- **Lost the daemon** and how long ago. The link dropped after it had been working. Everything greys and the working glyphs stop moving. Foundry retries by itself, with a countdown such as "Retrying in 5 s", and **Try now** retries at once.
- **Back after** a time. Once the link returns, this line shows briefly, and everything is live again.

If the page has never heard from the daemon and remembers nothing, it fills with **Can't reach the daemon**, the address it tried, how many times and when the next try is, and a **Try now** button. That is not an empty fleet. Terminals keep running on their machine. Check that the daemon is running there. See [Installing foundryd](../install.md).

## On a narrow screen

On a phone, the board is the home and the Sessions list is a page.

![The board on a phone: a one-line summary, the task box, three cards under Needs you with the Fleet alerts group beneath them, and the bottom bar](images/board-narrow.png)

- A line above the task box sums the fleet, such as "2 need you · 2 working · 1 waiting for merge · 1 quiet": the terminals that need you, the same count as the **Board** badge, then the workspaces working (a factory run in **Triage**, **Building** or **Gate** counts as working), the factory runs waiting for merge, and the workspaces quiet.
- A bar at the bottom has **Board**, **Factory**, **Machines** and **Sessions**. The first three are the top bar's links, and the page you are on is marked. **Board** carries a badge with how many terminals need you, the same count as the top bar's **Board**, **Factory** one with how many runs are held up, and **Machines** a red dot while a machine is offline. The lens links, **Lanes**, **Shipping** and **Timeline**, sit in the board's head. **Sessions** shows the Sessions list as a page in place of the board, with the bar still under it and the tab marked as the page you are on. Pick a session to open it, or tap another tab to leave. It has no close button.
- The bar across the top shows the mark, **Jump to**, **New task** and **Settings**.
- The strip to what needs you sits at the top of every page but the Lanes lens, as on a wide screen, with the **N alerts** chip beside it while the fleet has alerts. The tasks waiting for a machine sit under the task box, and the fleet's alerts in the **Needs you** section.
- Toasts appear at the top.
- Open a terminal and its header has a **Sessions** button that shows the list too. See [On a phone](sessions.md#on-a-phone).
