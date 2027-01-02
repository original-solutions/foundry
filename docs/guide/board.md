# The Flow board

The Flow board is the home of Foundry, at `/`. It shows every factory run, every workspace you started and every issue the factory will build next as a card, in five columns from what needs you to what is ready for merge.

![The Flow board: the top bar, the slots strip, and the Need you, Up next, Building, Gate and Ready for merge columns with their cards](images/board-flow.png)

To get back to the board from anywhere, click **Foundry** or **Flow** in the bar across the top of every page. On a phone, **Flow** is in the bar at the bottom.

## The top bar

A bar across the top of every page, a terminal and Settings included, holds the places. From the left:

- **Foundry** goes to the Flow board.
- **Flow**, **Machines**, **Director** and **Settings**. The link of the page you are on is marked. Off the Flow page, **Flow** carries an amber count of the cards in **Need you**, or `!` when Foundry could not read what needs you. **Machines** carries a red dot while a machine is offline. See [Machines](machines.md). **Director** opens the Director's thread: its drafts, rulings, messages and replies, oldest first, with **Show work** on an entry that has work behind it. **Settings** carries a dot while a release or an agent CLI update is waiting on a machine, and then it goes to Settings → Machines, where [the release](settings.md#install-a-waiting-release) and [the agent CLI updates](settings.md#update-agent-clis) are installed.
- **Jump to anything** `⌘K` opens [the jump palette](#jump-to-anything), and **New task** opens the New task dialog.

## The slots strip

Under the top bar, a line says how the factory's run slots are used, such as "SLOTS 16/16 · 12 start as slots free · 34 wait on other issues". The first number counts the runs that hold a slot, and the second is the fleet's limit; it turns amber when they are equal. After it come those of these that are not zero:

- `{n} held on` a machine, `offline`: slots taken by runs on a machine Foundry cannot hear from.
- `{n} start as slots free`: issues ready to build that wait only for a free slot.
- `{n} held back`: issues ready to build that something else holds, such as the model pool, a missing machine or a pause.
- `{n} wait on other issues`: issues that wait for others to land first.
- `claims paused`, or `claims paused in` the projects whose claims are paused.
- `model pool` and its state, when a project's model pool is spent or has no accounts.

On the right, each machine has its name and one bar for each run it holds. A machine with none shows its name alone, `paused` when its session limit is 0 or, once a project's factory or its **Overflow to Vims** is on, when it holds no GitHub login, and `offline` when it is offline. The bars of an offline machine are outlines, since nobody can say how its runs are doing. A project on Vims adds a `vims` group.

### See what each slot is doing

Click the slot count, or press `S`, to open **Slot by slot** under the strip. It lists every run that holds a slot, under its machine, and stays open until you click the count again, press `S` or click **Hide**.

Each run has a line. It ends where the factory stops the run for taking too long, its time limit, and it fills as the run works. The mark on it is the project's usual time. A run past the mark turns amber there and says by how much, such as `1h 36m past usual`, and while it is building also how long it has to its limit. Time at the gate and waiting for checks does not count.

Above the lines the view says how many runs are past their usual time, and which of those the factory will stop first. Click it, or any run, to open that run's peek.

It also names what is likely to happen first: the next run to free its slot, with the issue that starts then, and the next run to be ready for you to merge. Each run's row has its own time, such as `frees in ~4m`. Times with a `~` are estimates from how long each project's last runs took. A run that takes longer than usual gets none, since nobody can say when it ends. A project gets times after three finished runs.

The machines with no run are listed last, with the reason when one is offline or paused.

When a run in **Building** is past its usual time, the column's header says so too, such as `4 past usual`. Click that to open the same view.

### Filter the board

To see one project's or one machine's cards, pick it in **Filter by project** (**All projects**) or **Filter by machine** (**All machines**), at the right end of the slots strip, or under it on a phone. Clicking a machine's name in the slots strip, or a card's project face, filters by it too, and clicking it again lifts that filter. **Clear** lifts both. The filter is kept in this browser. Opening a card that the filter hides, as from the jump palette, lifts the filter.

The top bar's **New task** button starts a task, as [Start any later task](getting-started.md#start-any-later-task) explains.

## Project faces

Every project has a face: two letters from its name on a small coloured tile, such as **ST** for storefront and **BA** for billing-api. A card on the board leads with it, and a terminal's bar shows it beside the workspace name. The New task dialog shows it on each project button. So you can tell which project a card or a terminal belongs to without reading it.

The colours keep clear of the state colours, so a face never reads as a state. Each project keeps its colour when another is added, and every machine shows the same one. With more than six projects, colours repeat, and the letters tell them apart.

## The columns

Each column has a header with its name, a large count and one more fact about it.

- **Need you.** What waits for a person: a session that asked something, is stuck or failed; a factory run that is held up, stuck or needing answers on its issue; a workspace you started whose sessions have all finished their turn and that has no open pull request or only a draft one, unless its pull request merged with nothing left unpushed and no commits pushed to its branch after the merge; and every fleet alert. The header says how long the oldest has waited, such as `oldest 2 h`. See [When something needs you](#when-something-needs-you).
- **Up next.** The issues the factory will build, in the order it will claim them: the first card is the next to start. Postponed issues and issues that wait on other issues come after the rest. Point at the column to see when each is likely to start, such as `~20m`; a phone always shows it. The count is the issues that can start, and the header adds the others, such as `+2 postponed · 4 blocked`. See [Set what is up next](#set-what-is-up-next).
- **Building.** A factory run being set up or built, or fixing what the gate or a review sent back, and any workspace you started where an agent is working. The header gives the runs' average time, such as `avg 52 min`.
- **Gate.** A factory run whose pull request is open and that the factory is gating, or waiting on its required checks. The header reads `gates {held} of {max}`, the gates running against the fleet's limit.
- **Ready for merge.** A factory run whose gate and required checks passed, and any workspace you started whose branch has an open pull request that is not a draft. Merging or closing the pull request ends the run, and its card leaves. The header says how long the oldest has waited. A project can [merge through a queue](#a-project-with-a-merge-queue), and its cards then stand in the queue's order.

Up next lists the first 15 issues that can start (5 on a phone) and Building shows six cards. After them a dashed row, such as `3 more ready` or `10 more building`, shows the rest in place. The other columns show every card. When Foundry cannot read the factory, **Up next** says "Could not read the factory".

A factory run is one card, wherever its workspaces are: its build workspace and its gate workspace, named `fac/<issue>-<attempt>-g<k>`, share it. While the factory tends a run, its card stays in its step's column even when one of its sessions waits or fails; a run whose sessions have all ended while it holds a slot reads `dead`. An instructor's comment on the pull request or the issue starts a feedback round, which puts the run back in **Building**, then **Gate**.

A workspace you started with no session showing on it, and no open pull request or only a draft one, leaves the board, and so does one whose sessions have all finished their turn and whose pull request merged with nothing left unpushed and no commits pushed to its branch after the merge. See [Workspaces off the board](#workspaces-off-the-board).

With no workspace, no run and no issue ready anywhere, the board shows the first-run page in place of the columns. See [Getting started](getting-started.md).

### Set what is up next

**Up next** is a numbered queue. The issue that starts next is a card marked `NEXT`, and the ones after it are rows under `THEN`. `unlocks {n}` on an issue says how many others in the column wait on it, and `high` or `high priority` that it goes before the normal ones.

To see which issues those are, turn on **What this unlocks** in [Labs](settings.md#labs). Each one is then listed under the title of the issue it waits on, with its number, which opens it on GitHub, and its title. The ones that wait on nothing else come first, and the others end with what else they need, such as `still after #42`. An issue shows five, and **{n} more** shows the rest. Postponed issues are not listed, and `unlocks {n}` then counts only the listed ones. A card in **Need you**, **Building**, **Gate** or **Ready for merge** that holds issues back shows `unlocks {n}` and lists them in the same way, even when a filter hides the waiting issues. The order of the queue does not change. **Labs settings** at the foot of the column takes you back to the switch.

Under the queue, **Postponed** counts the issues labelled `postponed`, which the factory skips, and **Waiting on another issue** counts the ones that wait, with the issue that holds back the most. **Show** lists them and **Hide** folds them again. The choice is kept in this browser. A phone does not show **Waiting on another issue**.

Right-click an issue, or press and hold it on a touch screen, to change its place:

- **High priority** or **Normal priority** sets its priority.
- **Postpone** makes the factory skip it, and **Release** on a postponed issue puts it back in the queue.
- **Select…** puts a checkbox on each issue, so you can change several at once with **High**, **Normal**, **Postpone** or **Release** in the bar above them. **Done** or `Esc` leaves it.

Clicking `normal` or `high priority` on the `NEXT` card opens the same choices. Each one changes the issue's labels on GitHub. If a change is refused, the reason shows under the column's header.

### On a phone

The columns sit side by side, one to a screen: Need you, Ready for merge, Up next, Building, Gate. Flick left or right to move between them, or tap a column's count above them. The count of the column you are on has a line under it, and a column with nothing in it is left out. **Up next** also stays while the [Labs](settings.md#labs) experiment **What this unlocks** is on, so its **Labs settings** link is always in reach.

The board opens on **Ready for merge**. With nothing there it opens on **Need you**, and with nothing there either, on **Building**. After that it stays on the column you chose, and each column keeps its own place, when you open a card, a terminal or another page and come back. Reloading the page starts again. When the last card leaves the column you are on, the board moves to the one beside it.

Issues that wait on other issues are behind the row **{n} blocked** at the end of **Up next**. Held sideways, a small phone shows the counts and one column; pull down for the slots strip and the filter. A larger one shows the board as a computer does.

## Reading a card

From the top, a card shows:

- **Head.** The project's face, then the issue as **#N**, which opens it on GitHub, and **PR #N** once its pull request is open, which opens the pull request. Each has a copy button beside it that copies its link. A workspace you started shows **#N** only when its branch names an issue the way the factory's do. A run whose gate workspace is on the fleet ends the head with `gate ·` and that workspace's name. **Card actions**, the three dots at the right, shows on hover (always on a touch screen) and opens the card's menu.
- **Title.** The issue's title for a factory run, or the task for a workspace you started.
- **Reason.** On **Need you**, what you are needed for, such as the session's question or why the run is stuck. On **Up next**, what the issue waits for, unless that is only a free slot. The reason a run is held up is in a box headed `RUN · STUCK` or `RUN · NEEDS INFO`. A long reason on a run or a workspace you started shows its first lines, with **Whole reason**, which opens the card's peek.
- **Terminals.** One row per session, then one per shell. A session row has a dot in its state's colour, the agent that runs it (`claude`, `codex`, `antigravity` or `grok`), or `gate` in the run's gate workspace (a seat of a council review reads its lens instead, such as `correctness`, or `correctness 1` and `correctness 2` when two seats share it), the model, then its state, such as `Working`, `Waiting for you`, `Failed`, `Idle` or `Done`, and how long it has held it. The model is the version that ran, such as `opus 5.6`, once Claude Code has reported it, and the model the session was asked to start on, such as `opus`, until then. A shell row reads `Open`, `Ended` or `Unreachable`.
- **Activity.** On a **Building** or **Gate** run, what the factory is doing now and for how long, such as `Setting up the build`, `Running the test suite`, `Waiting for a gate machine`, `Waiting for GitHub checks`, which links to the checks, or `Reviewing the pull request`. While the run's next session waits for a machine the project allows, or for one that has heard from the coordinator, it reads `Waiting for machine`, a gate's own sessions included, and a line under it names each machine and why, such as `builder: has not heard from the coordinator for over 5 minutes`. A gate that waits for its machine to hear leaves its gate slot to other runs. Once the machine hears, the line stays until a gate slot is free, and the line under it reads `no gate slot is free, so the gate waits for one`. A gate or a ruling not yet placed on a machine keeps `Waiting for a gate machine`, and in a project that allows any machine, a run that waits because every machine is busy, paused or offline keeps the line it had. While the Director rules on disputed review findings it reads `Director ruling on disputed findings`, and once it has ruled a line under it counts the rulings, such as `Director: 2 wrong · 1 stands · 1 unsure`, leaving out a kind with none. While a ruling waits because the acting coordinator holds no token for the project's Director login it reads `Waiting: the Director's token is not set on <machine>`, naming that machine, and the card's peek shows the same line under its terminal rows, above its glance rows. Once the token is found the card leaves that line: it reads `Waiting for a gate machine` while the ruling waits in the gate queue, even a ruling that was in the queue before the wait and so lost its place, and otherwise `Director ruling on disputed findings`, even while the Director's machine does not answer.
- **Meta.** The machine the run is on, with `attempt {n}` while it gates (when the gate runs on another machine, that one comes first and `built on` names the other) and `gate passed` in **Ready for merge**, and the minutes the run has taken. A run whose activity reads `Waiting for a gate machine`, and one waiting for a feedback slot, says so here. An **Up next** card reads `high priority` or `normal`, or `after #N lands` while it waits on another issue.
- **Progress.** On a **Building** or **Gate** run, a thin bar fills toward the project's typical build time and turns amber past it.
- **Offline.** When the machine that does a run's work is offline, the card gets a dashed edge and says so, with how long ago it went if the page was open then. What the run was doing reads `Last known:`. **Building** and **Gate** count these cards beside their number, such as `3 offline`; click it to go from one to the next. The machine's own card in **Need you** lists the runs that are out of reach on it.
- **Actions.** On **Need you**, the buttons that answer it. See [When something needs you](#when-something-needs-you). On a factory run in **Ready for merge**, **Merge** and **Open PR**. **Merge** shows only when GitHub would take the merge. Otherwise a short reason stands in its place, such as `Checks still running` or `Needs a review`, and **Merge** comes back once the reason is gone; a pull request that conflicts with its base has **Resolve conflicts** there instead. **Merge** asks "Merge PR #N?" first, with what to know before you do, then squash-merges the pull request, only while its head is still the commit the gate passed on; it reads **Merging…** while the call runs and **Merged** after. If the merge is refused, the reason shows under the buttons. When other issues wait only on this one, a line such as `Merging unlocks 2 issues` says how many can start once it lands.

A run on Vims shows its Vims workspace in place of a machine and, while it waits, what it waits on. [Runs on Vims](factory.md#runs-on-vims) says how a project builds there.

A workspace you started reads its pull request from the machine that owns it, when the card first shows and when one of its terminals changes. Until that read answers, a failed one makes the card say `PR read failed`.

Right-click a card, or press and hold it on a touch screen, for its menu: its workspace's **Changes in**, **New session in** and **New shell in**, then **New Claude session for #N** and **New shell for #N** (**PR #N** for a pull request), **Open #N on GitHub** and **Copy link to #N** for its issue and its pull request, then **Clear N ended in** and **Archive**. A live factory run at its building step, gating or not, also has **Stop**, which asks first. An issue in **Up next** lists the two **New** items, then [its priority, **Postpone** and **Select…**](#set-what-is-up-next). An alert card has no menu. See [End, clear and archive](sessions.md#end-clear-and-archive) and [Stop a run](factory.md#stop-a-run).

### A project with a merge queue

A project can [merge through a queue](factory.md#merge-through-a-queue). In **Ready for merge**, a line on each of its cards says where the pull request stands, and the buttons that move it take the place of **Merge**:

- `4 in the queue`. It waits for its turn. The reason it has that place follows when there is one, such as `4 in the queue · it blocks two issues`. **Merge next** puts it before the others that wait, and then reads `Marked to merge next`.
- `Ready. Add it to the queue to merge it.` It passed its gate and its review, and the project's queue takes only what a person adds. **Add to queue** asks `Add PR #N to the queue?` first, with what to know before you merge.
- `Waits for you: ` and what a person must decide, such as `GitHub refused the merge: Protected branch rules not met.` **Add to queue** asks the same, and lists what your press lets through.
- `Not in the queue: ` and what it waits for. Some reasons clear by themselves, such as `the required check lint has not finished`. Others need you to act on GitHub, such as `a review requests changes`: Foundry never dismisses a review.

When the pull request conflicts with its base, a card that reads `Ready. Add it to the queue to merge it.`, `Waits for you` or `Not in the queue` also has **Resolve conflicts**, which asks the run's session to resolve them, as it does on a card with no queue.

The cards of a queue stand in its order: the ones in the queue, the ones that wait for you, then the rest.

The peek shows the same line and buttons. For a pull request in the queue it also has **Take out of the queue**, which puts the label `queue:out` on the pull request. It stays out, whichever machine coordinates, until a person presses **Add to queue**.

A line under the column's header says when the queue is paused or waits, or when the default branch is red, such as `main is red: check`. It starts with the project's name when the board shows more than one project. [When the queue stops or waits](factory.md#when-the-queue-stops-or-waits) lists each line it can show. While the machine that coordinates runs an older build, a card can still read `Testing · 1 in the queue`, and a stopped queue has **Try again** beside its line.

## Peek at a card

Click a run's card or a workspace's card to select it and open its peek: a panel over the right side of the board. The board does not move.

![The Flow board with a peek open on a Gate card: its stages, the live tail of its session with Attach, its shell, its changes, and Open workspace and Stop at the foot](images/board-peek.png)

- **Head.** The project's face, **#N**, **PR #N** and the column the card is in now, such as **Building**, with a coloured dot. When the card has moved since you last viewed it, that also says from where, such as `moved from Building`. Then the title and, for a factory run, its stages: **Claimed**, **Built**, **Gate** and **Merge**, each with the time it was reached. The current one is amber, and **Gate** reads `now` while the gate runs. The stages ahead say when they are likely, such as `in ~15m`, and a line under them says how long the project's runs usually take. A run that takes longer than usual says there is no estimate.
- **Need you.** On a **Need you** card, the whole reason, with its links, and the buttons that answer it. A stuck run that the council left findings open on lists them under **Council findings**, where you can [settle the ones that need no fix](factory.md#settle-a-council-finding). On a factory run in **Ready for merge**, **Merge** and **Open PR**, as on the card, with the same short reason in place of **Merge** when GitHub would not take the merge, then **Before you merge**: one line that says whether anything stands in the way, and what that rests on (GitHub's checks, reviews, comments still waiting and conflicts). Under it are the largest files, with a link to the rest on GitHub, and the issues that merging unlocks.
- **At the gate.** On a **Gate** run, where it is in the gate: the attempt, the machine and the commit. Under that is each part so far (the test suite, GitHub's checks, the acceptance criteria, the review or the council's review, the Director's ruling), with whether it passed, how long it took and a link to the checks or the review. The part in progress is in bold. A run that waits for a gate machine lists the runs that hold the gate slots; click one to go to it. Earlier attempts say what they failed on. On a **Building** run that the gate sent back, the same part is headed **Last time at the gate**.
- **Workspace.** How many terminals, the machine and the branch, then `live` while the page is connected. For a workspace on the fleet, buttons for **Changes**, **New session**, **New shell**, **Clear N ended** and **Archive**, as the card's menu offers them. Below them, a row per terminal. The most urgent row starts open, with the terminal's live tail, **Attach**, which opens it, and its **Steps**, **Rename**, **End** or **Clear**. Click another row to open that one instead. While its run gates, the tail says `read-only while the gate runs`.
- **What the session has done.** Under the open terminal: the step it is on, how long ago it started and, for a command it has run before, which run this is, such as `run 3 of 3`. Below that are its reads, edits and runs along a line from its first step to now; the same command or file lights up everywhere it comes up, so a session that keeps running one failing test is easy to see. The gaps are the waits between turns. Move the pointer along the line, or drag a finger, to read any step, and click **Longest step** to go to the one that took the most time. **Steps** opens the whole list. A session that has taken no steps yet, or whose steps its machine no longer has, shows none.
- **Issue** and **Pull request.** Each link, with **Copy link**.
- **Changes.** For a workspace on this machine, lines added and removed and how many files the workspace changed.
- **Director ruling.** On a run that has asked the Director for a ruling, a part headed `DIRECTOR · RULING` shows the ruling's number, the findings it disputes, the Director's workspace and machine, and who it rules as once it has logged in. Until it has ruled, the part ends with `Ruling in progress`, or with `The Director could not rule` when the run went stuck before a ruling was saved. After, it lists each finding with its ruling, `Wrong`, `Stands` or `Unsure`, and the Director's reason, under `unverified text from the Director's session`, with a link to the Director's comment on the pull request when that comment is a GitHub page.
- **Open workspace** opens the most urgent terminal. **Stop** stops a live factory run at its building step, after asking.

Click the card again, press `Esc` or use the close button to close the peek. The card stays selected. To close it with a click on empty board space too, turn on **Click away to close** in **Settings**, under [**Labs**](settings.md#labs). Text you typed in the peek and did not send is there when you open it again, until you reload the page. `⌘`-click a card (`Ctrl`-click on Windows and Linux) to open its terminal without the peek. An **Up next** card opens its issue on GitHub in a new tab, and an alert card does what its first button does.

The peek follows its card as the card moves. It closes when the card goes back to **Up next**.

### Cards you viewed recently

Once you have viewed a card, a row headed `RECENT` sits above the columns with the last eight you viewed, newest first. It stays hidden while the only card in it is the one you have open. Each shows its stage now and, when it has moved since you viewed it, where from, such as `from Building`.

- Click one to select its card and open its peek, when it has one. The row keeps its order until you close the peek. `⌘`-click it (`Ctrl`-click on Windows and Linux) to open its terminal.
- One whose card has left the board is dimmed and says **Merged**, **Closed** or **Gone**. Its **×** removes it.
- **Clear** empties the row. It is kept in this browser only.

## What holds work back

Press `W`, or the header of **Up next**, to see why issues are not moving. The view lists every issue that others wait on, with the number of issues behind it, where it is now, and the whole chain it holds back.

- **You can move these** comes first: runs that need you, pull requests ready for merge and postponed issues. Then what is under way, what is in the queue, and what has no card on the board.
- Inside each, the one that holds back the most comes first.
- Click a blocker to go to its card. Click an issue behind it to open it on GitHub.
- **High priority** moves a queued blocker up its project's queue, and **Release** takes a postponed one off hold.
- Issues that wait on each other are listed apart, since none of them can start.

`W` or `Esc` goes back to the board.

## What changed since you looked

The board remembers how you left it. When cards have moved since, a bar at the bottom left says how many and what became of them, such as "5 changes in 26m · 2 need you · 1 ready for merge · 2 merged". It shows nothing on your first visit, and nothing while the board is as you left it.

- Each changed card has a flag on its top edge, such as **from Building**, **new**, **unblocked**, **session died** or **now conflicts**.
- **Next**, or `N`, opens the most pressing change and marks it seen. Press it again to walk through the rest that are still on the board, starting with what needs you. What left the board is in the list.
- Click the bar's text, or press `C`, for the whole list. It also names what left the board, and says **Merged** when the pull request was merged. Click a line to go to its card. A line for an issue that left the board opens the issue on GitHub in a new tab and marks it seen.
- Opening a card's peek, its terminal or its issue marks it seen too. **Mark all seen** clears the bar.

A card that moved and moved back is not a change. With a filter on, the bar counts only what the filter shows. Your last look is kept in this browser, so your phone and your computer each keep their own.

## Using the keyboard

With a card selected and the keyboard not in a field, the palette or a dialog:

- `Space` opens or closes the peek.
- `Enter` opens the card's most urgent terminal.
- `J` and `K` move the selection down and up through the cards, column by column. An open peek moves along with it, and is hidden on a card that has none.

With or without a card selected, `A` goes through [what needs you](#when-something-needs-you), one card at a time, `S` shows or hides [what each slot is doing](#see-what-each-slot-is-doing), and `W` shows [what holds work back](#what-holds-work-back).

With the keyboard on the steps in a peek (`Tab` reaches them), `←` and `→` go a step back and forward, `Home` goes to the first and `End` to the latest.

While the [changes bar](#what-changed-since-you-looked) shows, with or without a card selected:

- `N` goes to the next card that changed.
- `C` shows or hides the list of changes.

The peek's foot shows the same keys: `space peek · ↵ open · J/K next card`. [Keyboard](sessions.md#keyboard) lists the keys that work anywhere.

## Jump to anything

The jump palette is how you reach any session or shell, and any view or action of the app. Press `Cmd+K` on a Mac, or `Ctrl+K` elsewhere. Inside a terminal the shell keeps `Ctrl+K` for itself, so use **Jump to anything** in the top bar there.

![The jump palette open over the Flow board: the Flow, Machines and Settings chips, the sessions and shells of the fleet, and a preview of the picked session on the right](images/board-jump.png)

Type a few words. A row matches when it holds every word, in any of its workspace name, session or shell name, first prompt, factory issue title, state, project, branch or machine. So `storefront working` finds working sessions in that project. The words you typed show in bold, underlined, wherever the row shows them. When a row was found by something it does not show, a small tag under its name says what: `project billing-api`, `branch fix/login-redirect`, `machine rack-1` (on a phone; on a wider screen the word is marked in the machine column), `PR #1786`, or a factory row's whole `state` when its reason is cut short. Rows that show what you typed come first: a row found only by its tag, such as `project docs-site` when you typed `docs`, goes under **Other matches**, after the session, ended session and new shell named `docs`. A machine's name counts as shown, and when no session shows the words, as for a project's name, the sessions keep their headings. The note on a factory row that the factory archives its workspace is not searched, so `archive` lists the Archive rows, not every factory terminal.

- The sessions and shells come first, grouped by what they need, whatever machine runs them: **Needs you** (waiting for you, stuck or failed, the ones waiting for you first), then **Working**, **Idle** and **Unreachable**. A workspace's terminals stay together as one piece of work, under the heading of the one that needs the most: its session and shells, and for a factory run its gate workspace too. The first is a full row; the others sit indented under it on short lines that read only their own name, such as `shell` or `fac/1759-1-g1 / gate`, each with its state, and each still opens on Enter. Each heading says how many pieces of work it holds, and the first session that needs you is picked when the palette opens. A session in a live factory run never needs you, as on the board, so it sits under Working or Idle.
- With nothing typed the list is short: everything under **Needs you**, and the first three under each other heading, ended sessions and actions too. A heading that leaves some out ends with a row such as **Show 3 more**, with the names it leaves out beside it; pick it, or press `Enter` on it, to list that heading whole. The session headings, **Ended sessions** and **Other matches** still count everything under them, and typing, or picking a part in the **Show** row, lists everything that matches.
- A session or shell the factory runs for an issue reads as that issue, its number and title, such as **#1759 fix: the cart total drops the discount when a coupon is removed**, with its workspace and name, such as `fac/1759-1 / opus`, under it. Type words from the issue's title to find it. The preview heads it the same way.
- **Ended sessions** come after the live ones, each by its name, with its workspace (when you renamed it) and model below and how long ago it ended at the right, so two with the same name still tell apart. A session whose workspace you archived says so. The sessions of a factory gate are left out until you type: see [Resume an ended session](sessions.md#resume-an-ended-session). `Enter` opens its page, where **Resume** picks it up again. `Tab` (or the row's `⋯` on a phone) lists **Resume** first, so `Tab` then `Enter` picks it up without the page and lands you in its new terminal. Until it lands the palette stays open on the entry, which reads **Resuming…**, with **Resuming <name>…** at its foot; close it and it carries on, and while it runs the entry offers no second **Resume**; a palette you opened again meanwhile closes when it answers. If the machine refuses, the palette closes and says why. Picking a **New shell in** row works the same way: it reads **Starting…** until the shell opens; the list also opens its page and offers what its workspace offers while it is live, such as **New session in** and **Archive**. On a wide screen the preview says until when you can resume it, what is open in its workspace now and what `Tab` lists; on a phone the same preview sits above that list.
- On a phone a row's name takes the whole width and wraps onto a second line rather than being cut short, and its state, such as **Needs you** or **Failed · exit 1**, starts the line under it, before the workspace and name of a factory row. An ended session whose machine cannot be reached says **Unreachable** there. The tags that say what found a row get a line of their own, and the palette reaches down to the foot of the screen.
- `Up` and `Down` move through the list and `Enter` opens the picked terminal.
- `Shift+Enter`, or `Shift` and a click, opens it beside the terminal you already have open, in a split. See [Two terminals side by side](sessions.md#two-terminals-side-by-side).
- `Tab` lists what you can do with the picked terminal, as its right-click menu does, **Archive** its workspace included. On a **New shell in** row it lists what that workspace's menu offers, such as **New session in** and **Changes in**, and on a row that folds alike ones, such as **Settings: …**, it lists them as `Enter` does. Where a row has nothing to list, `Tab` does nothing and you stay in the search box; the hints at the foot show `⇥ actions` only when it has. Type to narrow that list and press `Enter` to do the picked one. `Esc`, `Shift+Tab` or `Backspace` in an empty box goes back.
- `Tab` on a Flow card or a GitHub row lists **New Claude session for #n** and **New shell for #n** (for a pull request **PR #n**, and only while it is open or a draft), then **Open #n on GitHub** and **Copy link to #n**, and for a card the rest of its right-click menu but **Stop**. A card under **Up next**, which no run has started, lists only the two **New** items; `Enter` on it opens the issue on GitHub. So you can find an issue and start Claude on it without leaving the keyboard. On a wide screen the preview of a card or GitHub row names the item, its project, kind, state and address, and lists what `Tab` offers. On a phone, the row's **⋯** button opens the same list, under the row's preview.
- On a wide screen, a preview beside the list shows the highlighted session's state and how long it has held it, such as **Needs you for 2h 17m**, what it was asked, its last turn, what its agent said and what its workspace changed, whichever machine runs it. The heading names the agent: **Claude said**, **Codex said**, **Antigravity said** or **Grok said**. When that machine is unreachable it says so in their place. A session you renamed is headed by its name, with its workspace and model under it. On a phone there is no room beside the list, so a row's **⋯** shows its preview at the top, above what you can do with it: tap **⋯** on a session that needs you to read what it asked and what its agent said before you open it.
- With nothing typed, the views sit at the right end of the **Show** row, and on a phone on a line of their own under it: **Flow**, **Machines**, **Director** and **Settings**, the one you are on lit. Pick one to go there, from a terminal or a phone too.
- **Do** lists the app's actions, each with the key that does it from anywhere: **New task**, **Next that needs you** (with how many need you), **Changes in** the open terminal's workspace while a terminal is open, **Switch to light theme** or **Switch to dark theme**, and **Keyboard shortcuts**. After them, **Filter Flow** shows only one project's or machine's cards on the board, and **Settings: Factory**, **Settings: This browser** and the like open each page of Settings. They come after the sessions and shells.
- After the actions come **New shell in** each workspace. Pick one to open a shell there.
- Until you type, actions that differ only by what they act on are one row each: **Filter Flow: …**, **Settings: …** and **New shell in …**, with what they hold named under them and how many at the right (**On** names a Flow filter that is on). Pick one, or press `Enter` on it, to list what it holds in its place; type a few letters to narrow that list and press `Enter` to open one, so `Enter`, `docs`, `Enter` on **New shell in …** opens a shell in `docs`. `Esc`, or `Backspace` in an empty box, goes back. Typing in the main box lists each of them as its own row, as before.
- Once you type, the views and actions that match come first, so `mach` then `Enter` opens the machines view and `keys` the list of keys.
- The last row, **New task "your words"**, opens the New task dialog with what you typed. `⌘Enter` (`Ctrl+Enter` elsewhere) does the same from whichever row is picked, so you need not reach the last row, and with nothing typed it opens the dialog empty. If nothing matches, the palette says "Nothing matches" and that `Enter` makes it a task for Claude.
- When you have more than one project, the row names the project the dialog opens set to, such as **New task "add a dark mode toggle" in storefront**. It is the project you typed as the first word, which then leaves the task (`storefront add a dark mode toggle`), or else the project of the terminal you have open, or else the one **Filter Flow** shows, or else the first project. On a wide screen the preview says which and why. `Tab` (or the row's **⋯** on a phone) lists **New task in** each project, the row's own first, to pick another. The dialog still lets you change it before **Start**.
- Once you type two letters or a number, the palette also asks GitHub, 300 ms after you stop typing, for the issues and pull requests of every project, open, closed or merged. They come under **On GitHub**, each with its project, whether it is an issue or a pull request, and its state: Open, Closed, Merged or Draft. An item the Flow board already works on comes as its card under **Issues and pull requests** instead, even when what you typed finds only GitHub's title. When the work's sessions and shells are listed too, as they are when you type its number, its card is not a second row with the same title: it is the last indented row under them, **Flow card** with its project, column and pull request, so the first row opens the session and the card is a few arrows down. Its row leads with the state of the terminal that leads the work, such as **Needs you**, with that terminal's workspace and name after the card's column, and on a wide screen its preview lists every terminal under way on it, by workspace, or says "No terminal works on it now." The preview of an open GitHub row says "Nothing on the Flow board works on it yet." Pick one, or press `Enter` or `Shift+Enter` on it, to open it on GitHub in a new tab. While it asks, the palette says "Searching GitHub…".
- A **Show** row under the box says how many of what you typed are **Sessions** (live sessions and shells), **Ended** sessions, **Issues** (Flow cards and GitHub rows) and **Actions** (views, actions, settings and new shells). Pick one, or press `Option` and its number (`Option+1` for **All** to `Option+5` for **Actions**; `Alt` elsewhere, alone: `AltGr` or `Ctrl` with it still types the key's character, such as `#`), to list only that part; what you typed stays. **Issues** with nothing typed lists every card on the Flow board.
- Under **Issues** the row also holds two filters, **Project** (**All projects** or one project) and **State** (**Any**, **Open**, **Closed** or **Merged**). They narrow the Flow cards and the GitHub rows, and only while **Issues** is picked. The palette forgets them, and goes back to **All**, when it closes. A Flow card counts as open.
- A project Foundry has no GitHub login for is not searched: the line "Not searched: name." names it, and pointing at the line says why.
- A number that matches nothing reads "Searching GitHub for #n…", then "No issue or pull request #n in any project." (or in the project you picked). If GitHub cannot be asked, it reads "No issue or pull request #n is on the Flow board." over the reason.

`Esc`, or the **×** at the right of the box, closes the palette. On a phone the **×** is the way out. The keys sit along the foot of the palette on a wide screen; how many terminals the fleet has is the **Sessions** count in the **Show** row.

## Notifications

You do not have to watch the board. Foundry tells you once when a session finishes its turn, and once when one needs you. A session needs you when it is waiting for you, stuck after ten minutes with no output, or failed. A session in a live factory run never needs you, since the factory tends it. It raises no toast or alert when it waits, is stuck or failed, the tab does not count it, and the **While you were away** card shows it as the board does. You are still told when it finishes its turn. If its run is then held up, a session in it that already waits, is stuck or failed needs you, and you are told then. You get no toast for a terminal that is on screen.

[**Settings → This browser**](settings.md#this-browser) is where you choose how the news reaches you, under **Notifications**. Open it from Settings' own list, or pick **Settings: This browser** in the jump palette. **Cards in the page**, **Desktop alerts** and **Catch-up when you come back** take effect at once. [**When nobody is watching**](settings.md#when-nobody-is-watching), a page you open from there, waits in the bar until you save it.

![Settings → This browser with Cards in the page and Catch-up when you come back on, Desktop alerts off, and the browser's permission not asked yet](images/settings-browser.png)

- **Cards in the page.** On by default. While you are at Foundry, a toast slides in at the top right, with what Claude said or is doing.
- **Desktop alerts.** Off by default. When Foundry is in the background, you get a desktop alert instead of a toast. Turning it on asks your browser for permission. A click on the alert opens that session. Returning to the page clears the alerts. If your browser blocks them, the switch is disabled and says to allow notifications in the site settings. While your browser does not allow them, a line under the switch says why: **Browser permission blocked**, **Browser permission not asked yet** or **Browser permission not supported**.
- **Catch-up when you come back.** On by default. After two minutes away, a card says what each session did meanwhile.

The three choices are kept in this browser.

The tab always carries the news. Its title counts what needs you first, such as "(2) Foundry · 2 need you", then what works, "Foundry · 3 working", and is plain "Foundry" when all is calm. Its icon is the fleet's most urgent state, and ripples while an agent works. A screen reader hears each piece of news too.

### Toasts

A toast shows the workspace, the session and what happened, then what Claude said or what it is doing. **Open** goes to its terminal.

![A toast for a session that needs you, with its question and an Open button](images/board-toast.png)

If the session is **Ready** and on this machine, the toast also has a reply box. Type and press `Enter`, and your reply goes into the session as if you typed it in its terminal, without leaving where you are.

![A toast for a session that finished its turn, with what Claude said, a reply box and Open](images/sessions-toast.png)

Up to three toasts show at once, the newest on top. A toast for a finished turn goes away after 12 seconds, unless the pointer or the keyboard is on it, or you started a reply. A toast for a session that needs you stays until the session moves on. The X button, or `Esc` with the toast focused, closes it. A toast also leaves once you open the terminal or the session moves on.

### The catch-up

Come back to the page after two minutes or more, in another tab or app, or after closing it, and a **While you were away** card heads the stack. It says how long you were away, then gives one line for each session that changed or needs you, most urgent first. A line shows the state, the turns and tool calls since, and the question or last words. A session that started while you were away is marked **New**. Once Foundry has caught up with a machine after you come back, what its sessions do next is not added to the card, except that a session that comes to need you is added while the card lists a session that changed. Click a line to open it. The X button, or `Esc`, closes the card. If no session moved and the fleet has nothing to list, nothing shows.

Above the sessions, **Fleet** lists what the whole fleet did while you were away. It shows under the same rule as the card, and a heading with nothing under it is left out:

- **Needs you now**: what waits for a person.
- **Wedged since**: factory runs that got stuck while you were away, and scheduled sessions that got stuck, failed or ran past their limit.
- **Ready for review**: open pull requests, with what was **Merged**, **Merged by the factory** and **Held** under it.
- **Ended without a merge**: runs whose pull request was closed unmerged, or whose issue was closed.
- **Scheduled sessions**: each scheduled run and how it ended, and any that did not start.

A factory run that has since finished is listed only where it finished, unless it got stuck first: its **Wedged since** line stays. A run that has since gone back to building or got stuck, or that a newer attempt has replaced, is left out of **Ready for review**. A run that no longer has a card on the Flow board opens its pull request, or its issue when it has none. A line links to its card, session, pull request or issue while there is one to open. If the fleet's part cannot be read, the card says "Could not read the fleet's digest" with the reason, even when no session moved, and any sessions still show.

## When something needs you

What needs you is the **Need you** column, the first on the board. Its count is the same number the **Flow** link carries on other pages. `⌘J` (`Ctrl J`) opens the next terminal that needs you from anywhere; see [Go through what needs you](sessions.md#go-through-what-needs-you). When Foundry cannot read what needs you, the column says "Could not read what needs you", and cards that come from sessions alone still show.

To get through them, press `A`, or click the head of the **Need you** column (**Go through them one by one** on a phone). One card fills the page at a time: its whole reason, what to do about it, its buttons, the issues it holds back and its live terminal, where you can type the answer. `J` and `K`, the arrow keys or **Next** and **Previous** move between cards, and on a wide screen the list at the left goes to any of them. A run with questions has **Answer on #N**, which opens the issue, a run the Director asks about is answered right there, and a workspace that finished its turn on this machine takes a reply. A reply you have not sent is still there when you come back to its card. Once a card no longer needs you it says where it went, and **Next** goes to the one after. `Esc` goes back to the board.

A card in **Need you** shows why under its title, and the buttons that answer it:

- A session that waits for you, with its question, or that is stuck or failed, has **Open**. A terminal whose setup failed also has **Close terminal**.
- A workspace you started whose sessions have finished their turn has **Open**, which opens its most urgent session. Reply, open a pull request or archive it to move it on.
- A held-up factory run shows the reason the factory gave. A stuck run has **Retry** when it can be retried, which moves its issue from `factory:stuck` back to `factory:ready` for a fresh session, **Resume** when its build session can carry on, and **Changes**. **Retry** reads **Retrying…** while the call runs, then **Retried**, with the line "Retry sent. The factory takes the issue up on its next pass." **Resume** opens a box, **Message for the resumed session**, that you can leave empty, with **Resume now** and **Cancel**. It continues the same Claude conversation in the run's own workspace, and once its session is up the card moves to **Building**. If the factory refuses, the reason shows under the box and your message stays in it. The card's peek and the stuck session's own page offer **Resume** too. See [Retry or Resume](factory.md#retry-or-resume). A run that needs answers has **Changes**, and its **#N** link is where you answer on the issue. A run with a drafted answer shows **Send answer**, **Edit** and **Leave** instead of **Changes**. See [When a run needs you](factory.md#when-a-run-needs-you).
- A stuck run whose review finding the Director is unsure about shows **The Director asks** under its reason: the finding, both sides of the dispute, the question and its choices, then **Continue**. Your answer is posted on the pull request and the run goes on. The card has no **Retry** of its own until the question is answered. See [Answer the Director's question](factory.md#answer-the-directors-question).
- When **Run needs info** is **Draft** in Settings → Director, the Director reads a run that needs answers and drafts an answer to its questions. The card shows it under the reason, headed `DIRECTOR · DRAFT ANSWER`, with how many learnings it drew on and `not sent`. Nothing is posted on the issue until a person sends it, or asks the Director to act and it answers the run. **Send answer** posts the draft on the issue through the project's own GitHub connection and sets the issue back to `factory:ready`, so the next run reads the answer. **Leave** hides the draft, and the card is as it was before, with **Changes** back: you answer on the issue yourself. Once either call succeeds, a line under the buttons says what happened, "Answer sent. The Director comments on the issue and sets factory:ready." or "Draft left. Answer on the issue yourself.", and the buttons stay disabled until the draft changes. A send that could not post brings the draft back with its reason, and the buttons work again. The card's peek shows what the run asked, the whole draft with each learning or file it cites, and what happens then, with the same three buttons in its foot. A run the Director chose not to answer shows `DIRECTOR · LEFT FOR YOU` with its reason; a draft still waiting, being drafted, sending, sent, dropped or refused shows that state and its reason, with no new button. Once an answer is sent, the issue's card in **Up next** reads `Director answered`, or `Director retried` for a retry.
- **Edit** on a drafted answer opens the card's peek with the whole answer in a text field, and **Send edited answer** and **Cancel** in place of the foot's buttons. **Cancel** puts the draft back as it was. **Send edited answer** stays disabled while the field is empty or says the same as the draft. It posts your text on the issue through the project's own GitHub connection, with the line "Edited and sent by a person from <machine name>." and none of the learnings the draft cited, sets the issue back to `factory:ready`, and the next run reads your text and that line. Text the same as the draft is sent as the draft. A text that is empty or longer than 20,000 characters is refused and nothing is posted. When the machine that acts for the project runs an older Foundry, an edited answer is refused and nothing is posted: the message names that machine, and you send the draft as it stands or update it. Once the edited answer is sent, the peek asks **Add a learning from this correction?** with an empty field. The learning is your own words: nothing is filled in for you, and only you write learnings. **Add learning** adds it to the project's learnings in Settings → Director and says `Learning N added`. **Skip**, closing the peek, or an empty field adds nothing. A learning you typed and did not add is there when you open the peek again. The question comes once, in the browser that sent the answer, and never after **Send answer**.
- When **Stuck on a fault that is not the run's** is **Draft** in Settings → Director, the Director drafts a retry for a stuck run whose fault is not its own: a server error from the model, or a required check that is failing on the default branch too. A drafted retry, with its **Retry** and **Leave**, shows only when the factory marks the run retryable, as for the card's own **Retry**. The card shows it under the stuck reason, headed `DIRECTOR · RETRY DRAFT`, with the reason the Director will post. **Retry** takes the place of the card's own **Retry**: it posts that reason on the issue through the project's own GitHub connection and sets the issue back to `factory:ready`, and a line under the buttons then says "Retry sent. The Director posts the reason on the issue and sets factory:ready." **Changes** stays when the card has it, and **Leave** hides the draft: the card is then as it was before, and its **Retry** moves the issue back to `factory:ready` with no comment. The card's peek shows the reason, one row for each failing check with the default branch commit it fails on, and `comments on #N, sets factory:ready`, with **Retry** and **Leave** in its foot and no **Edit**. With no retry draft, or one in any other state, the card keeps its own **Retry**. On a run the factory does not mark retryable, the card and its peek show no drafted retry and no **Retry**, and Foundry refuses to send it. A retry draft in any other state still shows its state and its reason, with no new button.
- When **Stuck on a fault that is not the run's** is **Send**, the Director sends the retry itself: it posts the reason on the issue through the project's own GitHub connection, with the line "No person sent this.", and sets the issue back to `factory:ready`, and no card asks you. A retry for a required check that is failing on the default branch too is held until every check it names passes on the default branch's head. While it is held, the card shows it under the stuck reason, headed `DIRECTOR · RETRY HELD`, with the line "Waits for `<check>` to pass on `<default branch>`." in plain text, with **Retry** and **Leave**. The factory reads the checks again on each pass, and once they pass it checks the retry and the run again before it sends. **Retry** sends the held retry at once, as a drafted one, and **Leave** declines it: the card is then as it was before. Turning **Run the Director** off, or setting **Stuck** to **Draft** or **Off**, while a retry is held makes it a drafted retry, headed `DIRECTOR · RETRY DRAFT`.
- A factory run whose keyboard you hold sits here while you work in it, with **Open**, and returns to its column once you hand it back.

Everything else that needs a person is a fleet alert. An alert about a terminal or a run joins that card. Any other alert is a card of its own, headed by the project's face, or the machine's name, then `project`, `machine` or `fleet`, and **#N** when it names an issue, which opens it, with a title, what happened and its buttons:

- **Factory idle** and **Foreign claim** have **Open Settings**, which opens Settings → Factory.
- **Gate could not run** names the step that failed and when the factory tries again. It has **Open** when the item or its run's card has a terminal.
- **Director's token is missing** joins a factory run whose ruling has waited 30 minutes or more for the token of the project's Director login on the acting coordinator, and reads `Waiting: the Director's token is not set on <machine>`. The 30 minutes count from when the wait began. The factory also posts that sentence once as a comment on the issue, under its own login. The run is not stuck: its issue keeps `factory:building`, and the ruling is asked once the coordinator holds the token. **Open Settings** opens Settings → Machines, where you set the token. The item goes once the ruling is asked.
- **GitHub App cannot stop CI runs** stands for a project that sets `gate_in_ci` and whose GitHub App may not write to Actions. It reads `<app> may not write to Actions on <owner>/<repo>`, and it has no button, because the fix is on GitHub: set the App's repository permission **Actions** to **Read and write**, then have the owner of the installation accept the change. Until then, the CI runs of a commit the factory sent back run to their end instead of being cancelled. Once the change is accepted, the item can take up to an hour to clear. See [A GitHub App key](../install.md#a-github-app-key).
- **Machine offline**, **Disk low**, **Update refused**, **Gateway unhealthy**, **Gateway refuses session keys** and **Sessions use the static gateway key** have **Open Settings**, which opens the machine's page or category in Settings.
- **Claude Code logged out** has **Open Settings**, which opens Settings → AI accounts, where you sign in to Claude.
- **Cleanup failed** stands while a machine has at least one folder that Foundry has tried three times or more to delete and could not. It reads `Cleanup failed on <machine>`, with how many folders there are, and every machine shows it. Foundry tries each folder again by itself, and the alert goes once they are deleted. A deletion that only takes long does not raise it. **Open Storage** opens the machine's [Storage page](machines.md#storage), whose cleanup log says why each one failed.
- **Gateway refuses session keys** stands while the last session key a machine asked its gateway for was not issued. It names the reason and what to do: enroll the machine, enroll it again after a revoke, set its clock right, or read the daemon log and check the gateway. On a machine started with `FOUNDRY_GATEWAY_KEYS=issued-or-static` it also stands after the gateway answers that the machine is revoked when a session ends and its keys are revoked there. It clears at the next key that gateway issues, or after a revoke at the next key asked for since, and does not show while the machine uses another gateway or none.
- **Sessions use the static gateway key** stands while a session or a review round on the machine uses the static key and not one issued to it: "a key in a session's environment can be copied and spends the whole pool until it is replaced everywhere". It clears when the last such session or round ends. A machine started with `FOUNDRY_GATEWAY_KEYS=issued-or-static` uses the static key when the gateway refuses it a key for any reason but a revoke. A machine moved from `static` to `issued` or `issued-or-static` shows the item too: a session that started with the static key before the move keeps that key until it ends. In `static` mode, the default, every session that starts uses the static key and the item is not raised. A session started on an issued key before the machine moved to `static` keeps taking issued keys until it ends.
- **Removed machine not revoked at the gateway** is raised by a machine whose gateway pool still lists a machine you removed from the fleet. It names the removed machine and says to revoke it on the gateway, and **Open Settings** opens the page of the machine that raised it. It stays while the gateway cannot be read, and clears at the first reading of the pool that no longer lists the machine. After `foundryd` restarts, or the machine's gateway URL changes, it is not shown until the pool is read again. Only a machine whose `FOUNDRY_GATEWAY_KEYS` is `issued` or `issued-or-static` reads the pool and raises it. On `static`, the default, a machine raises nothing, so on a fleet with only `static` machines no alert does not mean the machine is revoked: check on the gateway. Foundry does not revoke it for you.
- **Scheduled session over its limit** stands for a scheduled session that ran past its **Stop after** time. It names the schedule and the machine, then says what happened:
  - `stopped after 120 minutes; Resume it to carry on`. If Claude had asked a question that nobody answered, it says so: `stopped after 120 minutes while waiting for an answer to a question; Resume it to carry on`.
  - `still running past 120 minutes`, when the schedule is set to **Only tell me**, then `ran past 120 minutes and ended` once it ends.
  - `could not stop it: it is still running`, after three tries. Open its terminal and end it yourself.

  It clears when you **Resume** the session, send it a prompt or archive its workspace.
- **Webhook not delivering** stands on the acting coordinator after three tries in a row to post failed. It says why the last one failed: a status such as `it answered 500`, `it did not answer within 10 seconds`, or `it could not be reached`. Check the **Notification webhook** address on that machine's page in Settings, and that whatever receives it is up. It clears at the next post that is delivered. It is never posted to the webhook itself.
- **Placement waiting**, raised by a task that has waited more than five minutes for a machine, has **Open Machines**.
- **Setting overwritten** has **Open Settings**.

**Claude Code logged out** names a machine that has no gateway whose default login, the one `claude auth login` makes for the user `foundryd` runs as, is logged out or could not be checked, and the item says which. It is not shown while sessions on that machine start on an account signed in from **Settings → AI accounts** whose own login still works. To clear it, sign in there (an account that page already lists as signed out comes back as [AI accounts](settings.md#ai-accounts) says, and while a signed-out account stands first in the order, drag the new one above it), or run `claude auth login` on that machine as the user `foundryd` runs as, or, when the login could not be checked, see the daemon log for why. Foundry checks the default login again within 5 minutes, and the item clears once it holds. The other alerts clear themselves when the cause is gone, except **Setting overwritten**, which stays until you dismiss it.

### Dismiss a card

Every card in **Need you** has **Dismiss**, for what you know about and accept. It asks "Dismiss this permanently?", and nothing is hidden until you click **Dismiss** there. The card then stays away on every machine of your fleet and after a restart. The counts, the browser tab's title and the jump to the next terminal that needs you leave it out, and neither the digest nor the notification webhook tells of it.

What a dismissal covers depends on what the card tells of, and the dialog says which:

- A session that waits, is stuck or failed, on Vims too, a held run and a scheduled start over its limit are dismissed for this one time. When the same session or run needs you again later, that is a new card, and it shows.
- Any other alert, and a workspace with nothing left to do, is dismissed for good. That kind of alert stays hidden for that project, machine or workspace even if its cause clears and comes back, until you **Restore** it. An idle factory also stays hidden when it goes idle for another reason.

An alert of another kind still shows, on the same card too, and so does the same kind on another project or machine.

A dismissed run that waits on you still says so on its terminal's page, where a stuck one keeps **Retry**.

A workspace or a run that still works, or has an open pull request to merge, moves to that column when you dismiss it. Otherwise it leaves the board.

**Dismissed (n)**, under the column's cards, lists the dismissed cards whose cause still holds. **Restore** brings one back. Foundry keeps the newest 256 dismissals of sessions, runs, workspaces and other things that come and go, and forgets those of a project or machine you remove.

Dismissing needs the acting coordinator on this version of Foundry or a later one. Until it is updated, the dialog says so and the card stays.

On the Flow page, a card "N waiting for a machine" at the bottom right lists the tasks you asked Foundry to place that no machine can take yet, each with **Cancel**, or **Dismiss** once its start has failed. Click its heading to fold it. [Let Foundry choose a machine](machines.md#let-foundry-choose-a-machine) explains it.

## Workspaces off the board

A workspace you started leaves the board when no session shows on it, and it has no open pull request or only a draft one: it has no terminals, only shells, or only sessions whose ended terminals you cleared. With an open pull request that is not a draft it stays in **Ready for merge**. A workspace whose sessions have all ended or are idle is not off the board: it waits in **Need you**, or in **Ready for merge** once its branch has an open pull request that is not a draft. Marking a draft pull request ready for review brings the card into **Ready for merge**. The exception is one whose pull request merged with nothing left unpushed: nothing is asked of you, so it leaves the board. One whose pull request merged but which still has commits not on GitHub waits in **Need you**, and so does one with commits pushed to its branch after the merge. Foundry does not count uncommitted changes here, so a workspace with them also leaves the board, and Foundry keeps it rather than archive it. Find a workspace off the board with the jump palette, where its terminal's actions include **Archive**.

Foundry archives a workspace with no session in it by itself once it has been quiet for 24 hours with no running terminal and no open pull request, and only when its branch holds no uncommitted change and no commit that is not on GitHub. A draft pull request is still an open pull request for this archive, so Foundry keeps a workspace that is off the board with a draft pull request. A session you cleared still counts until its record expires, a week after it ended, so such a workspace waits at least that long, and one whose session ended before it was sent a prompt waits for you. A workspace whose pull request merged is archived after an hour. [What Foundry tidies by itself](sessions.md#what-foundry-tidies-by-itself) says more.

## Theme

The sun or moon button on the connection error page switches between dark and light. In the jump palette, **Switch to light theme** or **Switch to dark theme** does the same, and [**Settings → This browser**](settings.md#theme) sets the same choice. Each shows a change made in the others at once. System is the default: Foundry follows the device until you pick Dark or Light. The choice is kept in this browser.

## When the connection drops

Foundry says so on screen in a card at the top right, so you never read a frozen board as a quiet one.

- **Connecting…** When you reopen the page, it shows the fleet this browser saw last, greyed. After a second of waiting, it says "Connecting…" and when it was last seen.
- **Can't reach the daemon at** the address, with "Showing what this browser last saw" and a countdown. The daemon did not answer. States are frozen until it does.
- **Lost the daemon** and how long ago. The link dropped after it had been working. Everything greys and the working glyphs stop moving. Foundry retries by itself, with a countdown such as "Retrying in 5 s", and **Try now** retries at once.
- **Back after** a time. Once the link returns, this line shows briefly. When the daemon itself restarted, it has to hear from the other machines and the factory again, usually for a second or two. The line names who it waits for, and the board keeps what they last said. **Everything is live again** shows once they have all answered. A machine that has not answered after 20 seconds is offline, and the line says it **did not come back**. A project's factory that has not answered by then is named too, as one that **did not report**.

If the page has never heard from the daemon and remembers nothing, it fills with **Can't reach the daemon**, the address it tried, how many times and when the next try is, and a **Try now** button. That is not an empty fleet. Terminals keep running on their machine. Check that the daemon is running there. See [Installing foundryd](../install.md).

## On a narrow screen

On a phone, the columns sit side by side; see [On a phone](#on-a-phone).

![The Flow board on a phone: the slots strip, the Need you column with its cards, and the bottom bar with Flow, Machines and Settings](images/board-narrow.png)

- The slots strip shows the slots in use as a row of small bars, without the machines. Under it, a strip counts each column (**Need you**, **Merge**, **Up next**, **Building**, **Gate**); tap one to go to that column. A count that could not be read shows `!`.
- **Up next** leaves out the issues that wait on other issues. A dashed row, such as **3 blocked** "waiting on other issues", at its end opens a **Blocked** view that lists [what holds work back](#what-holds-work-back): each issue others wait for, where it is now, and the issues behind it under `AFTER #N`. Tap the first to go to its card, or one behind it to open it on GitHub. The back arrow, or the browser's Back, returns to the board.
- A bar at the bottom has **Flow**, **Machines** and **Settings**, and the page you are on is marked. **Flow** carries the count of cards in **Need you**, **Machines** a red dot while a machine is offline, and **Settings** a dot while a release or an agent CLI update is waiting. The bar hides while a terminal is open.
- Tap a card to peek at it. The peek covers the board.
- Toasts appear at the top.
- Open a terminal from a card, from the jump palette, or with **Jump to** in its header. See [On a phone](sessions.md#on-a-phone).
