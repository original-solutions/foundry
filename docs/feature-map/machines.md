# Machines

A user checks every machine of the fleet at `/machines`: whether it is online, its load, memory, disk and limits, what fills its disk, its terminals by state and its utilisation. From a card they can start a task on that machine, open the Flow board, or open the machine's Storage page at `/machines/<id>/storage`, which lists its workspaces by size and logs the worktrees and build files of workspaces that Foundry deleted.

Source: web/src/Machines.tsx, web/src/MachineRoom.tsx, web/src/Utilisation.tsx, web/src/VimsPool.tsx, web/src/vimsUse.ts, web/src/fleet.ts, web/src/machineApi.ts, web/src/samples.ts, web/src/DiskBar.tsx, web/src/MachineStorage.tsx, web/src/diskStorage.ts

## Sub-features

- **Machine card**: article `<machine>` with its name, marks `This machine`, `Coordinator` and `Paused` (`Take new work` off, or session limit 0), `online · heard …`, link `Settings`, id, `Version <n>` (or `Version unknown`, with `· <release> waiting` when a release is waiting), limits or `No limits`, `Coordinator order N of M` (two or more machines), meter `Load per core`, `Memory free`, `Disk free`, `Sessions` (or `No sample yet` before the first sample) and list `Terminals by state`.
- **Disk bar**: on each card, img `Disk by what fills it` over list `What fills the disk` (`Worktrees`, `Build files`, `Project clones`, `Foundry`, `Other`, `Free`, each with its size), then `Measured <n> min ago` and link `Storage`. The card reads `Not measured yet` before the first measurement. When `Other` is `not known` the list shows and the bar does not. An older machine reads `Update this machine to see its storage.`, and an offline one shows only the link.
- **Storage page**: heading `Storage on <machine>` over regions `Disk`, `Workspaces` (table `Workspaces by size`, columnheaders `Project`, `Workspace`, `Worktree`, `Build files`, `Total`, `Why it is here`), `Unclaimed in worktrees` and `Outside Foundry` (each hidden when empty) and `Cleanup log`. A workspace's name links to its newest open terminal and is plain text when it has none. `Large build files` marks a workspace in use with 20 GB or more of them. An offline or older machine shows one sentence that says so instead.
- **Cleanup log**: `About <size> freed in the last 7 days`, then one line for each workspace's worktree or build files deleted or being deleted, those not done first (an unclaimed worktree removed at a start gets no line), and button `Show older`. The page reads itself again every 30 seconds.
- **Room**: a chip reading `Has room`, `Foundry's pick` (several machines, and this one takes the next task), `Full` with the limits it is over, or `Paused` with `takes no new work` when the machine is in the fleet's paused set (a session limit of 0 shows `Full` instead). An offline or unknown machine shows no chip. When the page cannot read which machine this is, or which machines have room, an alert says `Could not read which machine this is: <reason>.` or `Could not read which machines have room: <reason>.`
- **New task here**: button `New task here on <machine>` opens dialog `New task` aimed at that machine.
- **Workspaces line**: text such as `1 workspace · 1 session` counts the machine's workspaces and sessions, and link `Open the Flow board` under it opens `/`. The board is not filtered to the machine.
- **Settings link**: link `Settings` on the card opens `/settings/machines/<id>`.
- **Utilisation**: region `Utilisation` with table `Utilisation by machine` (rows `Fleet` and one per machine, columnheaders `CPU average`, `CPU peak`, `Memory average`) over group `Range` (`1 day`, `7 days`, `30 days`, `90 days`). It notes that Vims sessions are not counted. Pointing at a chart shows that moment in every row, and a machine that cannot be read says so in its row. Each machine's name has its full text as a tooltip. On a narrow axis the time labels drop the quarter marks, then the middle one, then the start, so `now` always shows and no two overlap.
- **Offline card**: a greyed card with the last known numbers, the line `N terminals unreachable until it is heard from`, a `Last try, … : <why>` line and button `Check now`. After a check it reads `Reached <machine> just now. It shows online once it sends its records.` or `Still not reached.`
- **Next task**: with a second listed machine, region `Next task` reads `<machine> takes the next task` and `N of M machines have room`, or `No machine has room` with list `Why each machine was passed over`.
- **Vims pool**: article `Vims` with chip `Vims has room` or `Vims full`, counting the vCPU Vims workspaces use (`Vims has room` is hidden while the count is partial). It shows only when a project is on Vims or a manual Vims workspace exists.
- **Disconnected notice**: when the browser loses the daemon, status `Disconnected from the daemon: these are the last numbers this page saw, until it reconnects.` shows above the cards.

## How to get to it (user POV)

- Link `Machines` in navigation `Foundry` (the top bar). On a phone, tab `Machines` in the bottom bar.
- Button `Jump to`, then `Machines` in its `Views` row.
- URL `/machines`.
- The Storage page: link `Storage` on a card, on a phone also link `Storage` in list `This machine` on the machine's page under Settings → Machines ([settings-machines.md](settings-machines.md)), or URL `/machines/<id>/storage`. On `Cleanup failed` in Need you, link `Open Storage`.

