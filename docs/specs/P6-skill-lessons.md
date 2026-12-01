# P6: Skill lessons

Product: Foundry, a dark software factory that also runs manual sessions.

Status: draft for Tom's review, 2026-12-01. Sections 1 to 4 of the design were approved in chat. The Skills page section was not shown in chat and needs his review here. Builds on P5 (skill library and delivery), which is being specified in parallel; every seam this spec takes from P5 is listed under "What P6 needs from P5".

## Why

Tom's skills get better through a loop. A session reads a skill's `references/field-lessons.md` before running the skill. At the end of the run it appends any lesson that passes one gate: "will this improve the next run of *this skill*?" Later, `apply-field-lesson` drains each lesson into the skill body or rejects it, and empties the file. 64 of Tom's skills have a lessons file today.

The loop depends on one path, `~/EA/skills/<name>/references/field-lessons.md`, and one rule in Tom's `~/AGENTS.md`. Neither exists on the VPS or on a Vims workspace. P5 delivers every uploaded skill into every session on every machine, so without this spec a skill used on the VPS never reads its lessons and never records new ones, and those runs teach the skill nothing.

## Goal

A skill delivered by Foundry keeps learning wherever it runs, and improvement still happens in the source folder.

- Every session reads a delivered skill's lessons before using the skill, and may append new ones.
- Foundry collects what sessions append, from every machine, and shows it on the Skills page.
- With one click, the person writes the collected lessons back into the folder they uploaded from. They drain the lessons there with `apply-field-lesson` and upload the skill again.
- A lesson the person has not yet taken stays in Foundry and keeps reaching sessions until they do.

Exit criterion: on a two-machine fleet (Mac and VPS), a session on the VPS appends a lesson to a skill's `field-lessons.md`. Within a minute of the turn ending, the Skills page on the Mac shows "1 new lesson" for that skill, and a new session on the Mac reads that lesson in its delivered `field-lessons.md`. Write to folder adds the lesson to `~/EA/skills/<name>/references/field-lessons.md` in Chrome. After `apply-field-lesson` and a re-upload, the Skills page shows no pending lessons for the skill, and a lesson captured between the write and the re-upload is still pending.

## Scope

In:

- A fixed lessons rule appended to every session's system prompt, and a permission rule that lets a session write only the lessons files in its skills folder.
- Writing each delivered `field-lessons.md` as the uploaded file plus the pending lessons.
- Harvesting appended lessons at each turn end and at session end, on host machines and on Vims.
- A `Lesson` shared setting, with add, exported and remove edits.
- Routes to list, mark exported and discard lessons.
- Clearing taken lessons when a skill is uploaded again.
- On the Skills page: lesson counts, the lessons themselves, Write to folder, the download fallback and Discard.

Out:

- Draining lessons inside Foundry (an Improve button). Tom chose the source folder for v1.
- Editing a lesson's text in Foundry. Discard it, or edit it in the folder after writing it back.
- A per-lesson approval step before delivery. Pending lessons reach sessions at once, as they do in Tom's local loop (see Risks).
- Lessons for skills Foundry did not deliver: a repo's own `.claude/skills`, or skills installed on a machine. Sessions keep using whatever rule those skills already follow.
- Capturing edits to anything other than `references/field-lessons.md`. A session's changes to `SKILL.md` or other files in its copy are dropped with the folder.
- Changing Tom's `~/AGENTS.md`. A one-line follow-up for him is noted under Risks.

## Design

### 1. How a session finds its lessons

Claude Code prints a skill's base directory when it loads the skill, so a session already knows where a delivered skill lives. What it lacks off Tom's Mac is the rule itself. Foundry carries the rule.

**The appended prompt.** `Inner::launch` (`sessions/mod.rs`) adds `--append-system-prompt <text>` to every session, manual, scheduled and factory, on host machines and on Vims. The text is a constant in `sessions/claude.rs`:

