# P4: Scheduled tasks

Product: Foundry, a dark software factory that also runs manual sessions.

Status: approved by council 2026-11-30 (claude, gemini and grok approve; sol approved with changes, and its dissent is recorded under Risks), third version with the round 3 notes applied. See [docs/specs/README.md](README.md) for build status. Version 2 closed round 1's gaps: the edit-to-value path, pause and resume, protocol 9's family, slot identity, and the file lists. Version 3 answers round 2:

- the rollout rule gates create only;
- the coordinator gets a wall-clock seam;
- routes mount in `daemon.rs`;
- names are normalised and unique per project, enforced in `breaks`;
- zones come only from the bundled database;
- a removed schedule stays removed.

Built by #584, #585, #586 and #587.

## Why

Some work repeats. A dependency sweep every Monday. A nightly "triage the new issues" pass. A morning summary of what the factory shipped. Today each one needs a person to open New task and type the same prompt again. Foundry already makes a workspace and starts Claude Code in it on whichever machine has room. What it lacks is a clock.

## Goal

A person sets a task to repeat from the New task dialog. At each due time, the fleet makes a fresh workspace for the project and starts a Claude Code session on the task's prompt. No browser needs to be open and nobody needs to be at the keyboard when it runs. What it did is in the next morning's digest, and the digest's reader owns it ([unattended-work.md](unattended-work.md)).

- A schedule lives in the shared settings, so every machine sees it and it survives any one machine sleeping.
- The acting coordinator starts it. A slot runs at most once, except across a split or a failover before replication (see Risks).
- A slot missed while Foundry was down runs once when Foundry is back. Three missed mornings give one run, not three.
- Settings → Schedules lists every schedule, and pauses, resumes or removes one.

Exit criterion: on a two-machine fleet, a schedule set to every day at 09:00 in `Australia/Brisbane` starts one session a day for a week. During that week, the first-priority Mac sleeps over a 09:00 slot that the other machine runs. When the Mac wakes, it starts no second run. Stopping both daemons for a day and then starting them gives one catch-up run.

## Scope

In:

- A `Schedule` shared setting on protocol 9, with edits to create, pause or resume, remove, and record a fired slot.
- An edit that changes a held schedule's model, prompt and time, from `SCHEDULE_CHANGES_SINCE`. Its name, base, zone and project are not editable.
- Three presets, each in the schedule's own IANA time zone:
  - every day at HH:MM;
  - weekdays at HH:MM;
  - every week on a day at HH:MM.
- Routes to create, list, pause and resume, and remove.
- A firing loop on the acting coordinator. It hands each due run to the existing placement queue.
- A Repeat control in the New task dialog and a Settings → Schedules page.

Out:

- Hourly schedules. The three presets give each civil date at most one slot. Hourly breaks that on DST days, and it makes 24 workspaces a day. A later spec can add it with its own fold rule.
- Cron expressions.
- Pinning a schedule to one machine. Placement picks, as it does for "Any machine" today.
- Durable dispatch. A run recorded as fired but lost before its session starts is not retried (see Risks).
- Skipping a run while the last run's session still works. Each run gets its own workspace.
- Marking scheduled workspaces in the sidebar. See [unattended-work.md](unattended-work.md), which marks a scheduled session's record and adds one webhook.
- Notifications. See [unattended-work.md](unattended-work.md), which marks a scheduled session's record and adds one webhook.
- A general toast system.

## Design

### The setting

`foundry-proto` gains `ScheduleId`, a UUID newtype shaped like `ProjectId`, and this struct:

```rust
pub struct Schedule {
    pub id: ScheduleId,
    pub project: ProjectId,
    pub base: Option<String>, // trimmed; None = the remote's default branch, written as "", resolved when the run is placed
    pub name: String,        // stored as safe_branch(input.trim()), 1..=40 bytes
    pub model: String,
    pub prompt: String,
    pub when: When,
    pub zone: String,        // IANA, e.g. "Australia/Brisbane"
    pub paused: bool,
    pub armed: EpochMs,      // ms since epoch: no slot at or before this runs
    pub fired: Option<EpochMs>, // ms since epoch of the last slot fired
    pub limit_minutes: Option<u32>, // 1..=1440; None reads as 120
    pub on_limit: Option<OnLimit>,  // stop or notify; None reads as stop
    pub limit_stamp: Stamp,         // when the limit last changed
}
```