## Driving it

Preconditions:

- The app from the README's `Run the app`, with no `fm-machines-*` workspace.

- **Machine card.** Click link `Machines` in navigation `Foundry`. Heading `Machines` shows, and article `fm-machine` shows `This machine`, `online`, `· heard <n> s ago`, `Version <n>` (`Version 0.31.0` here, not `Version unknown`), `No limits`, meter `Load per core`, `Memory free`, `Disk free`, `Sessions` `0`, text `0 workspaces · 0 sessions` and link `Open the Flow board`.
- **Room.** Article `fm-machine` shows the chip `Has room` and button `New task here on fm-machine`.
- **New task here.** Click button `New task here on fm-machine`. Dialog `New task` reads `on this machine`. Fill textbox `What should Claude work on?` with `fm-machines-task` and click `Start`. Click link `Machines` again. The card's list `Terminals by state` has `1 ready` and its line reads `1 workspace · 1 session`.
- **Workspaces line.** Click link `Open the Flow board` in article `fm-machine`. The URL is `/`, and the board shows article `fm-machines-task`. Go back.
- **Settings link.** On `/machines`, click link `Settings` in article `fm-machine`. The URL is `/settings/machines/<id>`. Go back.
- **Utilisation.** Region `Utilisation` has group `Range` with button `7 days` pressed, and table `Utilisation by machine` with rows `Fleet` and `fm-machine` and columnheaders `CPU average`, `CPU peak` and `Memory average`, each cell a percentage.
- **Persistence.** Click button `30 days` and reload. Button `30 days` is still pressed, and the card still reads `1 workspace · 1 session`.
- **Disk bar.** In the first 5 minutes after the daemon starts, article `fm-machine` reads `Not measured yet` above link `Storage`. After that it shows img `Disk by what fills it`, list `What fills the disk` with six sizes, and `Measured <n> s ago`.
- **Storage page.** Click link `Storage` in article `fm-machine`. The URL is `/machines/<id>/storage` and the heading is `Storage on fm-machine`. Before the first measurement region `Disk` reads `Not measured yet`, table `Workspaces by size` has row `demo` `fm-machines-task` `Not measured yet` `Quiet`, and region `Cleanup log` reads `About 0 GB freed in the last 7 days` and `Nothing deleted yet.` Leave the page open. Within 30 seconds of the measurement the bar, the sizes and `Measured <n> s ago` show with no reload.
- **Cleanup log.** With the Storage page open, archive the workspace with `POST /api/workspaces/<id>/archive` `{}`. Within 30 seconds, with no reload, the log shows `<time> · demo / fm-machines-task · worktree · archived by hand · freed about 1 MB`, and region `Workspaces` reads `No workspaces on this machine.`
- **Unknown machine.** Open `/machines/nope/storage`. The heading is `No machine nope in this fleet`. Click link `Back to Machines`: the URL is `/machines`.
- **Cleanup.** Click button `7 days`. On the Flow board, right-click heading `fm-machines-task` on its card, choose `Archive fm-machines-task…`, then click button `Archive` in dialog `Archive fm-machines-task?`. Back on `/machines`, the card reads `0 workspaces · 0 sessions`.

## Gotchas

- The lone machine is also the coordinator, so its card carries `Coordinator` as well as `This machine`.
- `Next task`, `Foundry's pick`, the coordinator order and the offline card need a second machine, so none show here.
- The top bar also has a `Settings` link while a fleet alert shows, so scope the card's link to article `fm-machine`.
- The card's `Paused` mark and the `Full` chip need limits set in Settings → Machines, and the `Paused` chip needs switch `Take new work` turned off there, which sends `POST /api/machines/<id>/pause` `{"paused":true}`. `launch.sh` sets neither, so the card reads `No limits`.
- The Vims pool card needs a project on Vims or a manual Vims workspace. The disconnected notice needs the browser to lose the daemon. Neither was driven here.
- The daemon first measures the disk 5 minutes after it starts, then an hour after the last measurement ended.
- The disk bar and Storage page steps were driven on a workspace made with `POST /api/workspaces` `{"project":"<id>","name":"fm-machines-task","base":"main"}`, which has no terminal, so its name is plain text and its reason is `Quiet`. The `Cleanup` step finds nothing to archive after the `Cleanup log` step.
- `Large build files`, `Unclaimed in worktrees`, `Outside Foundry`, `Show older`, a failed row, and the offline and older machines need a second machine, a fault or a full disk. None was driven here.
- Utilisation reads the host's own CPU and memory history, so its numbers vary run to run. Check the shape, not the values.
- The card's `New task here` button is named `New task here on <machine>`.
- The range choice is kept in this browser.
- The page has no controls to add, limit, pause or remove a machine. Those are in Settings → Machines.