> Skills loaded from `<skills folder>` keep their field lessons in `references/field-lessons.md` beside their `SKILL.md`. Before you run such a skill, read that file in full if it exists, and apply it. When the skill's run ends, append a lesson there only if it will improve the next run of this skill on any project. A lesson about this repo, its product or its stack does not belong there. Write each lesson as a dated bullet, and append to the end of the file. For these skills this file is the lessons path, whatever any other instruction names.

`<skills folder>` is the session's folder from P5. The prompt names no skill, so it does not change when skills are added.

**The permission.** `settings_json` (`sessions/claude.rs`) gains `permissions.allow` entries for `Edit(<skills folder>/**/references/field-lessons.md)` and `Write(<skills folder>/**/references/field-lessons.md)`. A manual session can then append without a prompt, and nothing else in the folder is writable without one. Factory sessions skip permissions already, and the harvest reads only lessons files, so an edit elsewhere is lost, not captured.

**The delivered file.** After P5 writes a session's skills folder and before launch, P6 writes each skill's `references/field-lessons.md` as:

- the uploaded file as it is, or the stub `# <name> field lessons` when the upload had none;
- then each pending lesson for that skill whose text the uploaded file does not already contain, in record-version order, separated by one blank line.

A skill with no lessons file and no pending lessons gets the stub, so a session that captures a first lesson appends to a file whose start P6 knows.

P6 then keeps a copy of every delivered lessons file in the session's private files (`sessions/mod.rs::files`, beside the curl config), outside the skills folder, and writes a stamp file. That copy is what a harvest compares against.

### 2. Capture

**A harvest** reads each `<skills folder>/<plugin>/skills/<name>/references/field-lessons.md` modified after the stamp. For each one:

1. It takes the lines that are in the file but not in the delivered copy.
2. Each run of adjacent added lines, trimmed of blank lines at either end, is one lesson. Edits to delivered lines and deleted lines are ignored.
3. It passes each lesson's text through `secrets::hide_known` and drops a lesson that is empty after trimming or longer than 4 KB. A dropped lesson is logged with its skill and length, never its text.
4. It sends `AddLesson` for each one, with the id `LessonId::of(session, skill, text)`: the first 16 bytes of SHA-256 over the three, length-prefixed.

A lesson the store already holds is refused as held, and the harvest treats that as done. That makes every harvest safe to repeat.

**When.**

- **At each turn end.** The `Stop` hook already reaches `sessions/turns.rs`. After the state change is written, the session's follower spawns a harvest. One harvest runs per session at a time, and a turn end that arrives while one runs sets a flag that runs one more after it. A manual session can sit Idle for days. This puts its lessons on the Skills page within a minute, and a crash loses at most what the session was writing as it died.
- **At session end.** In `Inner::event_locked`, before `remove_files` runs on `Event::Exited`, and on every other path where P5 removes the skills folder. That covers an exit, an archive (which kills the terminal and goes through the same end), and a daemon restart that finds the terminal gone (`Inner::end`).

**Vims.** The folder lives inside the Vims workspace. A harvest is one `vims exec` that runs `find <folder> -path '*/references/field-lessons.md' -newer <stamp>` and prints each match's path and bytes, framed by length. It usually prints nothing. The delivered copies stay on the host, in the session's files, so only the changed files cross.

**Failure.** A harvest that fails at a turn end is logged and tried at the next turn end. One that fails at session end (a disk error, Vims unreachable) is logged, and the folder is still removed, so a broken folder never leaks. Lessons are lost only when a machine or Vims workspace disappears between a session's last turn-end harvest and its end.

### 3. Storage and merge

`foundry-proto` gains `LessonId`, a 16-byte newtype shown as hex, and:

```rust
pub struct Lesson {
    pub id: LessonId,
    pub skill: String,             // the Skill's name, as P5 stores it
    pub text: String,              // trimmed, 1..=4096 bytes
    pub session: SessionId,
    pub project: Option<ProjectId>,
    pub at: u64,                   // ms since epoch, display only
    pub exported: bool,
}
```

`SharedSettings.lessons` is a `BTreeMap<LessonId, Lesson>`, skipped when empty. The setting key is `lesson:<hex id>`.