[unattended-work.md](unattended-work.md) says what `limit_minutes` and `on_limit` do.

`When` has exactly three JSON shapes:

- `weekday` means Monday to Friday in the schedule's zone.
- `day` is one of `mon`, `tue`, `wed`, `thu`, `fri`, `sat` or `sun`.
- `hour` is `0..=23` and `minute` is `0..=59`.

```json
{"every":"day","hour":9,"minute":0}
{"every":"weekday","hour":9,"minute":0}
{"every":"week","day":"mon","hour":9,"minute":0}
```

`SharedSettings.schedules` is a `BTreeMap<ScheduleId, Schedule>`, skipped when empty. The setting key is `schedule:<uuid>`. `armed` and `fired` feed only the due rule. Nothing sorts by them, which keeps the `AGENTS.md` rule that nothing orders records by wall-clock time.

### Edits and the coordinator rules

There are five edits, and each one stamps `SettingKey::Schedule(id)`:

- `CreateSchedule { schedule }`
- `PauseSchedule { id, paused }`
- `ScheduleFired { id, slot }`
- `RemoveSchedule { id }`
- `ChangeSchedule { id, model, prompt, when, limit_minutes, on_limit }`. The two limit fields are optional, and one left out keeps the held value. A change that carries either needs an acting machine that speaks `AWAY_SINCE` ([unattended-work.md](unattended-work.md))

**Wall clock.** Issue A gives `Coordinator` an injected wall clock, `with_wall_clock`, beside `with_vims`. It also adds `now: u64` to `Facts`. `Coordinator::new` defaults to the system clock, so issue A needs no `daemon.rs` edit. Tests pass a fake one, and issue C passes that same fake clock to the firing loop.

The acting machine checks each edit in `breaks`, beside the project rules:

- **Create.** Refused when:
  - this copy does not hold the project;
  - it holds a stamp for the id, live or removed, so a create never revives a removed schedule;
  - or another schedule in the same project has a name equal under `fold`, defined once in `workspaces/mod.rs` as `pub(crate)`. `coordinator.rs` re-exports it, and `schedules.rs` calls it through that re-export. Do not substitute `project_named`'s lowercase-only comparison.

  Otherwise `armed` is `facts.now`, `fired` is `None` and `paused` is `false`, whatever the request carried.
- **Pause.** Refused when the schedule is not held. It keeps every held field but `paused`. A resume (`paused: false` on a paused schedule) also sets `armed` to `facts.now`, so slots that passed while paused are skipped. It is not refused when the project is gone, so an orphan can still be paused.
- **Change.** Refused when the schedule is not held. It is not refused when the schedule is paused or its project is gone. It keeps every held field and takes `model`, `prompt` and `when` from the edit. When `when` differs from the held one, `armed` becomes `facts.now`, so a time moved to a slot already past today first runs at the next slot. When `when` is the same, `armed` is kept, so a prompt or model change never skips a slot. `fired` and `paused` are always kept.
- **Fired.** Refused when:
  - the schedule is not held;
  - it is paused;
  - its project is not held;
  - its `fired` is already at or past `slot`;
  - or `slot` is at or before `armed`.

  Otherwise it keeps every held field and sets `fired` to `slot`.
- **Remove.** Refused when the schedule is not held.

Refusals are `CoordinatorError::Conflict`.

`breaks` rewrites every accepted create, pause, fired and change edit to `Verdict::Holds(Edit::CreateSchedule { schedule })`, carrying the full value it computed. That way `Edit::value` always yields `EditValue::Sets(SettingValue::Schedule(..))`. The host turn-on uses the same rewrite (`project_host` in `coordinator.rs`).

