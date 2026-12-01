# P5: Skill library and delivery

Product: Foundry, a dark software factory that also runs manual sessions.

Status: draft for Tom's review, 2026-12-01. Every design choice below was settled with Tom in the brainstorm and is logged as `[b]` in the shared decisions log. P6 (`P6-skill-lessons.md`, the field-lessons loop) builds on the seams named under "Seams for P6". The paste-trap fix that lets a long first prompt start with `/<skill>` is its own issue and is not part of this spec.

## Why

Scheduled tasks (P4) and New task sessions start Claude Code with a prompt and nothing else. A repo's own `.claude/skills` reaches every machine because a workspace is a checkout. Tom's personal and cross-project skills do not. They live in `~/EA/skills` on one Mac, and the VPS and every Vims workspace have none of them. A schedule that says `/weekly-deps` works on the Mac and fails everywhere else.

Foundry also must not depend on what a machine has installed. The `factory-build` check (`MachineHeld.skill`) is that pattern, and P5 does not copy it.

## Goal

A person adds a skill to Foundry once, from Settings, by picking the folder it lives in. From then on every Claude Code session Foundry starts, on any machine (Mac, VPS or Vims), in any slot, has it: a scheduled run, a New task session with no factory, and a factory build. A session reaches a skill in both of Claude Code's usual ways:

- by slash command, `/foundry:<name>`, or the bare `/<name>` when the repo has no skill of that name;
- by the model choosing it from its description, with only the name and description in context until the skill is used.

Exit criterion: on a two-machine fleet (Mac and VPS), Tom uploads `~/EA/skills` from Chrome on the Mac. The review list shows the four skills over 10 MB as refused, each with its largest files, and imports the rest. A schedule set for the next minute, with the prompt `/foundry:<skill> ...`, runs on the VPS, and the session uses the skill. A New task session on the VPS whose prompt describes a skill's job, without naming it, uses that skill. Re-uploading one skill with a changed `SKILL.md` gives the next session the new text, while a session already running keeps the old copy.

## Scope

In:

- A `Skill` shared setting on protocol 11: name, description, digest, size and file count. Edits to put (create or replace) and remove.
- Bundles: a canonical uncompressed tar per skill, stored on each machine by digest, fetched from a peer when missing.
- Delivery: per session, a plugin folder named `foundry` holding every skill, passed as `claude --plugin-dir`, on host sessions and Vims sessions.
- Routes to upload, remove and fetch a bundle chunk.
- Settings → Skills: one picker for a skill folder or a library folder, a review list, sequential import, the library list and Remove.
- The seams P6 needs.

Out:

- Skills from a git repo or URL. Upload only, for v1.
- Per-schedule or per-task skill lists. Every skill is in every session. A prompt names a skill, or the model chooses one.
- Editing a skill in Foundry. Change the source folder and upload it again.
- Versions and rollback. A re-upload replaces.
- Honouring a skill's `.gitignore`. The ignore list is fixed (see Upload).
- `<input webkitdirectory>`. It reads every file, `node_modules` included, before Foundry can skip any, and gives no folder handle for P6.
- A per-box digest cache on Vims. Each Vims session start sends the whole folder (see Risks).
- Retiring `MachineHeld.skill` and the `factory-build` install check.
- Writing to `~/.claude` or to the worktree. On Tom's Mac `~/.claude/skills` is a symlink into his skills hub.

## Design

### The setting

`foundry-proto` gains `SkillId`, a UUID newtype shaped like `ScheduleId`, and:

```rust
pub struct Skill {
    pub id: SkillId,
    pub name: String,        // SKILL.md frontmatter `name`, ^[a-z0-9][a-z0-9-]{0,63}$
    pub description: String, // SKILL.md frontmatter `description`, 1..=1024 chars
    pub digest: String,      // lowercase hex sha256 of the canonical tar
    pub size: u64,           // bytes of file content, at most 10 MiB
    pub files: u32,          // at most 2,000
}
```

`SharedSettings.skills` is a `BTreeMap<SkillId, Skill>`, skipped when empty. The setting key is `skill:<uuid>`.

### Edits and the coordinator rules

Two edits, each stamping `SettingKey::Skill(id)`:

- `PutSkill { skill }`
- `RemoveSkill { id }`

The acting machine checks each in `breaks`:

