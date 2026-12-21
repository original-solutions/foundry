# Settings: Schedules

A user lists every scheduled task of the fleet at `/settings/schedules`, then pauses, resumes, runs now, edits or removes each one. Schedules are made in the New task dialog, which this page opens already set to repeat.

Source: web/src/SettingsSchedules.tsx, web/src/ScheduleEdit.tsx, web/src/ScheduleWeek.tsx, web/src/weekOfSchedules.ts, web/src/ScheduleFields.tsx, web/src/scheduleApi.ts

## Sub-features

- **Add a schedule**: in dialog `New task`, combobox `Repeat` (`Don't repeat`, `Every day`, `Weekdays`, `Every week`), with combobox `Day` (weekly only) and the field labelled `Time`; the submit button reads `Schedule`. Button `Add a schedule` beside heading `Schedules` opens that dialog with `Every day` at `09:00`.
- **Schedule list**: one list item per schedule, named by the first line of its task, with project, `<when> · <zone> · <model>`, then `· <effort>` when the schedule has one, `Next run …` or `Paused`, and `Last fired …` or `Never fired`.
- **The week**: region `The week` above the list, with group `When each schedule runs, Monday to Sunday`: one line per day, Monday first, and a dot per run time (`title` names day, time and schedules; a count when several share a minute; hollow when paused). It reads `<n> runs a week`, `· <n> paused`, `Next run …` with a ring on that dot, `Busiest <day> <time> · <n> start together` when running schedules share a minute, and `Times in <zone>` or `Each at its own zone's time: …`. Hovering or focusing a row lights its dots (`data-lit`); hovering a dot lights its rows. Sticky at 640px and wider. Hidden with no schedule whose project is listed.
- **Add from the week**: each day's line is button `Add a schedule on <Monday…Sunday>`; the week reads `Pick a spot on a day to add a schedule there.` Pointing at a line shows `+ <Day> <HH:MM>` (the quarter hour under the pointer; `09:00` when the line is reached by Tab). Clicking or tapping it opens dialog `New task` with `Every week`, that day and that time; Enter on a focused line opens it at `09:00`. A dot takes no click.
- **Empty list**: `No schedules. Choose Repeat in New task to add one.`
- **Category summary**: the `Schedules` entry in the settings list reads `None`, `1 schedule` or `2 schedules · 1 paused`.
- **Pause and Resume**: button `Pause <task>` stops the schedule starting runs; it then reads `Resume <task>` and the row shows `Paused`.
- **Run now**: button `Run now <task>` asks `Do you want to choose the machine to run on or let Foundry choose?` with `Let Foundry choose`, `Choose a machine` and `Cancel`; `Choose a machine` shows combobox `Machine` and button `Run`. The row then says `Started`, with link `Open its session` to the run's terminal once its session is in the fleet, or `Waiting for a machine with room`. `Escape` closes the question. The run starts with the schedule's model and effort, under New task's rules for which machines take an effort; a stored effort that is not a known one is left out.
- **Edit**: button `Edit <task>`, between `Pause`/`Resume` and `Remove`, replaces the row's text and buttons with a form: textbox `Task` (the whole prompt), combobox `Repeat` (`Every day`, `Weekdays`, `Every week`), combobox `Day` (weekly only, `Mon` by default), the field labelled `Time` followed by the schedule's own zone, button `Model <model>` (the model picker, with a chevron), combobox `Effort`, and buttons `Cancel` and `Save`. `Effort` starts at the schedule's effort, or at Settings → AI accounts' default effort when the schedule has none. `Save` is off while the task or model is blank, the time is not `HH:MM`, a save is pending, or nothing differs; it sends `POST /api/schedules/{id}/change` with `{model, prompt, when}`, plus `effort` only when it was changed, so a schedule with no effort keeps none. `Escape` inside the open model picker closes only the picker. The form then closes and the same row shows the new first line, `<when> · <zone>` and `Next run`, keeping its `Last fired`. A refusal keeps the form and shows the API's message as the row's alert. `Cancel`, or `Escape` while no save is pending, closes it unchanged.
- **Remove**: button `Remove <task>` swaps to `Cancel` and `Remove schedule`; confirming deletes the schedule for every machine.
- **Project removed row**: a schedule whose project is gone shows `project removed` and `—`, with only `Remove` (no `Edit`).
- **Locked by an older coordinator**: when the acting coordinator speaks a protocol older than `SCHEDULES_SINCE`, `Add a schedule`, adding from the week, `Pause`, `Resume`, `Edit` and `Remove` are disabled, and the page and each row read `A schedule can be edited once the acting coordinator speaks protocol <n>`. `Run now` still works.
- **Fires on schedule**: at its time the daemon starts one run in a fresh workspace named `<name>-<YYMMDD>-<HHMM>`, and `Last fired` fills in.