There are three edits, each stamping `SettingKey::Lesson(id)`:

- `AddLesson { lesson }`. A new lesson is refused when this copy holds a stamp for the id, live or removed (a discarded lesson never comes back), when the skill is not held, or when the skill already has 50 lessons. Otherwise `exported` is `false`, whatever the request carried. The export rewrite below is the only add that carries a held id.
- `ExportLesson { id }`. Refused when the lesson is not held. `breaks` rewrites it to `AddLesson` carrying the held value with `exported: true`, the way P4 rewrites its edits to a full value.
- `RemoveLesson { id }`. Refused when the lesson is not held.

Refusals are `CoordinatorError::Conflict`.

**Merge.** Each lesson is its own key, so two sessions appending to one skill on two machines make two records, and the existing per-key merge is a union. No line-level merge exists anywhere. Two exceptions, copied from P4:

- When both copies hold a lesson, `exported` is the OR of the two. A late copy cannot un-export a lesson.
- A removed lesson stays removed, whatever the stamps.

Neither exception raises an overwritten item. A lesson has nothing a person edits, so there is nothing to show both sides of.

**Order.** The delivered file, the Skills page and Write to folder all list a skill's lessons in record-version order. `at` is shown, never sorted on, per `AGENTS.md`. Two records with the same text, from two sessions, are written into a delivered file or a folder once.

**Offline.** A harvest sends `AddLesson` through `Coordinator::edit`, like any edit. A laptop that cannot reach the fleet acts for itself (P4 Risks), and its records merge when it reconnects.

**Protocol.** Lessons take the protocol number after P5's `Skill` setting: 12 if P5 takes 11. `LESSONS_SINCE` sits beside `SCHEDULES_SINCE`, and the gating family copies P4's at each site: a `lesson_seen` map, `for_protocol` dropping lesson values, stamps and `lesson_seen` below the number, `keep_lessons`, the older-peer text, the forward refusal, the `messages.rs` asserts and a frozen parser test for the protocol before. Only `AddLesson` waits until every listed machine speaks the new protocol. Export and remove need only the acting machine. Until then a harvest's add is refused, logged once per session, and tried again at the next turn end.

### 4. Write-back and re-upload

**Write to folder.** Each skill with pending lessons that are not exported shows "Write N lessons to folder". The page shows "Write all" when more than one skill has lessons. A write, run in the browser:

1. Gets the skill's directory handle from IndexedDB, where P5's upload stored it, and calls `requestPermission({ mode: "readwrite" })`.
2. Reads `references/field-lessons.md`, creating `references/` and the file with the stub title when missing.
3. Appends every lesson whose text the file does not already contain, in record-version order, one blank line between lessons. It only appends, so lessons Tom's local sessions added meanwhile stay.
4. Sends `POST /api/lessons/exported` with the ids it wrote, plus those it skipped as already present.

With no handle in this browser (another browser or machine, or cleared site data), the button opens `showDirectoryPicker` and checks the picked folder holds a `SKILL.md`. It does not store the new handle, since P5 owns handles. A folder without `SKILL.md` gets "That folder has no SKILL.md. Pick the skill's own folder." Write all asks once per skill that has no handle.

**No File System Access** (Firefox, Safari). The button reads "Download N lessons" and downloads `<name>-field-lessons.md`, holding the lessons in the same format, then marks them exported. That is the one step Foundry cannot check: lessons downloaded and never pasted are dropped by the next upload. The button's title says so.

**Re-upload.** When P5 replaces a skill's bundle, its upload route calls `lessons::taken(skill, new_lessons_file)`. That returns the pending lessons for the skill that are:

- exported. The person had them locally, applied, rejected or still waiting there, so the new folder is the truth for them; or
- contained, by text, in the new bundle's `references/field-lessons.md`, which covers lessons copied by hand.

The route sends `RemoveLesson` for each. Every other lesson stays pending and is delivered on top of the new base. Those are the lessons captured after the last write-back, so an upload never drops a lesson the person has not taken. A skill removed in P5 removes its lessons the same way.