- **Put.** If a live skill has the same name, the edit is a replace: it keeps that skill's id and takes the new digest, description, size and file count. Otherwise it is a create. A create is refused when this copy holds a stamp for the request's id, live or removed, so a removed skill never comes back. Uploading a removed name again creates a new id.
- **Remove.** Refused when the skill is not held.

Refusals are `CoordinatorError::Conflict`. `breaks` rewrites an accepted put to `Verdict::Holds(Edit::PutSkill { skill })` with the full value it computed, as schedules do.

**Merge.** The higher stamp keeps its whole value. A removed skill stays removed whatever the stamps, the same exception P4 gives a removed schedule. Two creates of one name on the two sides of a split leave two ids with one name. Delivery uses the one with the higher stamp, and the Skills page flags the other (see Risks).

**Protocol 11.** `PROTOCOL` becomes 11 and `SKILLS_SINCE = 11` is added. No open pull request bumps the protocol. `SettingKey` gains `is_skill()`, and `since()` returns 11 for it. The family copies the schedule pattern at each site in `coordinator.rs` and `settings.rs`:

- a `skill_seen` map, raised by `numbered`, read by `merge` for a skill key, copied by the `is_top` rebuild;
- `for_protocol` drops skill values, stamps, overwritten items and `skill_seen` below 11;
- `keep_skills`, so a copy merged from an older peer leaves held skills as they are;
- a skill branch in `older` and in `passed_on_refusal`;
- the `messages.rs` asserts, and a frozen protocol 10 parser test.

**Rollout.** A create is refused unless every listed machine speaks protocol 11, as with schedules. A replace or a remove needs only the acting machine to speak 11.

**The overwritten item.** Its label is the skill's name. `value_text` in `attention.rs` prints `<name> · <size> · <first 8 of digest>`.

### Bundles

A bundle is an uncompressed ustar archive of the skill folder's files. The daemon writes every bundle itself, deterministically:

- paths sorted, relative, `/`-separated;
- mtime 0, uid and gid 0, no user or group names;
- mode 0755 for a file whose first two bytes are `#!`, else 0644. The browser cannot read exec bits, and this keeps a skill's scripts runnable.

The digest is the sha256 of that archive, from `ring`, which the workspace already declares. The one new dependency is the `tar` crate, for writing deterministically and reading with path checks. The pull request names it.

**Storage.** A machine holds a bundle when `<home>/skills/<digest>.tar` exists, mode 0600. It is written to `<digest>.tar.part`, checked against the digest, and renamed. There is no store table and no unpacked copy.

**Cleanup.** After each settings change, the daemon deletes every `<digest>.tar` and `.part` file that no live skill names and that is more than an hour old by its file time. The age rule keeps an upload whose `PutSkill` has not landed yet, and a fetch in progress. A running session is unaffected, since it holds its own unpacked copy.

### Upload

The browser walks the picked folder with the File System Access API and builds a ustar archive per skill in `web/src/skillPicker.ts`, with no library. The walk skips `.git`, `node_modules`, `.venv`, `__pycache__` and `.DS_Store` at any depth, and does not follow links.

`POST /api/skills` takes one skill's archive as `application/x-tar`, with a body limit of 11 MiB. The daemon refuses with `422`, naming the reason, when:

- an entry is absolute, holds `..`, or is a link, a device or a FIFO;
- there is no `SKILL.md` at the root;
- the frontmatter has no valid `name` or `description`;
- the files total more than 10 MiB, or there are more than 2,000.

A body over the limit is `413`. Otherwise the daemon rewrites the archive into canonical form, stores it, and sends `PutSkill` through `Coordinator::edit`, carried to the acting machine when this one is not acting. It answers `201 {"id": ..., "replaced": bool}`. A coordinator refusal goes through `edit_status`, as with schedules.

An upload of a name already held, with an unchanged bundle, still goes through the whole route, because P6 hooks into every upload of a held name.

`POST /api/skills/{id}/remove` sends `RemoveSkill` and answers `204`. An unknown id is `404`.

There is no list route. The browser reads `state.settings.skills`.

### Peer fetch

`POST /api/skills/bundle` takes `{"digest": ..., "from": u64, "len": u64}`, `len` at most 2 MiB, and answers those bytes of `<digest>.tar` as `application/octet-stream`, or `404` when this machine does not hold it. A peer reaches it through `Peers::call`, so each answer stays well inside the 4 MiB carried-body cap (`api/carry.rs`). `call.rs`'s `needs()` gains an arm that gates the route at protocol 11.

