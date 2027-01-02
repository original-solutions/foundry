# Machines

The machines view shows every machine in your fleet as a card: whether it is online, how busy it is, and what runs on it. You change nothing about a machine here. Adding, renaming, limiting, updating and removing a machine are all in [Settings](settings.md#machines). See [Change a machine](#change-a-machine).

Open the machines view from **Machines** in the top bar, on every page, or from the **Machines** tab of the bottom bar on a phone. It has its own URL, `/machines`. You can also pick **Machines** in the jump palette.

![The machines view with a card for each machine: its marks, such as Coordinator and This machine, its version, limits and coordinator order, New task here, its terminals by state, a line such as 3 workspaces · 3 sessions and Open the Flow board](images/machines-overview.png)

## Read a machine's card

Each card holds:

- **Name and status.** A green dot and `online`, with how long ago the page last heard from the machine, such as `heard 4 s ago`. Or a red dot and `offline`. **This machine** marks the machine whose page you are on. **Coordinator** marks the machine that holds the coordinator role now: every change to the fleet's shared settings goes through it. **Paused** marks a machine whose **Take new work** switch is off in Settings, or whose session limit is 0: Foundry places no new runs there. See [Pause a machine](settings.md#pause-a-machine). **Settings**, at the right, opens the machine's page in Settings. Under the name is the machine's id.
- **Version, limits and order.** The version the machine runs, with any release waiting on it, such as `Version 0.9.0 · v0.9.1 waiting`. Its limits, such as `At most 3 sessions · load 1.5 per core · 10 GB disk free`, or **No limits**. With two or more machines, its place in the coordinator order, such as `Coordinator order 1 of 2`.
- **Compiles that wait for memory.** A line such as `2 compiles wait for memory`: that many Rust compiles on the machine are held until enough memory is free. Nothing shows when none wait. Once one has waited for a minute, the machine takes no new factory issue and no scheduled run that names no machine, until the wait is over. Only a Linux machine holds compiles. See [A Rust compile that waits for memory](sessions.md#a-rust-compile-that-waits-for-memory) and [Limits](#limits).
- **Load per core.** The big number is the machine's load divided by its cores. It turns amber from 0.70 and red at 1.00 or more. The graph under it covers the last ten minutes, or the time since you opened the page if that is shorter, and the dashed line is 1.00. The page draws what it has seen since it opened, so a fresh page starts with a short line.
- **Memory free**, **Disk free** and **Sessions.** Free memory has its own small graph. **Sessions** counts the sessions running on the machine, without those of a [built-in review](factory.md), which count toward no session limit.
- **What fills the disk.** A bar in six parts: **Worktrees**, **Build files**, **Project clones**, **Foundry**, **Other** and **Free**, each named with its size under the bar. Under that is how old the numbers are, such as `Measured 24 min ago`, and **Storage**, which opens the machine's [Storage page](#storage). Foundry measures a disk five minutes after it starts and then about once an hour, and this page asks each online machine for its newest numbers when you open it and every ten minutes after. Before the first measurement the card reads `Not measured yet`. When the newest read fails, the card says why and keeps the numbers it had. When the parts do not add up to the disk, **Other** reads `not known`, and the card shows the sizes with no bar. An offline machine has no bar. A machine on an older Foundry reads `Update this machine to see its storage.`
- **Terminals by state.** A bar and a count for each state: needs you, working, ready and so on, most urgent first.
- **Room for the next task.** **Foundry's pick** if a task Foundry places would go to this machine now (shown with two or more machines), **Has room** if it is online and under its limits, **Full** with the limits it is at or over, such as `load 1.8 over limit 1.5`, or **Paused** and `takes no new work` if its **Take new work** switch is off. **New task here** opens the New task box set to this machine.
- **Workspaces.** A line such as `2 workspaces · 3 sessions`, and under it **Open the Flow board**, which opens the Flow board.

The cards follow the coordinator order, then any machine not in it yet.

A machine that goes offline keeps its card, greyed, with the numbers it last reported. Its terminals count as unreachable until the machine is heard from again. A red box on the card says why, such as `Last try, 2 s ago:` and the error the last attempt met. **Check now** tries the machine at once. The box says `Reached studio just now. It shows online once it sends its records.` or `Still not reached.` The page asks again every five seconds. A machine that has sent no numbers yet shows **No sample yet**.

If your browser loses its link to the daemon, a notice at the top says the numbers are the last this page saw.

## Storage

**Storage** on a card opens that machine's own page, at `/machines/<id>/storage`. On a phone, **Storage** on the machine's page under [Settings → Machines](settings.md#a-machines-page) opens it too. It shows what takes the space on its disk, why each workspace is still there, and which workspaces' worktrees and build files Foundry deleted. You delete nothing from this page. To remove a workspace, archive it on the Flow board.

- **Disk.** The same bar, sizes and age as the card. When Foundry could not open some folders, it says how many, such as `3 folders could not be read.`
- **Workspaces.** The workspaces on this machine, largest first, each with its project, the size of its worktree, of its build files, and both together. A name opens the workspace's newest open terminal, and is plain text when it has none. **Large build files** marks a workspace in use with 20 GB or more of build files. A workspace made since the last measurement reads `Not measured yet`. **Why it is here** says why Foundry has not removed it:
  - `Factory workspace: the factory archives it`
  - `In use`: a terminal in it is busy.
  - `Kept:` and a reason, such as `Kept: pull request open` or `Kept: no merged pull request`: why the last cleanup left it.
  - `Quiet`: nothing is running in it, and no cleanup has looked at it yet.
- **Unclaimed in worktrees.** What is in Foundry's worktrees folder that no workspace uses. Foundry removes a git worktree here only at a start, and only when it holds no work. That removal gets no row in the cleanup log. It never deletes anything else here. The section is hidden when there is nothing in it.
- **Outside Foundry.** On Linux, the folders over 1 GB in the home of the user Foundry runs as. Foundry never deletes these. The section is hidden when there are none.
- **Cleanup log.** How much space was freed in the last 7 days, then one row for each workspace's worktree or build files that Foundry deleted or is deleting. Rows still being deleted, or that failed, come first. The rest follow, newest first, and **Show older** brings the next 100. A row stays for 90 days after its deletion ends.

A log row gives the time, the project and workspace, what was deleted, why, and how it went. A row from another day has its date too:

- `14:20 · foundry / fix-login · worktree · merged, quiet for 1 hour · freed about 11.3 GB`
- `14:20 · foundry / fix-login · build files · quiet for 12 hours · deleting`
- `14:20 · foundry / fix-login · worktree · archived by hand · failed 3 times: Permission denied · trying again`

Foundry tries a failed folder again by itself. After three failed tries, **Cleanup failed** shows in [Need you](board.md), and its **Open Storage** opens this page. `size not known` means the folder is gone, but Foundry could not size it first or did not see its deletion end, as after a restart.

While the page is open it reads both the disk and the log again every 30 seconds, and keeps the older rows you have shown. An offline machine's page reads `studio is offline. Its storage shows when it is back.` One on an older Foundry reads `studio runs an older Foundry. Update it to see its storage.`

## Vims pool

While a project is switched to Vims in [Settings → Projects](settings.md#projects), a card headed **Vims** with a **Pool** tag follows the machine cards. Vims is not a machine of the fleet. Its card counts the vCPU that every Vims project's workspaces use against the account's limit, which you set in [Settings → Vims](settings.md#vims).

- **Vims has room** or **Vims full**, and `6 of 8 vCPU in use` with a bar under it. A workspace counts while it is `running` or its state is `unknown`.
- A list of what is waiting on Vims, such as a run waiting for a free slot, when there is one.
- One row for each workspace: its name, its power state (`running`, `paused`, `asleep`, `stopped` or `unknown`), its project, its role, its vCPU, and when it was made.
- `3 workspaces · 2 sessions` at the foot.

When the card cannot count everything, it says so beside the chip instead of **Vims has room**: a project it has no status from yet, a project with no lease holder heard from, a project whose runs are not listed yet, a workspace with no vCPU known, or `Vims cannot be reached, so these counts may be out of date`. With no workspaces it says **No workspaces on Vims**.

## Utilisation

Under the cards, **Utilisation** shows how busy each machine has been over a range: **1 day**, **7 days**, **30 days** or **90 days**. It opens on the range you picked last in this browser, or 7 days until you pick one.

It is one table, with a row for the fleet and a row for each machine. Each column is named in the head:

- **CPU.** A chart of the machine's CPU: its average as a line, under a band up to its peak.
- **avg** and **peak.** The CPU average and the CPU peak over the range.
- **Memory.** A chart of its memory in use, and **avg**, its average over the range.

![The Utilisation table over 7 days: a Fleet row and a studio row, each with its CPU chart, its average and peak, and its memory chart, with a line through every chart and the head naming the moment](images/machines-utilisation.png)

Every chart runs from 0 to 100%, with 50% marked, and the range's times run along the bottom. Point at any chart and every row shows that moment: the head names it, and every row's numbers become that bucket's. The fleet's peak is its busiest bucket. While you point at a moment, the fleet row has no peak and shows `–`.

Each machine records its own CPU and memory once a minute and keeps 90 days of them. The history stays on that machine, and the page asks each one for its own.

The page keeps each machine's last answer for each range in this browser, so the table shows at once and reads again behind it, with **Updating…** beside the title. A row shows as soon as its machine answers, so one slow machine leaves only its own row saying **Loading…**. A machine that cannot be read says so in its row instead of showing its old numbers, and the fleet row then says how many machines it counts, such as `1 of 2 machines`. A machine on a Foundry too old to keep its usage says to update it. The table reads every machine again every five minutes.

## Let Foundry choose a machine

When the fleet has more than one machine, the New task box has an **on** menu: **this machine**, **let Foundry choose**, a machine by name, or **Vims** when it is offered, as [The first-run screen](getting-started.md#the-first-run-screen) says. An offline machine is listed but cannot be picked. With **let Foundry choose**, Foundry picks the online machine under all its limits with the lowest load per core. Fewer sessions breaks a tie.

With more than one machine, the top of the machines view tells you where such a task would go now, for example `studio takes the next task`, and how many machines have room. If none has, it says **No machine has room** and lists why each was passed over. It works from each machine's last numbers, so a task already on its way to a machine can still change the pick.

If no machine qualifies, the task waits. A card headed **N waiting for a machine** appears at the bottom right of the Flow page, the first-run screen included. Click its heading to fold it to its count, and again to open it. Each waiting task lists why every machine was passed over, for example `old-mini: offline`, `trilogy-mac: load 1.8 over limit 1.0` or `foundry-w3: no bold-ux-loop skill`, and how long it has waited. Foundry tries again every second, so the task starts within a few seconds of a machine qualifying. Click **Cancel** to drop a waiting task. If the start fails, the card says why and shows **Dismiss** instead. A task that waits more than five minutes also raises a card in the Flow board's **Need you** column, such as `fix-login has waited 6 minutes for a machine`, with **Open Machines**.

A task whose words start with a skill command, `/<name>` where `<name>` is a skill in some machine's skills hub ([Settings → Skills](settings.md)), goes only to a machine whose hub holds that skill. Foundry passes over every other machine with the reason `<machine>: no <name> skill`, and a scheduled run is placed the same way. In the New task box, the skill suggestions follow the **on** menu: every machine's skills with **let Foundry choose**, the machine's own with a machine by name, and this machine's with **this machine** or **Vims**. If you pick a machine whose hub lacks the skill, **Start** stays off and the box says `foundry-w3 has no bold-ux-loop skill. Pick a machine that has it, or let Foundry choose.` A command that is no machine's skill, such as `/code-review` or `/loop`, is never checked.

Only the machine you started the task from holds the waiting list, so only its page shows the card. If that machine's daemon stops, the waiting tasks are dropped.

## Limits

A machine's limits are the most it should take on: its sessions, its load per core and its free disk. Its card shows them, and says **Full** when it is at or over one. They are the fleet's limits, or the machine's own where it has one. [Set limits for every machine](settings.md#set-limits-for-every-machine) and [Set a machine's limits](settings.md#set-a-machines-limits) say how to change them.

A machine at or over a limit is skipped when you let Foundry choose a machine for a new task. If you pick the machine yourself, the task still starts, and the New task box tells you so.

A machine where a compile has waited 60 seconds or more for memory is skipped too, even with no limits set, but only for a new factory issue and for a scheduled run that names no machine. The reason reads `studio: 2 compiles wait for memory`, and the issue or run starts once the wait is over or another machine has room. Work on a run that already exists, such as a review or a resume, still goes there, and so does a task you start. [A Rust compile that waits for memory](sessions.md#a-rust-compile-that-waits-for-memory) says which compiles wait.

A session limit of 0 pauses the machine, and so does turning off **Take new work** on its page in Settings. Its card then says **Paused**. [Pause a machine](settings.md#pause-a-machine) says how the two differ, and how to resume it.

![The New task box after Start, with a warning that studio is over its limits: sessions 4 over limit 3](images/machines-over-limits.png)

## A machine with no gateway

A machine can run with no gateway. It then runs Claude Code or Codex on the account each start chose from **Settings → AI accounts**. The account is chosen the same way for tasks you start by hand and for factory runs. A Codex session runs that way on every machine, because Codex never uses the gateway. An Antigravity session never uses it either: it runs on [the Google account signed in on that machine](settings.md#antigravity). Nor does a Grok session: it runs on the [Grok account](settings.md#grok) its start chose. A start whose account is not signed in and ready on that machine is refused with the reason. While the machine's default login (the one `claude auth login` makes for the user that runs `foundryd`) is logged out or could not be checked, the machine raises an item in the Flow board's **Need you** column that names that login, with **Open Settings**. The item is not shown while sessions there start on another account that is **Ready** or **At limit** and whose own login still works, such as one signed in from **Settings → AI accounts**. [Before you install](../install.md#before-you-install) says how to set this up and sign in. A machine's gateway is turned on and off under **Kept on this machine** on its page in Settings: see [Route a machine through a gateway](settings.md#route-a-machine-through-a-gateway).

## Change a machine

Everything you change about a machine is in Settings:

- [Add a machine](settings.md#add-a-machine) to the fleet.
- [Rename a machine](settings.md#rename-a-machine).
- [Set limits for every machine](settings.md#set-limits-for-every-machine), or [for one machine](settings.md#set-a-machines-limits).
- [Change the coordinator order](settings.md#change-the-coordinator-order).
- [Install a waiting release](settings.md#install-a-waiting-release).
- [Remove a machine](settings.md#remove-a-machine) from the fleet.
