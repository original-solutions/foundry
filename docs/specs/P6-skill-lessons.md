# P6: Skill lessons

Product: Foundry, a dark software factory that also runs manual sessions.

Status: approved by council 2026-12-01 (claude, gemini and grok, four rounds, no dissent), version 4. See [docs/specs/README.md](README.md) for build status. Sol did not sit: Codex is not run on the authoring machine. Tom approved sections 1 to 4 of the design in chat; section 6 (the Skills page) was reviewed only by the council. Lead review, after approval: protocol 13 (PR #733 takes 11, P5 12), P5's skills-folder layout, and a Sessions test that no longer claims P6's `Edit` entry is the only allow entry. Version 4 adds issue C's two test files and fixes the order of the session-end steps and the wording of a failed Vims parse (round 3). Version 3 answers round 2, and version 2 answers round 1. Amended 2026-12-05 (#767, council decision accepted by Tom): the writable lessons file moves outside the plugin to `<skills folder>/lessons/<name>.md`, since Claude Code 2.1.332 asks before every edit inside a `--plugin-dir` folder; a refused add is put back like `NoAnswer`; and the Failure paragraph lists the loss that is left. Amended 2026-12-06 (#1036): §2 describes, as built in #1027, the Vims end harvest's wait for the newest turn to end, its sends inside the 60 seconds, and a rest's wait on a turn harvest. Superseded in part by [machine-skills.md](machine-skills.md): §4 (write-back, re-upload and removal) and the Skills page's write buttons; its MS9 and MS10 amend §1 (where a session's lessons file starts) and §3 (which skills a lesson may name).


- one harvest rule that splits lessons at bullets and headings, so a second bullet on the next line is its own lesson;
- a lessons file is harvested when its bytes differ from its delivered copy, with no mtime stamp;
- the permission rule in Claude Code's absolute-path form, the folder in `additionalDirectories`, and a contract test;
- a session-end harvest that waits for a running turn-end one;
- adds go through a queue that starts after the coordinator, and are skipped when the local copy already holds the id;
- an unreadable secret store fails the harvest instead of storing the placeholder;
- the Vims launch site, trigger, delivered copies inside the workspace, output framing and file list;
- order by stamp `seq`, `LessonId::of` in `foundryd`, the full protocol family, the raw-export guard;
- Write to folder writes only unexported lessons, exports only what reached the file, works from a library handle, and batches;
- Discard on every lesson, a removed skill removing all its lessons, and mixed counts on the page.

After merge (#734), a check against the code amended it:

- lessons files are written for the skills P5 delivered, not every held one, and a harvest walks `lessons-delivered/`;
- on Vims, the launch script adds the prompt under the same condition as P5's `--plugin-dir`;
- the Vims end harvest sits in `ends.rs::end`, so `end_sessions_of` is covered;
- the lessons sender reaches Vims through a `with_lessons` builder, and `Scope` does not change;
- a failed hide on Vims is the placeholder check;
- the `Edit` rule sits inside P5's `foundry/` grant;
- the Cut names the fake agent, the generated wire types and P5's files.

After PR #813 (issue #769), a check against the code amended it:

- removing a skill keeps its lessons while another held skill still has its name;
- the lesson removes after an upload or a skill removal stop at the first failure that is not a conflict;
- `taken` and `of_skill` live in `foundryd/src/api/lessons.rs`, beside the routes, and issue D does not edit `foundryd/src/lessons.rs`. `taken` keeps no copy of the holds rule: it reads the uploaded file once as `lessons::LessonsFile`, the type `lessons::holds` is built on, and asks that one read about each lesson (#988).

Version 3 answers round 2 (all three asked for the same four changes):

- an edited delivered line is captured as a lesson, and the test that said otherwise is replaced with a worked example;
- each session has its own root folder holding its skills and its delivered copies, removed whole;
- the session-end wait and the final harvest each get their own 10 seconds, in one spawned task;
- a Vims harvest is polled across passes, and stop or remove waits for it for at most 60 seconds;
- issue C owns the queue sender into `Factory::run` and lists `daemon.rs`; B and C list their test files.

Builds on P5 (skill library and delivery), specified in parallel. Its settled choices are used here: one plugin named `foundry` in a per-session skills folder `<data_dir>/sessions/<id>/skills/`, protocol 12, one picker for a skill or library folder whose handle P6 may use. Every seam taken from P5 is listed under "What P6 needs from P5".

## Why

Tom's skills get better through a loop. A session reads a skill's `references/field-lessons.md` before running the skill. At the end of the run it appends any lesson that passes one gate: "will this improve the next run of *this skill*?" Later, `apply-field-lesson` drains each lesson into the skill body or rejects it, and empties the file. 64 of Tom's skills have a lessons file today.

The loop depends on one path, `~/EA/skills/<name>/references/field-lessons.md`, and one rule in Tom's `~/AGENTS.md`. Neither exists on the VPS or on a Vims workspace. P5 delivers every uploaded skill into every session on every machine, so without this spec a skill used on the VPS never reads its lessons and never records new ones, and those runs teach the skill nothing.

## Goal

A skill delivered by Foundry keeps learning wherever it runs, and improvement still happens in the source folder.

- Every session reads a delivered skill's lessons before using the skill, and may append new ones.
- Foundry collects what sessions append, from every machine, and shows it on the Skills page.
- With one click, the person writes the new lessons back into the folder they uploaded from. They drain them there with `apply-field-lesson` and upload the skill again.
- A lesson stays in Foundry, and keeps reaching sessions, until an upload shows it was taken or the person discards it.

Exit criterion: on a two-machine fleet (Mac and VPS), a session on the VPS appends a lesson to a skill's lessons file, `<skills folder>/lessons/<name>.md`. Within a minute of the turn ending, the Skills page on the Mac shows "1 new lesson" for that skill, and a new session on the Mac reads that lesson in its delivered lessons file. Write to folder adds the lesson to `~/EA/skills/<name>/references/field-lessons.md` in Chrome. After `apply-field-lesson` and a re-upload, the Skills page shows no lessons for the skill, and a lesson captured between the write and the re-upload is still there as new.

## Scope

In:

- A fixed lessons rule appended to every session's system prompt, and a permission rule that lets a session write only the lessons files in its skills folder.
- Writing each delivered skill's lessons file, `<skills folder>/lessons/<name>.md`, as the uploaded `references/field-lessons.md` plus the held lessons.
- Harvesting appended lessons at each turn end and at session end, on host machines and on Vims.
- A `Lesson` shared setting on protocol 13, with add, export and remove edits.
- Routes to list, mark exported and discard lessons.
- Clearing taken lessons when a skill is uploaded again, and all lessons when a skill is removed and no other held skill has its name.
- On the Skills page: lesson counts, the lessons themselves, Write to folder, Write all, the download fallback and Discard.

Out:

- Draining lessons inside Foundry (an Improve button). Tom chose the source folder for v1.
- Editing a lesson's text in Foundry. Discard it, or edit it in the folder after writing it back.
- A per-lesson approval step before delivery. Lessons reach sessions at once, as they do in Tom's local loop (see Risks).
- Lessons for skills Foundry did not deliver: a repo's own `.claude/skills`, or skills installed on a machine.
- Capturing edits to anything other than the session's lessons files, `<skills folder>/lessons/<name>.md`. A session's changes to `SKILL.md` or other files in its copy, a `references/field-lessons.md` written inside the plugin included, are dropped with the folder.
- Changing Tom's `~/AGENTS.md`. A one-line follow-up for him is noted under Risks.

## Words

- A **held lesson** is an entry in `SharedSettings.lessons`.
- A **new lesson** is a held lesson with `exported == false`. A **written lesson** has `exported == true`.
- **Lesson order** for a skill is the lesson's setting stamp `seq`, then `LessonId`. An export restamps a lesson, so it can move later. `at` is shown, never sorted on (`AGENTS.md`).
- A skill is **held** when `SharedSettings.skills` (P5) has it. Every count, list and delivery below skips a lesson whose skill is not held.

## Design

### 1. How a session finds its lessons

Claude Code shows the model a skill's absolute folder when it loads the skill (P5's probe), so a session already knows where a delivered skill lives. What it lacks off Tom's Mac is the rule. Foundry carries the rule.

**The appended prompt.** A constant `LESSONS_PROMPT` in `lessons.rs`, with `<skills folder>` filled in per session:

> Each skill loaded from `<skills folder>/foundry` keeps its field lessons in one file, `<skills folder>/lessons/<skill name>.md`. Before you run such a skill, read that file in full if it exists, and apply it. When the skill's run ends, append a lesson there only if it will improve the next run of this skill on any project. A lesson about this repo, its product or its stack does not belong there. Write each lesson as one dated bullet starting at column 0 with `- `, at the end of the file. Do not edit or delete lines already in the file. This file is the skill's lessons path even where the skill's own text names `references/field-lessons.md` or any other path.

Host sessions get `--append-system-prompt <text>` in `Inner::launch` (`sessions/mod.rs`) when P5's `deliver` returned a `Delivery`. A session with no skills folder (no skill uploaded) gets neither the prompt nor the permission rule. On Vims the host cannot know whether the folder reached the box, so the choice is made there: P6 writes the prompt text, with the box's folder path filled in, to `<skills folder>/lessons-prompt.md` in the temp folder P5 tars, and `LAUNCH_SCRIPT` adds `--append-system-prompt "$(cat "$dir/skills/lessons-prompt.md")"` on every turn that gets P5's `--plugin-dir`, under the same turn-1 rule.

**The permission.** Manual and scheduled host sessions ran without `--dangerously-skip-permissions` until [session-permissions.md](session-permissions.md), SP10. P5's settings file puts `<skills folder>/foundry` in `permissions.additionalDirectories`, so any skill can read its own `references/` without a prompt (need 4). Claude Code 2.1.332 treats every file inside a `--plugin-dir` folder as sensitive: no allow rule or `PreToolUse` hook lets a default-mode session edit one, so the writable lessons file lives outside the plugin. P6 puts `<skills folder>/lessons` in `permissions.additionalDirectories`, beside P5's entry, and adds one entry to `permissions.allow`:

```
Edit(//<skills folder without its leading slash>/lessons/*.md)
```

No rule names a path inside `foundry/`.

A single leading `/` in a rule is relative to the settings file, so the absolute form is `//`. `Edit` covers both Edit and Write, so there is no `Write` rule. `settings_json` keeps its signature; a helper `allow_lessons(&mut Value, &Path)` adds the entry. An `#[ignore]` contract test in `tests/claude_contract.rs` confirms the form on the Claude Code version it runs (recorded in `docs/claude-code-contract.md`): `--append-system-prompt` takes effect in an interactive session, and a session in default mode, with `--plugin-dir` set, reads and appends `<skills folder>/lessons/<name>.md` with no prompt, creates nothing inside `foundry/`, and an edit to that skill's `SKILL.md` asks. If the test shows another form, the issue that adds it uses the form the test confirms. Vims turns skip permissions already.

**The delivered file.** After P5 writes a session's skills folder and before launch (need 3), P6 writes, for each skill in P5's `Delivery.skills` (a skill whose bundle did not arrive has no folder and gets no file), `<skills folder>/lessons/<name>.md` as:

- the uploaded file (the bundle's `references/field-lessons.md`, delivered by P5 at `foundry/skills/<name>/references/field-lessons.md`), or the stub `# <name> field lessons` when the upload had none;
- then each held lesson for the skill, new or written, that the text so far does not hold (§2 step 2), in lesson order. Before each one: a newline if the text so far does not end in one, then one blank line. A lesson written earlier in the same file counts, so two lessons with the same text are written once.

P6 removes the uploaded file from the plugin once it has read it, so no `references/field-lessons.md` is left inside `foundry/` for a skill's own text to point a session at.

It also writes a **delivered copy** of every lessons file it wrote, at `<skills folder>/lessons-delivered/<name>.md`. The skills folder is P5's `<data_dir>/sessions/<id>/skills/`, made for this one session and holding the `foundry/` plugin and nothing of any other session's (need 2). `lessons/` and `lessons-delivered/` sit beside the plugin, outside it; `lessons-delivered/` is outside the `Edit` rule. The copy is what a harvest compares against, and it never changes during the session. On Vims, the skills folder lives inside the Vims workspace, so any machine that takes the run over can harvest it.

### 2. Capture

**A harvest** walks `lessons-delivered/`. For each `<name>.md` there, it reads `lessons/<name>.md` and goes on when the bytes differ from the copy. It reads only regular files (`symlink_metadata().is_file()` on the host, `find -type f` on Vims) and at most the copy's length plus 256 KB. For each changed file, after replacing `\r\n` with `\n`:

1. **The added text.** If the file starts with the delivered copy, it is everything after the copy. Otherwise it is the file's lines whose text no line of the copy has, in file order, with blank lines kept only between two such lines. A delivered line the session edited has new text, so it is captured as a lesson, and a deleted line gives nothing. The prompt says not to edit, and Discard removes such a lesson.
2. **Lessons.** The added text is split before each line that starts at column 0 with `- `, `* `, `#`, or digits followed by `. `. Each piece, trimmed of blank lines at both ends, is one lesson. Blank lines and indented lines inside a piece stay in it. A section whose body has column-0 bullets splits into several lessons. Its text is still kept, and Write to folder puts the pieces back in the same order. The same split over a whole lessons file gives the file's **entries**. A lessons file **holds** a lesson when, after dropping a leading byte order mark and replacing `\r\n` with `\n`, one of its entries equals the lesson's text, or the text stands in it as a block of whole lines with a blank line or the file's start before it and a blank line or the file's end after it, which is how delivery and Write to folder append a lesson. A blank line holds only what JavaScript's `trim` removes. A lesson whose text is only part of an entry or a block is not held. Delivery, Write to folder (`web/src/lessonWrite.ts`) and Re-upload (`api::lessons::taken`) all use this rule, and no other.
3. **Hiding.** Each lesson's text goes through `Inner::hider().hide_body` (`sessions/turns.rs`): the daemon's secret store plus the live values. `hide_body` is used, not `Hider::hide`, because it fails when the store cannot be read, where `hide` returns the placeholder. The session-end task builds its `Hider` before the live entry is removed, adding the session's token and given values with `Hider::also`, so they are still hidden after removal. At restart, `Inner::end` adopts with a fresh token, so it reads the session's real token with `claude::curl_token` and its given file, as `take_up` does. When `hide_body` fails, the harvest stops, adds nothing and logs it, and the next harvest tries again. On Vims the worker hides with `Scope.hide`, which cannot fail: when the store cannot be read it returns `HIDDEN_UNREADABLE` (`secrets.rs`). The worker treats an output equal to that placeholder, from an input that was not, as the same failure, which is the check `hide_body` makes.
4. **Limits.** A lesson empty after trimming is skipped. One over 4096 bytes is dropped and logged with its skill and length, never its text.
5. **Id.** `lessons::id(session, skill, text)`: SHA-256 (`ring`) over the session UUID's 16 bytes, then for each of skill and text a `u32` big-endian byte length and its UTF-8 bytes. The first 16 bytes are the id.
6. **Send.** A lesson whose id the local copy already holds a stamp for, live or removed, is skipped. Every other one goes to the lessons queue as an `AddLesson` with `project` from the session's workspace (`None` when that workspace is not held; on Vims, `Scope.project`) and `at` this machine's wall clock.

A worked example. Delivered copy `# x field lessons\n- old\n`. The file is `# x field lessons\n- old edited\n- new\n`. It does not start with the copy, so the added text is `- old edited\n- new`, split into two lessons.

Because a second bullet appended under the first one is its own lesson, the first keeps its id, and a repeat harvest sends nothing new. The delivered copy never changes during a session.

**The lessons queue.** `lessons::Queue` is an unbounded channel of `AddLesson` edits. `daemon.rs` makes it before `Sessions::new`, hands the sender to `Sessions` (`with_lessons(sender)`, beside `with_secrets`) and to the factory's Vims host, and spawns its consumer after the coordinator is built. The consumer sends each through its `lessons::Edits` port, which `Coordinator` implements with `Coordinator::edit`, and the coordinator sorts each refusal into a `lessons::NotAdded`. `Refused`, `NoAnswer`, `NotLinked` and the Rollout refusal below come back as `NotAdded::Again`, which puts it back at the end of the queue after 30 seconds, up to 10 tries; then it is given up and warned without its text. The Rollout refusal is a `Conflict` whose reason holds the coordinator's private `LESSON_ROLLOUT` phrase ("cannot add a lesson while"), the one phrase every refusal of an add for a peer behind protocol 13 carries. Its id stays pending while it waits, so a harvest in between does not queue it twice. Every other `Conflict` (a held id, a skill not held, a bad length, the cap) and `Older` cannot pass on a later try, so they come back as `NotAdded::Refused` and are logged at debug and dropped. Nothing waits on the queue, so `adopt()` and `event_locked` never block on the coordinator. An add given up, for example while a peer is still below protocol 13, is sent again by the next harvest of a file that still holds it, because the local copy still holds no stamp for it.

**When, on host sessions.**

- **At each turn end.** In `Inner::event_locked` (`sessions/mod.rs`), after `next_state` is applied for `Event::Hook(Hook::Stop | Hook::StopAwaitingBackground)`, whether or not it wrote a change (`StopAwaitingBackground` usually stays Working), the session spawns a harvest on the blocking pool. `event_locked` takes `&self`, so the task holds owned clones of the store, the hider, the folder and the sender. This covers manual, scheduled and factory sessions. One harvest runs per session at a time. A turn end that arrives while one runs sets a flag, and one more harvest runs after it.
- **At session end.** On `Event::Exited` in `event_locked`, or in `Inner::end` for a terminal found gone at restart, the session first takes its token and given values and builds the end `Hider` with `Hider::also` (step 3), then removes the live entry at once as today, then spawns one task in place of the direct `remove_files` call. The task waits up to 10 seconds for a running harvest, abandoning it on timeout. It then always runs one final harvest with its own 10 seconds, and then runs `skills::end` and `remove_files`, in P5's order (need 1), whatever the harvest's outcome. That covers an exit, an archive (which kills the terminal and goes through the same end) and a restart. A turn end after the exit starts nothing.

**When, on Vims.** A Vims turn has no hook and no follower today. `settle`, during the view read, records a turn as `TurnSeen::Ended`. The worker harvests through the existing `poll_exec`, which returns `Pending` while an exec runs and keeps it in its slot:

- **After a turn.** In `tidy_turns` (`factory/vims/worker/turns.rs`), for a workspace whose newest ended turn is above its harvested turn, the worker starts one keyless harvest exec, `Slot::Harvest`, and polls it on later passes. When it is `Done`, the worker parses it, sends the adds and sets the workspace's harvested turn in `VimsState` to that turn. When it fails, ends, or its output does not parse, the harvested turn stays, so the next pass starts it again.
- **At session end.** In `factory/vims/worker/ends.rs::end`, after `end_turn` and before any `Step::Stop` or `Step::Remove` is driven, a workspace that has had a turn and is not yet end-harvested gets one more harvest, `Slot::EndHarvest`, only while the workspace is running. `end_sessions_of` goes through `end`, so a session it ends is harvested too. The end harvest is sent only once `end_turn` has ended the newest turn. While the workspace is shown running, `end` waits for that for at most five of the workspace's own passes (`TURN_END_PASSES` in `factory/vims/worker/turns.rs`), and then sends the harvest anyway and logs it. What `end` does next waits while the harvest is `Pending`, for at most 60 seconds from when it was first sent. An end harvest with no answer, or whose `Done` output cannot be read or taken (a failed parse, an unreadable secret store), is sent again inside the same 60 seconds from the first send. A `Done` whose lessons are taken, a harvest that ends without them or that Vims refuses, a workspace that is not running, or the end of those 60 seconds marks the workspace end-harvested in `VimsState`, and teardown goes on. The end harvest is never first sent to a workspace that is not shown running, so teardown does not wait on an asleep or unreachable one; once it is sent, teardown waits at most those 60 seconds, even when the workspace then stops answering.
- **Before a rest.** A rest (`rest_of` in `factory/vims/worker/ends.rs`) of a workspace whose newest ended turn is above its harvested turn first harvests that turn, as after a turn. It waits while that turn harvest is in flight, or while the workspace runs and the lease is held, for at most 60 seconds from when the rest first waited on that turn (`harvest_before_rest` and `owed_before_rest` in `factory/vims/worker/turns.rs`), so the last build turn's lessons are not lost before the gate's rest. While it waits, the run waits with the reason. After 60 seconds it logs it and the rest goes on. The wait's start is then cleared, so a later pass that tries the rest again before its pause is done, with that turn still not harvested, waits up to another 60 seconds. A turn not harvested once the workspace is at rest is harvested only if the workspace wakes.

The harvest exec runs a script, `HARVEST_SCRIPT` in `factory/vims/turns.rs`, that compares each lessons file with its delivered copy (`cmp -s`), skips a file that is not regular or is more than 256 KB longer than its copy, and prints:

```
FOUNDRY-LESSONS-BEGIN
<skill name> <byte length of the file>
<exactly that many bytes>
...
FOUNDRY-LESSONS-END
```

The parser skips everything before the begin line (login-shell noise), reads each entry by its length, so a file holding the marker text still parses, and stops at the end line. A short read, a length that overruns, or a missing end line is a failed parse, not an empty one, so the harvested turn stays. The script also prints each changed file's delivered copy in a second block of the same shape, `FOUNDRY-DELIVERED-BEGIN` / `-END`, so the host needs no state. The worker is synchronous inside `spawn_blocking`. It sends adds through the queue's sender, which never blocks. `VimsWorker` gets the sender through a `with_lessons` builder, like P5's `with_skills`, and `Factory::run` passes it through. `Scope` does not change, so `pass.rs`'s `Scope` literal and the host trait stay as they are. P2e may move Vims sessions onto the host path later. Until then this is the Vims path.

**Failure.** A harvest that fails at a turn end is logged and runs again at the next one. One that fails or times out at session end is logged, and the folder is still removed. On Vims, an end harvest with no answer, or whose `Done` output cannot be read or taken (a failed parse, an unreadable secret store), is sent again inside the same 60 seconds from the first send, and teardown goes on once those 60 seconds end. Lessons are lost only when a machine or Vims workspace disappears between a session's last harvest and its end, when a Vims end harvest's 60 seconds end before its lessons are taken, when the five-pass wait gives up on a newest turn that has not ended and that turn writes lessons after the end harvest has read them, when a Vims rest's 60 seconds end before its turn is harvested and the workspace is not woken again, or when a queued add runs out of tries. The acting coordinator refuses every `AddLesson` while a listed machine's protocol is not known to it. It reads back the protocol of the last link to each listed machine when its daemon starts (ADR 0098), so that happens only while a listed machine has never linked to it, not for one asleep through the coordinator's restart. A session-end add refused through that whole retry window (10 tries, 30 s apart) is lost, since its folder is gone; a turn-end add is sent again by the next harvest. A daemon restart drops what its queue still holds.

### 3. Storage and merge

`foundry-proto/src/ids.rs` gains `LessonId([u8; 16])`. It is shown and serialised as 32 lowercase hex characters, and parsing accepts only that. `foundry-proto/src/settings.rs` gains:

```rust
pub struct Lesson {
    pub id: LessonId,
    pub skill: String,             // a held Skill's name
    pub text: String,              // trimmed, 1..=4096 bytes
    pub session: SessionId,
    pub project: Option<ProjectId>,
    pub at: u64,                   // ms since epoch, display only
    pub exported: bool,
}
```

`SharedSettings.lessons` is a `BTreeMap<LessonId, Lesson>`, skipped when empty. The setting key is `lesson:<hex id>`. Hashing lives in a new `foundryd/src/lessons.rs`. `foundryd` already declares `ring`. `foundry-proto` adds no dependency.

There are three edits, each stamping `SettingKey::Lesson(id)`:

- `AddLesson { lesson }`. `breaks` refuses it when this copy holds a stamp for the id, live or removed; when the skill is not held; when the trimmed text is empty or over 4096 bytes; or when the skill already has 50 held lessons, new and written together. Otherwise it holds with `exported: false`, whatever the request carried.
- `ExportLesson { id }`. Refused when the lesson is not held. `breaks` rewrites it to `Verdict::Holds(Edit::AddLesson { lesson })` carrying the held value with `exported: true`. That rewrite skips the held-id and cap checks. If `numbered` is ever handed a raw `ExportLesson`, it leaves the held value in place and never removes it, as P4's guard does for `PauseSchedule`. A test pins this.
- `RemoveLesson { id }`. Refused when the lesson is not held.

Refusals are `CoordinatorError::Conflict` with field `"lesson"`. Only the coordinator tells the Rollout refusal apart, by the `LESSON_ROLLOUT` phrase in its reason, when its `From<CoordinatorError> for NotAdded` sorts it as `NotAdded::Again`; the lessons queue puts that one back (§2).

**Merge.** Each lesson is its own key, so two sessions appending to one skill on two machines make two records, and the per-key merge is a union. Exceptions:

- When both copies hold a lesson, `exported` is the OR of the two. Every other field follows the higher stamp.
- A removed lesson stays removed, whatever the stamps, as P4's removed schedule does.
- A lesson key never raises an overwritten item. A lesson has nothing a person edits.

A merge may leave a skill with more than 50 lessons. That is allowed. The cap only refuses new adds.

**Protocol 13.** Main is at 10, open PR #733 takes 11 (`HOST_GATES_SINCE`) and P5 takes 12 (`SKILLS_SINCE`). `PROTOCOL` becomes 13 and `LESSONS_SINCE = 13` sits beside `SKILLS_SINCE`. If 13 is taken by the time issue A is built, A takes the next free number, and every 13 and frozen 12 below shifts with it. `SettingKey` gains `is_lesson()`, and `since()` returns 13 for it. The family copies P4's at each site:

- in `settings.rs`: the `lessons` field and `lesson_seen`; `SettingKey`'s variant, `is_lesson`, `since`, `Display` and `FromStr`; `SettingValue::Lesson`; the three edits and their `key` and `value` arms;
- a `lesson_seen` map, raised by `numbered` as it raises `schedule_seen`, judged by `merge`'s `seen` closure for lesson keys, and copied by the `is_top` rebuild;
- a `lesson_removed` arm in `merge`'s removed check, beside `schedule_removed`;
- the coordinator's `keys`, `get` and `put` arms;
- `for_protocol` dropping lesson values, stamps, overwritten items and `lesson_seen` below 13;
- `keep_lessons`, so a copy merged from an older peer leaves held lessons as they are;
- a lesson branch in the older-peer text (`older`) and in the refusal to forward a lesson edit to an acting machine below 13 (`passed_on_refusal`);
- the `messages.rs` asserts, and a frozen protocol 12 parser test in `settings.rs`;
- `web/src/generated/wire.ts`, regenerated from `foundry-proto/src/wire_ts.rs` with `FOUNDRY_BLESS=1 cargo nextest run -p foundry-proto wire_ts`.

**Rollout.** `AddLesson` (as sent, before any rewrite) is refused until every machine in the list speaks 13, as `behind` refuses P4's create. An unknown peer protocol counts as not yet. The queue never waits on this: it puts a refused add back after 30 seconds, up to 10 tries, and keeps its id pending meanwhile, so a harvest in between does not queue it again. An add given up after its last try has no stamp, so a later harvest of a file that still holds it sends it again. Export and remove need only the acting machine. Until then harvests keep re-sending from the file, and sessions still read the uploaded lessons.

`attention.rs` matches `SettingKey::Lesson` and `SettingValue::Lesson` with the text `a lesson for <skill>`, never quoting the lesson. The key carries only the id, so the skill comes from the held lesson, as `SettingKey::Schedule` finds its schedule, and the text is `a skill lesson` when none is held.

### 4. Write-back, re-upload and removal

**Write to folder** writes a skill's **new** lessons only. A written lesson is already in the folder, or was drained from it, so writing it again would undo `apply-field-lesson`.

1. Get the directory handle P5's upload stored in IndexedDB. For a skill folder, the lessons file is `references/field-lessons.md` under it. For a library folder, it is `<skill's relative path>/references/field-lessons.md`. Call `requestPermission({ mode: "readwrite" })` on that handle.
2. Read the lessons file, creating `references/` and the file with the stub title when missing.
3. Append, in lesson order, each new lesson the file does not already hold (§2 step 2), with the same separators as the delivered file. A lesson appended earlier in the same write counts as held. Write the file and close it.
4. Only after the close succeeds, send the ids appended plus those the file already held to `POST /api/lessons/exported`, in batches of at most 500. If the write throws, send nothing for that skill.

**No handle in this browser** (another browser or machine, cleared site data, or `NotFoundError` on the stored one): the row's button opens `showDirectoryPicker`. A picked folder with `SKILL.md` is matched by the name its frontmatter gives, read with P5's frontmatter reader (`frontmatterName`) and kept only when it fits P5's name pattern. When the file cannot be read, or the reader finds no name that fits, it is matched by the folder's own name. When that name is the row's skill, the folder is used as the skill folder. Otherwise, one with `<name>/SKILL.md` as a child is used as a library folder when that child is the skill's: its `SKILL.md` frontmatter, read the same way, gives the name `<name>` or no name that fits (the child folder is already named `<name>`). When it gives `<other>`, the page shows "That folder's <name>/SKILL.md holds the skill <other>, not <name>." and writes and exports nothing. A folder with `SKILL.md` that is neither writes and exports nothing. It shows "That folder holds the skill <other>, not <name>." when its frontmatter gave the name `<other>`, and "That folder's SKILL.md gives no skill name this page can read, and the folder is not named <name>." when it was matched by the folder's name, so the page never names a skill it did not read. Appended to another skill's file, the lessons would be marked written, and the next upload of `<name>` would drop them though its folder never held them. Anything else shows "That folder has neither SKILL.md nor <name>/SKILL.md." The folder-name fallback keeps a skill writable from a folder named like it when the browser misreads its frontmatter, such as `name: review # reviewer`, since P5's browser read is a preview and the daemon's YAML check decides the name. The new handle is used once and not stored, since P5 owns handles.

**Write all**, shown when more than one skill has new lessons and the browser has File System Access, asks permission on each distinct stored handle (once for a library), writes every skill it can reach, and sends each skill's export as soon as that skill's file is closed. It reports `Wrote 7 lessons to 3 skills. 2 skills were not written.`, leaving out the second sentence when it would be 0. A skill that was not written, for any reason, keeps its row button, which can open the picker. One click never opens more than one picker, since the first uses the click's activation.

**A cancelled picker** (`AbortError`) does nothing. Denied permission or a failed write shows the error inline on the row (`role="alert"`) and exports nothing.

**No File System Access** (Firefox, Safari). Each row's button reads "Download N lessons". It downloads `<name>-field-lessons.md`, holding exactly the bytes Write to folder would have appended, so pasting it at the end of the file gives the same result. It then marks those lessons exported. Write all is not shown. The button's title says the next upload drops downloaded lessons whether or not they were pasted.

**Re-upload.** On every upload of a held name, including one whose bundle is unchanged (need 6), the upload route calls `api::lessons::taken(settings, skill, new_lessons_file)`. It returns the held lessons of that skill that are written, or that the new `references/field-lessons.md` holds (§2 step 2). The route sends `RemoveLesson` for each. A failed remove is logged and the upload still succeeds. A conflict skips only its own lesson; any other failure stops the removes after it, which are logged as not sent. Every new lesson the file does not hold stays and is delivered on top of the new base. Those were captured after the last write, so an upload drops no new lesson the person has not taken.

**Removal.** When P5 removes a skill, its route reads the skill's name from the local copy before the `RemoveSkill`. After it, the route removes every held lesson of that name (`api::lessons::of_skill`), unless another held skill still has the name, and then it removes none. Two creates of one name on the two sides of a split leave two skills with that name, and a lesson belongs to a skill by name. Removing them all would drop the new lessons of the skill that stays, against "Re-upload": an upload drops no new lesson the person has not taken. The check skips the removed skill's own id, so a copy that still holds the removed skill removes the lessons as well. A failed remove is logged as on an upload, and the route still answers `204`. Any that escape, such as a lesson added on the far side of a split, are skipped everywhere because their skill is not held. A later upload under the same name removes them through `taken` once they are written, and Discard removes them on sight once the skill's row exists again.

**Discard** works on every lesson, new or written. A written lesson the person rejected locally, with a stub file that makes the next upload unchanged, can still be removed.

### 5. API

`crates/foundryd/src/api/lessons.rs`, built as `lessons::router(coordinator, store)` like `schedules::router`, and mounted in `daemon.rs` with `api::same_site`.

- `GET /api/lessons` returns `{"lessons":[...]}`: every held lesson whose skill is held, sorted by skill name then lesson order. Each entry adds `project_name`, the held project's name or `null`.
- `POST /api/lessons/exported` takes `{"ids":[...]}`. Malformed ids or more than 500 are `422`. It drops duplicates and ids the local copy does not hold or already holds as written, then sends one `ExportLesson` per id. A `Conflict` on one id is skipped. Any other coordinator error stops the batch and goes through `edit_status`. It answers `204`.
- `POST /api/lessons/{id}/remove` answers `204`. An id the local copy does not hold is `404`. Coordinator refusals go through `edit_status`.

No route adds a lesson. Only a harvest adds one.

### 6. The Skills page

P5 builds Settings → Skills. P6 adds to it. Every count below includes only lessons whose skill is held.

- **The nav entry** has the new-lesson count as a badge when it is above 0: `3 new`, named `3 new lessons`. The summary stays `14 skills`.
- **A band at the top**, while any lesson is new: `3 new lessons in 2 skills. Write them to your skill folders, then run apply-field-lesson there and upload again.` It carries Write all where that is shown.
- **Each skill row** shows `2 new lessons` when it has new ones, and `3 written, waiting for upload` when it has written ones. A row with both shows both. Rows with new lessons come first, then rows with only written ones, then the rest. P5's order holds inside each group.
- **An open row** lists its new lessons, then its written ones under "Written to folder". Each shows the text (first three lines, expandable), the project name, `at` as a date, and Discard after a confirm. The row's button is Write N lessons to folder, or Download N lessons, while it has new lessons. On success the row says `Wrote 2 lessons to field-lessons.md`.

The page fetches `GET /api/lessons`, and fetches again whenever `state.settings.seq` changes and after each of its own calls, as `SettingsSchedules.tsx` does. A row for a skill with no lessons is unchanged. New calls live in `web/src/lessonsApi.ts`. `web/src/api.ts` only re-exports `Lesson` and `LessonId` from `./generated/wire`, which issue A regenerates.

### What P6 needs from P5

Logged in `decisions.md` as `[c] needs from b`:

1. A session-end point, on host and Vims, that runs before the per-session skills folder is removed, and on host also in `Inner::end` at restart.
2. The per-session skills folder `<data_dir>/sessions/<id>/skills/`, derived from the session id so it is found after a restart, holding the `foundry/` plugin (`foundry/skills/<name>/`) and nothing of any other session's, with room for P6's `lessons-delivered/` beside the plugin. P5 passes `--plugin-dir <skills folder>/foundry`, the plugin itself, so `lessons-delivered/` is never loaded as a plugin. P5 removes the skills folder whole at session end (need 1) and on a failed start (`Inner::discard`). On Vims, the same inside the workspace.
3. A step after P5 writes the folder and before launch, on host and Vims, where P6 writes lessons files, delivered copies and, on Vims, `lessons-prompt.md`. P5's `Delivery.skills` names what was delivered.
4. P5's settings file puts `<skills folder>/foundry` in `permissions.additionalDirectories`. P6 adds `<skills folder>/lessons` beside it and its one `Edit` rule on that folder.
5. P5's upload keeps each picked handle in IndexedDB, with each skill's path relative to it. Settled by P5: one picker, skill or library folder.
6. A call into P6 on every upload of a held name, even an unchanged one, with the new bundle's `references/field-lessons.md`, and a call on every skill removal.

If P5 settles any of these differently, this section and the Cut change with it.

## Risks

- **A lesson reaches every project at once.** A session in one repo can write a lesson that every later session, in every repo, reads as an instruction. Tom's local loop has the same property, since every session writes to `~/EA/skills`. A repo with untrusted issues could use it to plant instructions. The Skills page shows each lesson with its project, Discard removes one everywhere from the next session start, and the 50-lesson cap bounds the volume. If this becomes a real attack, a later spec can hold lessons from factory sessions until a person accepts them.
- **Sessions write lessons that fail the gate.** The prompt carries the gate, but agents over-capture. Discard and the cap keep this cheap, and `apply-field-lesson` rejects the rest.
- **On Tom's Mac, a skill can load twice.** Tom's hub skills in `~/.claude/skills` and Foundry's copy can both load. A session that runs the hub copy writes lessons into `~/EA/skills`. That is the source, so nothing is lost, but Foundry does not see them. A one-line change to Tom's `~/AGENTS.md` ("the lessons file beside the skill's `SKILL.md`") would make his rule match Foundry's. That change is his.
- **Downloads are trusted.** A downloaded lesson is marked exported, and the next upload drops it whether or not it was pasted.
- **Lessons can be lost** when a machine or Vims workspace disappears mid-session (only those since the last harvest), or when the coordinator stays unreachable through 10 queue tries after a session ended.
- **Removed lessons leave stamps.** Every removed lesson keeps a stamp in shared settings forever, as removed schedules do, and lesson text travels in every settings sync. At the 50-lesson cap and 4 KB per lesson, one skill holds at most 200 KB of text. Tom's 64 lessons files total 38 KB today.
- **A section split by bullets.** A lesson written as a heading with column-0 bullets or numbered lines in its body is held as several lessons. Its text and order survive, but the counts read higher and Discard removes one piece at a time. A column-0 paragraph added under an earlier bullet in a later turn gives that bullet a new id, so both versions are held.
- **An edited line is a lesson.** A session that edits a delivered line, against the prompt, has the new text captured. Discard removes it.
- **The protocol bump.** No lesson is recorded until every listed machine runs protocol 13.

## Cut

Five issues. Every issue waits on the P5 issue that provides its seam; the P5 numbers go into the blockers when P5's issues are filed.

| # | Issue | Files | Blocked by |
|---|-------|-------|------------|
| A | Protocol 13: `LessonId`, `Lesson`, the three edits, the `breaks` rules and rewrite, the raw-export guard, the merge exceptions, the gating family, the add-only rollout rule, the attention text | `foundry-proto/src/{ids,messages,settings,wire_ts}.rs`, `web/src/generated/wire.ts`, `foundryd/src/coordinator.rs`, `foundryd/src/attention.rs`, `foundryd/tests/fleet/coordinator.rs` | P5's `Skill` setting issue |
| B | Host delivery and capture: `LESSONS_PROMPT`, `allow_lessons` and its contract test, delivered files and copies, the pure harvest and id (`lessons.rs`), the queue, `Sessions::with_lessons` and the consumer, turn-end and session-end harvests | `foundryd/src/lib.rs`, a new `foundryd/src/lessons.rs`, `foundryd/src/sessions/{mod,claude,turns,tests}.rs`, `foundryd/src/daemon.rs`, `foundryd/tests/claude_contract.rs`, `crates/foundry-fake-agent/src/main.rs` (accepts and ignores `--append-system-prompt`, as it does `--plugin-dir`) | A, P5's host delivery issue |
| C | Vims: `lessons-prompt.md` and the prompt flag in `LAUNCH_SCRIPT`, delivered files and copies in the workspace, `HARVEST_SCRIPT` and its parser, the polled harvests in `tidy_turns` and in `ends.rs::end` and their `VimsState` marks, the `with_lessons` builder passed through `Factory::run` | `foundryd/src/factory/vims/{turns,worker,fake}.rs`, `foundryd/src/factory/vims/turns/tests.rs`, `foundryd/src/factory/vims/worker/{turns,ends,tests}.rs`, `foundryd/src/factory/vims/worker/tests/turns.rs`, `foundryd/src/factory/mod.rs`, `foundryd/src/daemon.rs` (the `Factory::run` call), `foundryd/src/lessons.rs` (the parser) | B, P5's Vims delivery issue |
| D | API, re-upload and removal: the three routes and their mount, `api::lessons::taken` and `api::lessons::of_skill` and their calls from P5's upload and remove routes | `foundryd/src/api/mod.rs` (`pub mod lessons;`), a new `foundryd/src/api/lessons.rs` (the routes, `taken` and `of_skill`), `foundryd/src/daemon.rs` (mount), `foundryd/src/api/skills.rs` (P5's upload and remove routes) | A, P5's upload issue |
| E | UI: counts, band, rows, Discard, Write to folder, Write all and Download | `web/src/{api,lessonsApi,settingsNav}.ts`, `web/src/SettingsPage.tsx`, `web/src/SettingsSkills.tsx` (P5's Skills page), a new `web/src/lessonWrite.ts` (File System Access and download), and their tests | D, P5's Skills page issue |

B and D both edit `daemon.rs`, at different places, and D can be built beside B. D does not edit `lessons.rs`. C waits for B because it uses B's queue and harvest.

## Tests

- **Unit, harvest** (`lessons.rs`):
  - One appended bullet gives one lesson.
  - A second bullet appended on the next line, in a later turn, gives the first lesson's id again plus one new id.
  - A heading with a paragraph and a blank line inside it stays one lesson.
  - A file the session rewrote in another order gives only the lines whose text the copy lacks.
  - The worked example in section 2 gives exactly two lessons, `- old edited` and `- new`. A deleted delivered line gives nothing.
  - A file over the read cap and a symlink are skipped. A lessons file for a skill with no delivered copy is not read.
  - A bullet appended to `lessons/<name>.md` is harvested; a file written inside the plugin is not read.
  - A lesson over 4096 bytes is dropped and logged without its text. A known secret and the session's own token are hidden. An unreadable store adds nothing, on the host through `hide_body` and on Vims through the placeholder check.
  - The id is stable across runs for the same session, skill and text, and differs for another session.
  - An id the local copy holds, live or removed, is not sent.
- **Unit, delivered file:** the file and its copy written outside `foundry/`, and the uploaded file inside the plugin gone after `prepare`; files only for skills in `Delivery.skills`, none for a held skill that was not delivered; the stub when no file and no lessons; held lessons appended in lesson order, new and written alike; a lesson the uploaded file holds (§2 step 2) not appended, and one that is only part of a longer entry or block in it appended; two lessons with one text written once, and a lesson held by one appended earlier in the same file not appended; a file without a trailing newline gets one before the blank line.
- **Unit, edits:** each `AddLesson` refusal (held id, removed id, unknown skill, empty or long text, the 51st lesson); `exported` forced false on add; the export rewrite skipping the cap; the raw-export guard in `numbered`; the OR merge; removed stays removed; no overwritten item; every gating site; the add-only rollout rule with an unknown peer protocol.
- **Unit, `taken` and `of_skill`:** written lessons go; lessons the new file holds as an entry or a block go; a new lesson absent from the new file, or only part of a longer entry or block in it, stays; a CRLF file reads as its LF form; removal takes all.
- **Sessions:** the argv carries `--append-system-prompt` with the folder; no folder, no prompt and no rule; `permissions.allow` holds P6's one `Edit` entry, scoped to `<skills folder>/lessons/*.md`, and `permissions.additionalDirectories` holds `<skills folder>/lessons`, beside whatever entries other pieces add, and P6 adds no other entry; a `Stop` hook on a manual session runs a harvest; a turn end during a running harvest runs exactly one more; an exit waits for a running harvest, harvests again, then removes the folder; a running harvest that outlasts its 10 seconds is abandoned and the final harvest still runs; a failed end harvest still removes it; the session's token is hidden in the end harvest after the live entry is gone; a restart that finds the terminal gone harvests with the given values held; an add queued before the coordinator exists is sent once it does; a refused add is sent again after 30 seconds and accepted, an add refused 10 times is given up, and a refused add's id stays pending while it waits.
- **Daemon** (`tests/daemon.rs`): a lesson appended by a session the daemon started reaches the held `Lesson` settings within a bounded wait.
- **Contract** (`#[ignore]`, `FOUNDRY_CONTRACT=1`), with `--plugin-dir` set and a skill whose `SKILL.md` names `references/field-lessons.md`: `--append-system-prompt` reaches an interactive session; a default-mode session reads and appends `<skills folder>/lessons/<name>.md` with no prompt; nothing is created inside `foundry/`; an edit to `SKILL.md` asks.
- **Vims:** `LAUNCH_SCRIPT` adds the prompt flag on exactly the turns that get `--plugin-dir`, reading `lessons-prompt.md`; `end` harvests after `end_turn` and before stop, including a session ended through `end_sessions_of`; the harvest parser on zero, one and several files, with login noise before the marker and a file holding the marker text; a harvest after a takeover uses the copies from the workspace; a `Pending` harvest is polled on the next pass and the turn is marked harvested only on `Done`; unparseable output leaves the turn to be harvested again; stop waits on a `Pending` end harvest and goes on after 60 seconds; no harvest before stop when the workspace is asleep.
- **Route:** each route's success; `404`; `422` for a bad id and for 501 ids; an export batch with one id discarded elsewhere still exports the rest; removing one of two skills that share a name removes no lesson, also when another machine numbers the removal and the local copy still holds the removed skill.
- **Component:** the nav summary; the band; row chips for new, written and both, and row order; Discard with its confirm on both kinds; Write to folder with a fake handle (appends only new lessons, skips a lesson the file already holds as an entry or a block, sends ids only after close, sends nothing on a throw); a library handle resolving the relative path; the re-pick accepting the skill's own folder by frontmatter name, or by folder name when `SKILL.md` gives no name that fits or cannot be read, and a library folder, even one whose own `SKILL.md` names another skill, by its `<name>/SKILL.md` frontmatter name or by the child's folder name; refusing another skill's folder with the copy for a read name or for a folder name, and a library whose `<name>/SKILL.md` names another skill with its copy, each with nothing written or exported, and any other folder; Write all with one reachable and one unreachable skill; `AbortError` silent; Download's bytes; Firefox mode without Write all; an empty page unchanged.
- **Fleet.** With two machines: a lesson added on one shows in the other's copy; one skill gets a lesson on each side of a split and both survive the merge; a lesson removed on one side stays removed after an export on the other.