The fetcher, `skills::fetch`, runs one task per daemon:

- It wakes on every settings change, and when a session launch asks for a missing digest.
- For each live skill whose digest this machine does not hold, it asks online peers in priority order. The first peer that answers `200` for chunk 0 is used for the rest. A `404` or a failed call moves to the next peer.
- Chunks go to `<digest>.tar.part`. When the file is complete, it checks the sha256. A mismatch deletes the part and tries the next peer.
- One fetch per digest runs at a time. A launch waiting on a digest waits on that fetch.

### Delivery

**The session's skills folder** is `skills::folder(home, id)`, which is `<home>/sessions/<id>/skills/`. It is a pure function of the session id, so it can be found again after a restart. The factory's existing per-session folder is `<home>/sessions/<id>/` and holds its own files beside it. Layout:

```
<home>/sessions/<id>/skills/
  foundry/.claude-plugin/plugin.json   {"name":"foundry"}
  foundry/skills/<name>/...            unpacked from each live skill's tar
  lessons-delivered/                   P6's, not written by P5
```

**At start**, in `Inner::start`, before `launch`, `skills::deliver` runs on the blocking pool:

1. It takes the live skills. Where two share a name, it keeps the higher stamp.
2. For any digest this machine does not hold, it asks the fetcher and waits up to 30 seconds in total.
3. It unpacks each held bundle into `foundry/skills/<name>/`.
4. Each skill still missing gives the session one attention item: `<name> isn't on <machine> yet; this session started without it`.
5. It returns `Delivery { session, folder, skills: Vec<(String, String)> }`, the name and digest of each skill it delivered.

With no live skills, no folder is made and no flag is passed.

`launch` adds `--plugin-dir <folder>/foundry`. The session's settings file (`claude::settings_json` and `claude::factory_settings_json`) gains `permissions.additionalDirectories: [<folder>]`, so a skill can read its own `references/` and scripts without a permission prompt.

This holds for every session Foundry starts on a host: manual, scheduled and factory. The factory's own `factory-build` still comes from where it does today.

**At end.** One function, `skills::end(&Delivery)`, removes the folder. It runs:

- on `Event::Exited`, where `event_locked` calls `remove_files` today;
- on a failed start, in `discard`;
- when `adopt` finds a session's terminal gone after a restart and ends it.

`take_up` keeps the folder of a session that is still running. An archive kills the terminal and goes through `Exited`.

**Vims.** Inside a Vims workspace the folder is `/root/.foundry/<session>/skills/`. The daemon builds the same folder on the host, then sends one `vims exec` whose stdin is a tar of it, written by the `tar` crate, and whose script is `mkdir -p <dir> && tar -x -C <dir>`. The launch then adds `--plugin-dir /root/.foundry/<session>/skills/foundry`. At session end, the daemon removes it with the same exec that removes the session's other files. The host copy is removed once the exec has sent it.

- Factory turns on Vims (`factory/vims/turns.rs::launch_exec`) deliver on the first turn and pass the flag on every turn.
- P2e's manual Vims sessions are not built yet. Their launch calls the same `skills::vims_exec` helper, and P2e's launch issue names it.

A running session never changes. It keeps the copy it started with, whatever is uploaded or removed after.

### Seams for P6

These are the points P6 (`P6-skill-lessons.md`) builds on. P5 provides each point. P6's issues add the calls.

1. **Session end.** In `skills::end`, before the folder is removed, on host and Vims, including the restart path in `Inner::end`. The folder is removed even when P6's step fails.
2. **The folder of a session.** `skills::folder(home, id)`, with the layout above and the writable sibling `lessons-delivered/`. On Vims, `/root/.foundry/<session>/skills/` the same way.
3. **Before launch.** In `skills::deliver`, after unpacking and before it returns, on host and Vims. On Vims it runs before the tar is sent, so P6's files go with it.
4. **Settings.** P5 puts the folder in `permissions.additionalDirectories`. P6 adds only its own `Edit` rule.
5. **Folder handles.** The upload keeps each picked root's `FileSystemDirectoryHandle` in IndexedDB (`foundry-skills` database, `handles` store), keyed by skill name, with the skill's path relative to that root (`""` for a skill folder).
6. **Upload and removal.** In `api/skills.rs`: after a put is accepted for a name that was already held, whether or not the bundle changed, with the new bundle's `references/field-lessons.md` if it has one; and after a remove is accepted.