## How to get to it (user POV)

- Link `Settings` in the top bar, then `Schedules` in the settings list.
- Button `Jump to`, then the Settings entry for Schedules.
- URL `/settings/schedules`.
- To add one: button `New task` in the top bar, then combobox `Repeat`. The empty list also points there.

## Driving it

Preconditions:

- The app from the README's `Run the app`, with project `demo`, machine `fm-machine`, and no schedule or `fm-settings-schedules-*` workspace.
- Scope top-bar controls to role `banner`.

- **Empty list.** Open `/settings/schedules`. Heading `Schedules` shows `No schedules. Choose Repeat in New task to add one.`, and the settings list's `Schedules` entry reads `None`.
- **Add a schedule.** Click button `New task` in banner. In dialog `New task`, fill the task textbox `What should Claude work on?` with `fm-settings-schedules-add`, choose `Weekdays` in combobox `Repeat`. Textbox `Time` shows `09:00` and the browser's zone; set it to `23:59`. The dialog reads `Runs on any machine with room` and the submit button reads `Schedule`. Click `Schedule`. Status reads `Scheduled. Next run <day> <date>, 23:59.` Click button `Close`.
- **Schedule list.** Open `/settings/schedules`. List item `fm-settings-schedules-add` shows `demo`, `Weekdays at 23:59`, the zone, `opus · high`, `Next run …, 23:59`, `Never fired`, and buttons `Run now fm-settings-schedules-add`, `Pause fm-settings-schedules-add` and `Remove fm-settings-schedules-add`. The `Schedules` entry reads `1 schedule`.
- **The week.** With `fm-settings-schedules-add` listed, region `The week` shows a dot on Monday to Friday at 23:59 and reads `5 runs a week`, `Next run …, 23:59` and `Times in <the browser's zone>`. Hover the list item: its five dots light. Pause it: the dots go hollow and the week reads `0 runs a week · 1 paused`; Resume it.
- **Add from the week.** Point at Wednesday's line just past 14 (`Add a schedule on Wednesday`): it reads `+ Wed 14:15` (or the quarter hour under the pointer). Click. Dialog `New task` shows `Every week`, Day `Wed`, Time `14:15` and `Runs on any machine with room`, with the task box focused. Fill it with `fm-settings-schedules-week` and click `Schedule`: status reads `Scheduled. Next run Wed <date>, 14:15.` Click `Close`: a dot shows on Wednesday at 14:15. Click button `Add a schedule`: the dialog opens with `Every day` and `09:00`; press Escape. Remove `fm-settings-schedules-week`.
- **Pause and Resume.** Click `Pause fm-settings-schedules-add`. The button becomes `Resume fm-settings-schedules-add`, the row shows `Paused` in place of `Next run`, and the summary reads `1 schedule · 1 paused`. Click `Resume …`. `Next run …` returns and the summary reads `1 schedule`.
- **Run now.** Click `Run now fm-settings-schedules-add`. The question appears with `Let Foundry choose`, `Choose a machine` and `Cancel`. Click `Cancel`; nothing starts. Click `Run now …` again, then `Let Foundry choose`. Status `Started` (or `Waiting for a machine with room`) shows on the row, with link `Open its session`. On the board a workspace named `fm-settings-schedules-add-<YYMMDD>-<HHMM>-now` exists (the exact name follows the schedule's workspace name). The row still reads `Never fired` and the same `Next run`.
- **Run now on a chosen machine.** Wait for the next minute, then click `Run now …` and `Choose a machine`. Combobox `Machine` offers only `this machine`, since there is no other machine. Click `Run`. The row shows `Started` again and the board has a second `-now` workspace.
- **Remove.** Click `Remove fm-settings-schedules-add`. Buttons `Cancel` and `Remove schedule` replace the row's buttons. Click `Cancel`; the row is unchanged. Click `Remove …` again, then `Remove schedule`. The row goes and `No schedules. Choose Repeat in New task to add one.` shows.
- **Fires on schedule.** Add a task `fm-settings-schedules-fire` with `Every day` and Time set to two minutes from now. Status reads `Scheduled. Next run <today>, <that time>.` Wait about three minutes in all, then reload `/settings/schedules`. The row reads `Last fired <today>, <that time>`, `Next run` has moved to tomorrow, and the board has workspace `fm-settings-schedules-fire-<YYMMDD>-<HHMM>`.
- **Persistence.** Add a second schedule as in `Add a schedule`, with task `fm-settings-schedules-persist` and `Every week`, day `Tue`, time `23:58`; click `Pause fm-settings-schedules-persist`; reload `/settings/schedules`. The item still shows `Every week on Tue at 23:58`, `Paused` and `Resume …`, and the summary reads `2 schedules · 1 paused` (the `-fire` schedule is still listed).
- **Cleanup.** Click `Remove fm-settings-schedules-persist` then `Remove schedule`. Also remove `fm-settings-schedules-fire`. On the board archive each `fm-settings-schedules-add-…-now` workspace and the `fm-settings-schedules-fire-…` workspace with its button `Archive <name>` and the dialog's `Archive`. No schedule or `fm-settings-schedules-*` workspace remains.

## Gotchas

- Edit changes only the task, repeat, day, time, model and effort. The project, name, base and zone cannot be edited; to change one, remove the schedule and add a new one.
- The row's name is the first non-empty line of the task, not the workspace name. The workspace name is separate and derived from the task.
- Buttons carry the task in their accessible name (`Pause <task>`, `Resume <task>`, `Run now <task>`, `Edit <task>`, `Remove <task>`). Scope to the list item to be safe. The confirm, question and form buttons `Cancel`, `Remove schedule`, `Let Foundry choose`, `Choose a machine`, `Run` and `Save` have bare names.
- `Time` in New task is in the browser's zone, not the daemon's. `Time` in the Edit form is in the schedule's own zone, shown beside it. `Next run` is shown in the schedule's own zone.
- `Next run` from a fresh add is the next 23:59 weekday slot, so it can be today or later. On a weekend it skips to Monday.
- Run now leaves `Next run` and `Last fired` unchanged. `Started` alone is not proof; check the `-now` workspace on the board.
- Run now gives `Waiting for a machine with room` instead of `Started` when `fm-machine` has no room. The fake agent leaves sessions `Ready`, so room is normally free.
- A schedule never fires for a slot at or before its creation, so pick a time at least a minute ahead. The run starts under a minute after the slot.
- The `Run now` question appears inside the row while the row's own buttons stay; `Cancel` closes it without starting anything. Two `Run now` clicks in the same minute would share a `-now` name, so wait for the next minute between them.
- `project removed` and the lone `Remove` need the project removed from Settings → Projects, which would break other areas' preconditions; not driven here.
- `Choose a machine` lists other machines only; a second machine, offline entries and the `Could not read the machines` alert are unreachable with one machine.
- `Pause`, `Resume` and `Remove` apply at once, not through the save bar.
- The model and effort steps follow the code and component tests of #1878; they were not driven on a launched build.
- A schedule whose task starts `/foundry:<name>` is changed once, after the acting coordinator starts and before anything fires, to `/<folder>` when a machine's skills hub holds that skill (by folder name or alias), so its row's first line can change without an edit. A task that matches no hub skill stays.