If `numbered` is ever handed a raw `PauseSchedule`, `ScheduleFired` or `ChangeSchedule`, whose `Edit::value` is `EditValue::AdjustsHeld`, it leaves the held value in place. It never removes. A test pins this. Schedule edits exist only from protocol 9, so they always carry an edit id and never take the no-id path.

**Merge.** The existing rule keeps the higher stamp's whole value. Schedules add two exceptions:

- When both copies hold the same schedule, the merged `fired` is the later of the two. A stale pause can never roll back a fired slot. `merge` already gives a new `seq` to a result that differs from both copies (the `is_top` rule at the end of `merge` in `coordinator/merge.rs`), so the later `fired` spreads.
- A removed schedule stays removed, whatever the stamps, as a machine removal does (`merge`'s `SharedSettings::is_removed` arm in `coordinator/merge.rs`). An edit numbered on the far side of a split cannot bring a deleted schedule back.

Other fields, including `armed` and `paused`, follow the higher stamp. When both copies hold the schedule, `merge` ignores `fired` and `armed` when deciding whether to raise an overwritten item: a split whose only difference is a fired slot or a rearm raises none, since those fields are not shown and the one item slot per setting would otherwise go to the later fire. A removal against a concurrent live edit raises one under the existing conflict rules. An item stores both values as they are. Across a split, a pause on one side can lose to a fire on the other. The item then shows both values. A later split where the two live copies differ only in `fired` or `armed` raises nothing, so it leaves that item and its stamp in place (see Risks).

**Protocol 9.** `PROTOCOL` becomes 9, and `SCHEDULES_SINCE = 9` is added beside `HOSTS_SINCE`, which stays 8. `SettingKey` gains `is_schedule()`, and `since()` returns 9 for it. The family copies #499's host pattern at each site:

- A `schedule_seen` map. `numbered` raises it, as it raises `host_seen`. `merge` judges a schedule key by it, not by `seen` (`merge`'s `seen` closure). The `is_top` rebuild copies it the way it copies `host_seen`. This stops a protocol 8 relay from hiding a split.
- `for_protocol` drops schedule values, stamps, overwritten items and `schedule_seen` below 9.
- `keep_schedules`, so a copy merged from an older peer leaves the held schedules as they are.
- A schedule branch in the older-peer text (`older` in `coordinator.rs`). Another goes in the refusal to forward a schedule edit to an acting machine below protocol 9 (`passed_on_refusal` in `coordinator.rs`).
- The `messages.rs` asserts at lines 310 and 329.
- A frozen protocol 8 parser test.

Replaced by the protocol floor ([ADR 0114](../adr/0114-a-link-below-the-protocol-floor-is-refused.md)): `MIN_PROTOCOL` is above `SCHEDULES_SINCE`, so a peer below 9 is refused at the hello. `since()` returns `MIN_PROTOCOL` for a schedule key, no copy is cut for such a peer or merged from one, no schedule edit is refused for an acting machine below 9, and the frozen parser test is gone. `schedule_seen` stays.

**Rollout.** Replaced by the protocol floor ([ADR 0114](../adr/0114-a-link-below-the-protocol-floor-is-refused.md)): a machine below 9 is refused at the hello, so `CreateSchedule` is no longer checked against the machine list, and a listed machine whose protocol is not known does not stop it. As first built: only `CreateSchedule` is refused unless every machine in the machine list speaks protocol 9. This matches the host turn-on, which `coordinator.rs` checks with `SharedSettings::behind`. Pause, fired and remove need only the acting machine to speak 9. After a restart the coordinator reads back the protocol of the last link to each listed machine (ADR 0098), so only a peer that has never linked to it is unknown. That gap must not stop a catch-up run.

**Schedule changes.** `ChangeSchedule` needs `SCHEDULE_CHANGES_SINCE`, and only the acting machine has to speak it. `Coordinator::uncarried` does not send the edit to an acting machine below it, and the refusal names `SCHEDULE_CHANGES_SINCE` as what the change needs. Other machines are not checked: the acting machine numbers the change as the whole schedule value, so a machine below `SCHEDULE_CHANGES_SINCE` that takes the copy reads the changed schedule.

A protocol 8 machine that takes the coordinator role numbers no schedule edits, and it has no firing loop. Schedules wait until a protocol 9 machine acts again. Downgrading below protocol 9 once a schedule exists is not supported, as with hosts at 8.

**The overwritten item.** Its label is the schedule's name, not its prompt. `value_text` in `attention.rs` prints `<name> · <schedule in words> · <zone>`, plus `paused` when the schedule is paused.

### Timing

`crates/foundryd/src/schedule.rs` holds three pure functions. A slot is an instant.

- `latest_due(s, now)` gives the latest slot at or before `now` that is later than both `armed` and `fired`, or `None`.
- `next(s, now)` gives the first slot strictly after `now`, `armed` and `fired`, or `None` when paused. A wall clock stepped back never shows a spent slot.
- `workspace_name(s, slot)` gives `<name>-<YYMMDD>-<HHMM>`, with the date and time in the schedule's zone.

A civil date gives at most one slot, and equal resolved instants count once:

- A time that does not exist that day, in the spring-forward gap, resolves with jiff's `Disambiguation::Compatible`. 02:30 becomes 03:30.
- A time that happens twice resolves to its first instant.

`latest_due` is what turns "missed three mornings" into one run. It returns only the latest slot, and recording that slot moves `fired` past all three.

**Time zones.** Each schedule carries its own zone, and every zone lookup, for validation and for slots, goes through `jiff::tz::TimeZoneDatabase::bundled()`. No lookup goes through jiff's global database, which prefers the system zoneinfo, so a Mac and a Linux VPS always agree on each slot. The workspace declares nothing that reads IANA zones; `time` is only in the lockfile, with no zone data. `POST /api/schedules` refuses a zone the bundled database does not have. In the firing loop, a zone that fails to load makes that schedule never due, and the loop logs it once.

### Firing

`schedule::run(coordinator: Arc<dyn Fires>, me: MachineId, store: Arc<Mutex<Store>>, placements: Arc<Queue>, wall: Arc<dyn WallClock>)` runs beside `placement::run` in `daemon.rs`. It is handed the placement queue, not the `Api`, so `schedule` does not import `api`. `Fires` is schedule's port for who acts and the fired edit, and `coordinator.rs` implements it, so `schedule` does not import `coordinator`; a fired edit that gets no answer comes back as `NotFired::Unanswered`. `crate::clock` measures ages through sleep, not wall time, so it is not the seam here. The tick is every 15 seconds on tokio time and starts one tick after start.

**The hold.** A machine fires only after two things:

- It has been acting on every tick for the last 30 seconds of tokio time, which is 2 × `OFFLINE_AFTER`.
- No two ticks were more than 30 seconds apart by `crate::clock`, which counts through sleep while tokio time does not. A larger gap is a wake from sleep. A wall clock stepped by NTP neither triggers nor hides one.

A start, a wake or a role change restarts the hold. This closes the common double fire. A Mac first in priority wakes believing it is acting, on a copy from before it slept. `Peers::online` ages peers on `tokio::time::Instant`, which stops while macOS sleeps (`sync/mod.rs:445-450`). Redial is 1 s and the dial timeout is 5 s (`sync/mod.rs:90,96`), so a reachable peer's copy, holding the other machine's fired slot, lands well inside the hold.

Once the hold has passed, the loop takes each schedule that is not paused, whose project is held, and where `latest_due` gives a slot. For each one it:

1. sends `ScheduleFired { id, slot }` through `Coordinator::edit`;
2. if that returns a stamp, calls `placements.wait(Want { project, base, name: workspace_name(s, slot), model, prompt: Some(prompt) }, vec![])`.

The loop does not use the `"machine": "choose"` HTTP path, which hands session start back to the caller when a machine is free (`api/mod.rs:1126-1128`). The queue's `run` places the request and starts the session itself.

A refused edit places nothing, and the next tick looks at the slot again. If the slot is now recorded, it is skipped. On `NoAnswer` the loop places nothing either. The slot may have been recorded with no run, which is the at-most-once side of the trade.

Each firing logs `schedule <id> fired for <slot, RFC 3339 in its zone>, workspace <name>`. The prompt is never logged.

### API

The routes live in `crates/foundryd/src/api/schedules.rs`. They are built as `schedules::router(coordinator, store)`, the same pattern as `projects::router` (`api/projects.rs:56-61`), and mounted in `daemon.rs` with `api::same_site` beside it (`daemon.rs:333-334`). `Api` holds no coordinator. Every machine answers `GET` from its own copy of the settings, so no carry is needed.

- `GET /api/schedules` returns `{"schedules":[...]}`. Each entry has the schedule's fields plus `next`: milliseconds, or `null` when the schedule is paused or its project is gone. Entries are sorted by `name`, then `id`.
- `POST /api/schedules` takes `{project, base, name, model, prompt, when, zone}` and answers `201 {id, next}`. Its checks:
  - An unknown project is `422`, like a workspace create (`api/mod.rs:495`).
  - The prompt must not be blank (the route checks this itself) and must pass `check_prompt`: no NUL, at most 20,000 characters.
  - The model must pass `one_word` in `api/factory.rs`, which `schedules.rs` calls.
  - A blank trimmed name is `422`, because `safe_branch("")` returns `workspace`. The name is stored as `safe_branch(name.trim())`, which must be 1 to 40 bytes. That leaves room for the 12-byte suffix under the 100-byte branch limit (`workspaces/mod.rs:135`).
  - A name equal under `fold` to another schedule's in the same project is `409`. `breaks` checks this again, so two machines racing still get one schedule.
  - An unknown zone, or an hour or minute out of range, is `422`, naming the field.
  - `next` comes from the schedule in the local copy if it has arrived, and otherwise from the request with `armed` set to this machine's clock. On a machine that is not acting, the stamp can arrive before the copy.
- `POST /api/schedules/{id}/pause` takes `{"paused": bool}` and answers `204`.
- `POST /api/schedules/{id}/change` takes `{model, prompt, when}` and, optionally, `limit_minutes` and `on_limit` ([unattended-work.md](unattended-work.md)), with `when` in the three shapes a create takes, sends `Edit::ChangeSchedule` and answers `204` with no body. Name, base, zone and project are not editable, and the route does no rearming of its own: the coordinator's change rule does. Its checks are the create's for the same fields, made by the same code: a blank prompt is `422` `a schedule needs a prompt`, the prompt must pass `check_prompt`, the model must pass `one_word`, and an hour or minute out of range is `422`, naming the field.
- `POST /api/schedules/{id}/remove` answers `204`.

An unknown id is `404`. Coordinator refusals go through `edit_status` (`api/mod.rs:554-566`), so a conflict is `409`.

Run names do not collide between schedules: stems are unique per project under `fold`, and the suffix carries the date and time. A run name can still collide with a branch someone made by hand. That run's create fails with `409`, the queue lists it as failed and raises the waiting item, and nothing retries it. The slot stays fired.

### UI

New calls live in `web/src/scheduleApi.ts`, following P3's rule of one API file per area. `web/src/api.ts` gains only the `schedules` field on `SharedSettings` and the `Schedule` and `When` types.

`Composer` gains an optional `schedulable` prop that defaults to `false`. Only `NewTask` sets it. The bar (`Board.tsx`) and the first-run box (`Launchpad.tsx`) are untouched. With `schedulable`, a Repeat select shows Don't repeat (the default), Every day, Weekdays and Every week. With a repeat chosen:

- A time field appears, plus a day select for Every week.
- The whole machine block, both the one-machine line and the select, becomes "Runs on any machine with room".
- The split control is hidden and its state is cleared.
- The open-workspace name check and renumbering are skipped, because the name is a stem.
- The start button reads Schedule and needs a task. It submits through its own path to `POST /api/schedules`, with the browser's zone.

On success the dialog stays open and shows `Scheduled. Next run Tue 1 Dec, 09:00.` with a Close button. On an error it shows the API's message. With Don't repeat, the dialog works as it does today.

Settings gains a Schedules category after Projects. Its nav summary is counted from `state.settings.schedules` by repeat and names the next run: `2 daily · 1 weekly · next 09:00 tomorrow`, or `None`. Paused ones are a badge, `1 paused`. `SettingsSchedules.tsx` fetches `GET /api/schedules`, and fetches again whenever `state.settings.seq` changes. It looks as [settings-design.md](settings-design.md) has it drawn.

At the top, the Today card shows the browser's date and zone over a line of the day: a mark at each time a schedule runs today, those fired, those due and those whose time passed with any schedule due then not fired each drawn apart, its hover text naming what became of each, the time now, and the next run with how long until it. A paused schedule has no mark later today. A schedule in another zone has its mark at the browser's time for it. A day with no run shows the empty line and the next run.

Schedules with the same prompt and the same repeat are one group, whose head shows the prompt's first line, the repeat and the count of listed projects. A schedule alone in its task is a group of one. A schedule whose Edit form is open stays in its group until the form closes, whatever changes elsewhere. When the schedule changes elsewhere meanwhile, the task, repeat, day, time and model the person has not touched in the form show the new values, and `Save` sends those with what the person typed. A field the person changed and put back counts as not touched, whether it is put back before or after the change elsewhere. Each row shows:

- the project, or "project removed". Its chip has the shape and the dark colours of Flow's project chip ([flow-board.md](flow-board.md)), and the light colours the Settings frames draw, which differ from Flow's on purpose;
- its time in its own zone, and that zone when it is not the browser's;
- `fired <date>` or `never fired`. "Fired" is the honest word, because the run may still wait for room;
- `next <date>`, or `paused`, or `—` when the project is gone;
- its model, its effort when it has one, and its limit;
- Run now and a switch that pauses and resumes it, both hidden on an orphaned row;
- a menu with Edit, History and Remove. History opens under the row;
- Edit, hidden on an orphaned row. It opens a form under the row in place of the row's buttons, closing an open Run now question or Remove confirm. The form holds the textarea `Task` with the whole prompt, the select `Repeat` with Every day, Weekdays and Every week (there is no Don't repeat), the select `Day` for Every week (`Mon` when the schedule had none), the time field `Time` followed by the schedule's own zone, the text field `Model`, and the buttons `Cancel` and `Save`. The time is edited in the schedule's zone, because the zone is not editable. `Save` is off while the task is blank, the time is not a valid `HH:MM`, the model is blank, a save is pending, or nothing differs. It sends `POST /api/schedules/{id}/change` with `{model, prompt, when}`, the model trimmed and the prompt as typed. On `204` the form closes and the list is read again; on an error the form keeps what was typed and the row shows the API's message. `Cancel`, or `Escape` while no save is pending, closes the form and changes nothing. While the form is open the row still lights its dots, and The week draws the saved time until the save lands;
- Remove, after a confirm in the row.

A project removed while it has schedules leaves them in place. The loop skips them and the page marks them.

The week button beside the heading opens The week under the Today card, and closes it. The week draws every schedule whose project is listed on seven lines, Monday to Sunday, each a day from 00 to 24 in the schedule's own zone: a dot at its time on each day it runs, filled while it runs and hollow while paused. Schedules in one zone that start in the same minute share one dot with their count. Its title names the day, the time and each schedule. The week says how many runs a week the running schedules make, and how many are paused, `Next run <date>` from the soonest next run the list reports, with a ring on that dot, `Busiest <day> <time> · <n> start together` when two or more running schedules share a minute, and `Times in <zone>`, or `Each at its own zone's time: <zones>` when they differ. It reads only the list. Hovering a row, or moving the focus into it, lights that schedule's dots; hovering a dot lights its rows. On a wide screen it stays at the top of the page while it is open and the rows scroll.

The page opens New task already set to repeat, so a schedule can be added from Settings. An Add schedule button beside the heading opens it on Every day at 09:00. Each day's line in The week is a button, `Add a schedule on <day>`: pointing at it shows the day and the quarter hour under the pointer, and a click or tap opens New task on Every week, that day and that time; from the keyboard it opens at 09:00. The time is in the browser's zone, as in the dialog. A dot takes no click. The schedule is still made by the dialog's Schedule button.

## Risks

- **A run can be lost.** `fired` is recorded before the run is placed, and the placement queue is in memory. If a coordinator stops between the two, or while the run waits for room, that run is lost. The next slot runs as normal. Persisting pending runs would need a store table, recovery, and dedupe on the receiving machine. For a run a day, losing one does less harm than a duplicate branch and a second session, so P4 does not build it.
- **A slot can run twice in two narrow cases.** Two sides of a split that cannot reach each other each act. A laptop that is awake but offline runs its schedules on itself. Separately, a handoff can repeat a slot if the new acting machine has not merged `fired` yet. That can happen when the old coordinator dies after placing a run, or, more rarely, when both daemons stay up and the copy takes longer than the hold. Copies replicate in milliseconds, and a new coordinator waits 15 s offline plus the 30 s hold, so this window is small. When the sides meet, `fired` merges to the later slot, so no slot runs a third time. The hold covers the common case, a wake from sleep.
- **Two schedules can share a stem after a split.** The `fold` check runs on each side, so both creates can pass. Different ids survive the merge, and their runs collide at every shared slot. Each collision is a failed placement in the list, and the person removes one of the two.
- **A pause can lose to a fire across a split.** The overwritten item shows both values, and the person pauses again.
- **A full fleet stacks runs.** Each slot adds a waiting request. A broken base leaves one failed request per slot until someone cancels it. Both show in the existing placement list and its waiting item.
- **The browser's zone is wrong.** A laptop that travels sets schedules in whatever zone it is in at the time. A Schedules row prints its zone when it is not the browser's.
- **The protocol bump.** No schedule can be created until every listed machine runs protocol 9. The protocol floor now stands in place of that refusal ([ADR 0114](../adr/0114-a-link-below-the-protocol-floor-is-refused.md)).
- **A wall clock that jumps forward parks a schedule.** If the acting machine's wall clock reads days ahead for one tick (a bad RTC, a manual date change, a wake before NTP), the loop fires that wrong date's slot, `fired` merges to it on every machine, and the schedule fires nothing until the slot after that one. Its Schedules row shows the future date after `fired` and the slot after it after `next`. The person removes the schedule and creates it again under a new name: the new one is armed on the acting machine's clock with no `fired`, so its workspace names (`<name>-<YYMMDD>-<HHMM>`) cannot meet the wrong date's. Recreated under the old name, it loses that date's slot when the date comes: the slot makes the same name, and a branch that already exists is refused. A guard would need a merge that reads a clock, which does not converge across machines, or a protocol 11 edit, for a case NTP rarely allows.

**Council dissent, not adopted.** Sol (round 3) still asks for four changes:

- a local-only fire path that never forwards;
- a protocol check on the actual sending link for each forwarded schedule edit;
- the schedule UUID in every run name;
- prompts left out of browser responses and `/api/state`.

The other three seats held that a forwarded fire is still numbered once per slot. They held that a prompt is the person's own text, not a secret, and that the UUID suffix and the per-link gate add machinery for rare cases. Revisit these if the fleet test shows a forwarded fire placing twice, or if prompts start to carry secrets.

## Cut

Four issues in a straight line. Each one merges on its own. D waits for C, so the UI cannot make a schedule before something fires it. A schedule made through the API between B and C fires once, as a catch-up, when C ships.

| # | Issue | Files | Blocked by |
|---|-------|-------|------------|
| A | Protocol 9 schedule setting: types, edits, the wall-clock seam, the `breaks` rules and rewrite, the merge exceptions, the gating family at each site, and the create-only rollout rule | `foundry-proto/src/{ids,messages,settings}.rs`, `foundryd/src/coordinator.rs`, `foundryd/src/attention.rs` (its `SettingKey` and `SettingValue` matches are exhaustive), `foundryd/tests/fleet/coordinator.rs` | none |
| B | Timing and API: `jiff` with the bundled tzdb, `schedule.rs` (three functions), the routes and their mount | `Cargo.toml`, `crates/foundryd/Cargo.toml`, `Cargo.lock`, `foundryd/src/lib.rs`, `foundryd/src/schedule.rs`, `foundryd/src/api/mod.rs` (`pub mod schedules;`), `foundryd/src/api/schedules.rs`, `foundryd/src/daemon.rs` (mount) | A |
| C | Firing: `schedule::run`, the hold, its spawn, and the two-machine fleet test | `foundryd/src/schedule.rs`, `foundryd/src/daemon.rs` (spawn and wall clock), `foundryd/tests/fleet/main.rs` (`mod schedule;`), a new `foundryd/tests/fleet/schedule.rs` | B |
| D | UI: Repeat in the dialog, and Settings → Schedules | `web/src/{api,scheduleApi,Composer,NewTask,settingsNav,SettingsPage,SettingsSchedules}.ts(x)` and their tests, including `settingsNav.test.ts` | C |

No open issue or PR bumps the protocol. #571 and #569 touch `api/mod.rs` and `daemon.rs` at other anchors, so these issues do not wait on them.

## Tests

- **Unit.**
  - Each `breaks` rule and refusal, including create over a removed id, a create whose name folds to an existing one, and a fired edit while paused.
  - The rewrite to `CreateSchedule`, and the raw-delta guard in `numbered`.
  - Resume rearming.
  - Both merge exceptions.
  - The protocol gating, at every site.
  - The create-only rollout rule. Pause, fired and remove still pass with a listed peer whose protocol is unknown.
  - The serde shapes.
- **Timing.** Every example is in the schedule's zone and uses the bundled database:
  - Daily 09:00 `Australia/Brisbane`, armed 2026-12-01 08:00. At 09:00:30, `latest_due` gives 2026-12-01 09:00.
  - With `fired` at that slot, at 2026-12-04 10:00, `latest_due` gives 2026-12-04 09:00. That is one catch-up run.
  - Armed at 10:00 for daily 09:00, at 10:01, `latest_due` gives `None`.
  - Weekdays 09:00, at Saturday 2026-12-05 12:00 with `fired` on Friday at 09:00: `latest_due` gives `None`, and `next` gives Monday 2026-12-07 09:00.
  - `next` with `now` stepped back before `fired` still gives the slot after `fired`.
  - Daily 02:30 `America/New_York` gives 03:30 EDT on 2027-03-14.
  - Daily 01:30 in the same zone gives one slot on 2027-11-07, the EDT one.
  - `workspace_name` gives `nightly-deps-261201-0900`.
- **Firing,** with a fake wall clock:
  - once per slot;
  - nothing while paused, for a removed project, or when not acting;
  - nothing when the edit is refused;
  - three missed slots fire once, named for the latest;
  - nothing during the hold after a start, or after a 10-minute wall gap between ticks.
- **Route.** One test per route, one `422`, one `409` for a duplicate folded name, and one create on a machine that is not acting, where `next` comes from the fallback.
- **Component.**
  - `schedulable` defaults off, and the bar and the first-run box are unchanged.
  - The Repeat control.
  - Choosing a repeat clears split and skips the name check.
  - The request body, the success line and the error.
  - Each Schedules row state.
- **Fleet.** With two machines:
  - The acting machine fires a slot. The role then moves to a machine that rejoins after a gap, and that machine fires nothing for that slot.
  - A removal on one side of a split survives a fire numbered on the other side.