### UI

New calls live in `web/src/skillApi.ts`. `web/src/api.ts` gains only the `skills` field on `SharedSettings` and the `Skill` type.

Settings gains a Skills category after Schedules. Its nav summary reads `12 skills`, or `None`.

`SettingsSkills.tsx`:

- **Add skills** calls `showDirectoryPicker`. Where the browser lacks it, the button is disabled with the note "Adding skills needs Chrome or Edge."
- **The picked folder.** If it holds `SKILL.md`, it is one skill. If not, each direct child folder holding `SKILL.md` is a skill. If neither, the page says "That folder has no SKILL.md, and no folder in it has one."
- **The review list** has a row per skill: its name, its size, and one of:
  - `new`;
  - `replaces` (a held skill has this name and the bytes differ);
  - `unchanged`;
  - `refused`, with the reason. A skill over 10 MiB lists its five largest files with their sizes. A missing or invalid name or description says which.
- **Import** uploads the rows that are not refused, one at a time, showing `12 of 40`. A row that fails shows the API's message and the import goes on. On finish it stores the folder handles (seam 5).
- **The library** lists `state.settings.skills` by name. Each row shows:
  - the name, and the first line of the description;
  - the size;
  - `/foundry:<name>`, with a copy button;
  - Remove, after a confirm;
  - "Duplicate name" on the lower-stamped of two skills that share one.

The browser computes the `unchanged` state by building the same canonical archive and comparing digests. The daemon's digest is still the one that counts.

## Risks

- **The description list costs context and could be cut short.** Every session lists every skill's name and description, as Claude Code does for installed skills. A probe on Claude Code 2.1.322 with 301 plugin skills, each with a description of about 250 characters, still chose the last one by description and ran it by slash. Claude Code does not document a listing budget, so a much larger library, or a later version, may shorten the list. Issue D's contract test pins the behaviour. The 1,024-character description cap bounds what one skill adds.
- **A plugin must be passed as its own folder.** In the probe, a folder of plugins skipped a child that had no `plugin.json`. Delivery passes `<folder>/foundry` directly and writes `plugin.json` anyway.
- **A repo skill wins the bare name.** When a repo's `.claude/skills` has a skill with the same name, `/<name>` runs the repo's. `/foundry:<name>` always reaches Foundry's, and the Skills page shows that form.
- **A first session after an upload can miss a skill.** If no online peer holds the bundle within 30 seconds, the session starts without it and an attention item says so. The usual cause is that the uploading machine is asleep.
- **Two skills can share a name after a split.** Both creates pass on their own side. Delivery uses the higher stamp, and the page flags the other for removal.
- **Vims sends the whole folder each session.** Tom's library is about 25 MB under the cap, so each Vims session start sends about 25 MB over `vims exec` stdin. A per-box digest cache is the fix if that proves slow.
- **Each host session unpacks the whole library.** About 25 MB of writes per session for Tom's library, removed at session end. A hard-linked shared copy would save the writes, but P6 rewrites files inside the folder, and a write through a hard link would change the shared copy.
- **The protocol bump.** No skill can be created until every listed machine speaks protocol 11.

## Cut

Six issues. A comes first. B and C follow in a line, and D and E build on C. F waits for D, so the UI cannot add a skill before a session can use it. A skill added through the API between B and D waits on each machine until delivery ships.