### 5. API

`crates/foundryd/src/api/lessons.rs`, built as `lessons::router(coordinator)` and mounted in `daemon.rs` with `api::same_site`, like `schedules::router`.

- `GET /api/lessons` returns `{"lessons":[...]}`, every lesson the local copy holds, sorted by skill then record version. Each entry adds `project_name` (or `null`) for display.
- `POST /api/lessons/exported` takes `{"ids":[...]}`, at most 500, sends one `ExportLesson` per id, skipping ids the local copy does not hold, and answers `204`.
- `POST /api/lessons/{id}/remove` answers `204`. An unknown id is `404`.

Coordinator refusals go through `edit_status`, as P4's routes do. There is no route to add a lesson. Only a harvest adds one.

### 6. The Skills page

P5 builds Settings → Skills. P6 adds to it:

- **The nav summary** gains the lesson count when there is one: `14 skills · 3 new lessons`.
- **A band at the top** while any lesson is pending and not exported: "3 new lessons in 2 skills. Write them to your skill folders, then run `apply-field-lesson` there and upload again." with Write all.
- **Each skill row** shows a count chip, `2 new lessons`, or `2 lessons written, waiting for upload` once exported. Skills with lessons sort first. The row opens to list its lessons: text (first three lines, expandable), project name, `at` as a date, and Discard (after a confirm). Exported lessons are listed under "Written to folder", without Discard.
- **Write to folder** and **Download** as in section 4. On success the row says `Wrote 2 lessons to field-lessons.md`.

A row for a skill with no lessons is unchanged. New calls live in `web/src/lessonsApi.ts`, following P3's one-API-file-per-area rule. `web/src/api.ts` gains only the `lessons` field on `SharedSettings` and the `Lesson` type.

### What P6 needs from P5

Logged in `decisions.md` as `[c] needs from b`:

1. A session-end point, on host and Vims, that runs before the per-session skills folder is removed.
2. The skills folder path of a live session, for turn-end harvests, and its layout (`<folder>/<plugin>/skills/<name>/`).
3. A step after P5 writes the folder and before launch, where P6 rewrites each `references/field-lessons.md` and writes its stamp.
4. The launch seam for `--append-system-prompt` and the settings-file allow rule.
5. The upload uses `showDirectoryPicker`, with `webkitdirectory` only as a fallback, and keeps each skill's directory handle in IndexedDB: one per skill, or the upload root plus each skill's relative path if P5 allows bulk upload. With a root handle, Write all asks permission once.
6. A point in P5's replace and remove paths that hands P6 the skill name and the new bundle's `references/field-lessons.md`.

If P5 settles any of these differently, this section and the Cut change with it.

## Risks

- **A lesson reaches every project at once.** A session in one repo can write a lesson that every later session, in every repo, reads as an instruction. Tom's local loop has the same property, since every session writes to `~/EA/skills`. A repo with untrusted issues could use it to plant instructions. Pending lessons show on the Skills page with their project, Discard removes one everywhere at the next session start, and the 50-lesson cap bounds the damage. If this becomes a real attack, a later spec can hold lessons from factory sessions until a person accepts them.
- **Sessions write lessons that fail the gate.** The prompt carries the gate, but agents over-capture. Discard and the cap keep this cheap. `apply-field-lesson` rejects the rest.
- **On Tom's Mac, a skill can load twice.** Tom's hub skills in `~/.claude/skills` and Foundry's copy can both load. A session that runs the hub copy writes lessons straight into `~/EA/skills`. That is the source, so nothing is lost, but Foundry does not see them. A one-line change to Tom's `~/AGENTS.md` ("the lessons file beside the skill's `SKILL.md`") would make his own rule match Foundry's. That change is his and outside this spec.
- **Downloads are trusted.** A downloaded lesson is marked exported, and the next upload drops it whether or not it was pasted.
- **A machine lost mid-session loses lessons.** Only those appended since the last turn end.
- **A session that rewrites the file.** If a session rewrites `field-lessons.md` instead of appending, the harvest still finds the new lines, but the session's own reordering of delivered lines is ignored.
- **The protocol bump.** No lesson is recorded until every listed machine runs P6's protocol. Sessions still read the uploaded lessons in the meantime.