| # | Issue | Files | Blocked by |
|---|-------|-------|------------|
| A | Protocol 11 skill setting: `SkillId`, `Skill`, the two edits, the `breaks` rules and rewrite, the remove-stays-removed merge exception, the gating family at each site, the create-only rollout rule, the attention text | `foundry-proto/src/{ids,messages,settings}.rs`, `foundryd/src/coordinator.rs`, `foundryd/src/attention.rs`, `foundryd/tests/fleet/coordinator.rs` | none |
| B | Bundles and routes: the `tar` dependency, canonical archive, validation, digest, storage and cleanup (`skills/bundle.rs`), the upload, remove and chunk routes and their mount, the `needs()` arm | `Cargo.toml`, `crates/foundryd/Cargo.toml`, `Cargo.lock`, `foundryd/src/lib.rs`, a new `foundryd/src/skills/{mod,bundle}.rs`, `foundryd/src/api/mod.rs` (`pub mod skills;`), a new `foundryd/src/api/skills.rs`, `foundryd/src/sync/call.rs`, `foundryd/src/daemon.rs` (mount) | A |
| C | Fetcher: `skills::fetch`, its spawn, and a two-machine fleet test where the second machine fetches a bundle uploaded on the first | a new `foundryd/src/skills/fetch.rs`, `foundryd/src/skills/mod.rs`, `foundryd/src/daemon.rs` (spawn), `foundryd/tests/fleet/main.rs`, a new `foundryd/tests/fleet/skills.rs` | B |
| D | Host delivery: `skills::folder`, `skills::deliver`, `skills::end`, the 30-second wait and the missing-skill attention item, `--plugin-dir`, `additionalDirectories`, and a `#[ignore]` contract test that a delivered skill loads by slash and by description | a new `foundryd/src/skills/deliver.rs`, `foundryd/src/skills/mod.rs`, `foundryd/src/sessions/{mod,claude}.rs`, `foundryd/src/attention.rs`, `foundryd/tests/claude_contract.rs` | C |
| E | Vims delivery: `skills::vims_exec`, delivery on a factory session's first Vims turn, the flag on every turn, removal at end | `foundryd/src/skills/{mod,deliver}.rs`, `foundryd/src/factory/vims/turns.rs`, `foundryd/src/factory/vims/worker/{turns,ends}.rs` | D |
| F | UI: Settings → Skills, the picker and archive builder, the review list, import, the library rows, the handles in IndexedDB | `web/src/{api,skillApi,skillPicker,settingsNav,SettingsPage,SettingsSkills}.ts(x)` and their tests, including `settingsNav.test.ts` | D |

P6's issues name D (host seams), E (Vims seams), B (upload and removal seam) and F (the Skills page) as their blockers.

## Tests

- **Unit, setting.**
  - `breaks`: create, replace by name keeping the id, create over a removed id, remove of an unknown id.
  - The rewrite to `PutSkill` with the computed value.
  - Merge: higher stamp wins, a removal survives a put from the far side of a split.
  - The protocol gating at every site, and the create-only rollout rule with a listed peer whose protocol is unknown.
  - The serde shapes.
- **Unit, bundle.**
  - The same files in a different order, with different mtimes, give the same digest.
  - A `#!` file gets 0755, any other 0644.
  - Each refusal: `..`, an absolute path, a link, no `SKILL.md`, a bad name, a missing description, 10 MiB plus one byte, 2,001 files.
  - Cleanup deletes an unreferenced tar over an hour old, and keeps a referenced one and an unreferenced one under an hour old.
- **Unit, delivery.**
  - The folder layout and `plugin.json`.
  - Two skills with one name: the higher stamp is delivered.
  - A digest missing after the wait: the session starts, the skill is absent, one attention item names it.
  - No skills: no folder, no flag.
  - `skills::end` removes the folder on exit, on a failed start and on adopt-finds-gone, and `take_up` keeps it.
  - The settings JSON carries `additionalDirectories`.
- **Unit, fetch.** Chunks assembled in order; a `404` moves to the next peer; a digest mismatch deletes the part; two waiters share one fetch.
- **Route.** Upload `201` new and replaced, `413`, one `422`; remove `204` and `404`; chunk `200` and `404`; an upload on a machine that is not acting.
- **Vims.** The exec's stdin is a tar of the host folder and its script unpacks it; the first turn delivers and later turns only pass the flag.
- **Contract,** `#[ignore]`, `FOUNDRY_CONTRACT=1`: a delivered skill runs by `/foundry:<name>`, by bare `/<name>`, and when a prompt describes its job without naming it.
- **Fleet.** A bundle uploaded on one machine is fetched by the other, and a session started there gets the skill.
- **Component.**
  - The picker: skill folder, library folder, neither.
  - The walk skips the ignore list.
  - Each review state, including the five largest files on an over-cap skill.
  - Import goes on past a failed row.
  - The library rows, copy, Remove and the duplicate flag.
  - The archive builder's output matches the daemon's canonical form for the same files.