## Cut

Five issues. A and D can be built beside P5's later issues. Every issue waits on the P5 issue that provides its seam.

| # | Issue | Files | Blocked by |
|---|-------|-------|------------|
| A | Protocol: `LessonId`, `Lesson`, the three edits, the `breaks` rules and rewrite, the two merge exceptions, the gating family and the add-only rollout rule | `foundry-proto/src/{ids,messages,settings}.rs`, `foundryd/src/coordinator.rs`, `foundryd/src/attention.rs` (exhaustive `SettingKey`/`SettingValue` matches), `foundryd/tests/fleet/coordinator.rs` | P5's `Skill` setting issue |
| B | Host delivery and capture: the prompt constant and allow rule, writing delivered lessons files and their copies and stamp, the pure harvest (`lessons.rs`: diff, ids, size and secret checks), turn-end and session-end harvests | `foundryd/src/lib.rs`, a new `foundryd/src/lessons.rs`, `foundryd/src/sessions/{mod,claude,turns}.rs` | A, P5's host delivery issue |
| C | Vims capture: delivery of lessons files and the stamp into the Vims folder, the one-exec harvest | `foundryd/src/factory/vims/worker/turns.rs`, `foundryd/src/lessons.rs` (the framed-output parser) | B, P5's Vims delivery issue |
| D | API and re-upload: the three routes and their mount, `lessons::taken` and its call from P5's replace and remove paths | `foundryd/src/api/mod.rs` (`pub mod lessons;`), a new `foundryd/src/api/lessons.rs`, `foundryd/src/daemon.rs` (mount), P5's upload route file | A, P5's upload issue |
| E | UI: counts, band, rows, Discard, Write to folder, Write all and Download | `web/src/{api,lessonsApi,settingsNav}.ts`, P5's Skills page component, a new `web/src/lessonWrite.ts` (File System Access and download) and their tests | D, P5's Skills page issue |

The five P5 issue numbers go into the blockers when P5's issues are filed.

## Tests

- **Unit, harvest** (`lessons.rs`):
  - One appended bullet gives one lesson; two blocks split by a delivered line give two; a trailing blank line is trimmed.
  - An edited delivered line and a deleted one give nothing.
  - A file rewritten in another order gives only the truly new lines.
  - A lesson over 4 KB is dropped and logged without its text. A known secret is hidden.
  - The same session, skill and text give the same id twice; a different session gives another.
- **Unit, delivered file:** stub when no file and no lessons; pending lessons appended in version order; a lesson already in the uploaded file is not appended twice; two records with the same text are written once.
- **Unit, edits:** each refusal (held id, removed id, unknown skill, the 51st lesson); `exported` forced false on add; the export rewrite to a full value; the OR merge; removed stays removed; no overwritten item; the protocol gating at every site; the add-only rollout rule.
- **Unit, `taken`:** exported lessons go; lessons in the new file by text go; an unexported lesson absent from the new file stays.
- **Sessions:** the launch argv carries `--append-system-prompt` with the folder path; the settings file carries exactly the two allow entries; a `Stop` hook runs a harvest; a turn end during a running harvest runs exactly one more; an exit harvests before the folder is removed; a failed end harvest still removes the folder; a restart that finds the terminal gone harvests.
- **Vims:** the exec's output parser on zero, one and several files, including a file holding the framing bytes.
- **Route:** one test per route, a `404`, and an exported list over 500 refused with `422`.
- **Component:** the nav summary, the band, row chips and order, Discard with its confirm, Write to folder with a fake handle (append only, skipped duplicates, ids sent), the no-handle re-pick and its `SKILL.md` check, the download fallback, and an empty page unchanged.
- **Fleet.** With two machines: a lesson added on one shows in the other's copy; the same skill gets a lesson on each side of a split and both survive the merge; a lesson removed on one side stays removed after a concurrent export on the other.
