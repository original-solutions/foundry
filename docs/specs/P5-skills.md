# P5: Skill library and delivery

Product: Foundry, a dark software factory that also runs manual sessions.

Status: version 2, for council round 2, 2026-12-01. Every design choice below was settled with Tom in the brainstorm and is logged as `[b]` in the shared decisions log. P6 (`P6-skill-lessons.md`, the field-lessons loop) builds on the seams named under "Seams for P6". The paste-trap fix that lets a long first prompt start with `/<skill>` is its own issue and is not part of this spec. Version 2 answers council round 1:

- protocol 12, since open PR #733 takes 11;
- the chunk route is on the carry allowlist, and a short chunk ends the file;
- the upload body limit is 13 MiB;
- `deliver` runs before the settings file is written, and `skills::end` takes the session id;
- the missing-skill item has a source, and D's and E's file lists are complete;
- factory Vims sessions use `/workspace/.foundry`, with a keyed delivery step;
- settings changes are polled, part files are unique, and a store always renames;
- the web gets typed stamps, and the review list drops "unchanged", so the browser's archive need not match the daemon's byte for byte.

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

- A `Skill` shared setting on protocol 12: name, description, digest, size and file count. Edits to put (create or replace) and remove.
- Bundles: a canonical uncompressed tar per skill, stored on each machine by digest, fetched from a peer when missing.
- Delivery: per session, a plugin folder named `foundry` holding every skill, passed as `claude --plugin-dir`, on host sessions and on factory sessions on Vims.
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
- A per-box digest cache on Vims. Each Vims session sends the whole folder once (see Risks).
- Manual Vims sessions. P2e has not built them. Its launch uses `skills::vims_exec` when it is built (see Delivery).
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
    pub digest: String,      // sha256 of the canonical tar, 64 lowercase hex characters
    pub size: u64,           // bytes of file content, at most 10 MiB
    pub files: u32,          // 1..=2000
}
```

`SharedSettings.skills` is a `BTreeMap<SkillId, Skill>`, defaulted when absent and skipped when empty, as `schedules` is. The setting key is `skill:<uuid>`.

### Edits and the coordinator rules

Two edits, each stamping `SettingKey::Skill(id)`:

- `PutSkill { skill }`
- `RemoveSkill { id }`

The acting machine checks each in `breaks`:

- **Put.** Refused when a field breaks its rule above: name pattern, description length, digest shape, size or file count. Every machine trusts a held skill's name and digest as filesystem path parts only because of this check. If one or more live skills have the same name, the edit is a replace of the one with the higher stamp: it keeps that skill's id and takes the new digest, description, size and file count. Otherwise it is a create. A create is refused when this copy holds a stamp for the request's id, live or removed, so a removed skill never comes back. Uploading a removed name again creates a new id.
- **Remove.** Refused when the skill is not held.

Refusals are `CoordinatorError::Conflict`. `breaks` rewrites an accepted put to `Verdict::Holds(Edit::PutSkill { skill })` with the full value it computed, as schedules do.

**Merge.** The higher stamp keeps its whole value. A removed skill stays removed whatever the stamps, the same exception P4 gives a removed schedule. Two creates of one name on the two sides of a split leave two ids with one name. Delivery uses the one with the higher stamp, by `Stamp`'s order (higher `seq`, then lower `by`), and the Skills page flags the other (see Risks).

**Protocol 12.** `PROTOCOL` becomes 12 and `SKILLS_SINCE = 12` is added. Open PR #733 takes 11 (`HOST_GATES_SINCE`). If either number is taken when issue A is built, A takes the next free number, and P6's protocol shifts with it. `SettingKey` gains `is_skill()`, and `since()` returns 12 for it. The family copies the schedule pattern at each site:

- `settings.rs`: the `skills` field and `skill_seen`, the `for_protocol` clear, `SettingKey` (variant, `is_skill`, `since`, `Display`, `FromStr`), `SettingValue::Skill`, the two edits and their `key` and `value` arms;
- `coordinator.rs`: a `skill_seen` map raised by `numbered` and read by `merge` for a skill key, the `is_top` rebuild, `keep_skills` for a copy merged from an older peer, a skill branch in `older` and in `passed_on_refusal`, the `since()` gate, `behind`, and the `keys`, `get` and `put` arms;
- `messages.rs`: the current-protocol asserts move to 12, and a frozen protocol 11 parser test is added.

**Rollout.** A create is refused unless every listed machine speaks protocol 12, as with schedules. A replace or a remove needs only the acting machine to speak 12. Forwarding uses the existing gate in `passed_on_refusal`, as schedule edits do.

**The overwritten item.** Its label is the skill's name. `value_text` in `attention.rs` prints `<name> · <size> · <first 8 of digest>`.

### Bundles

A bundle is an uncompressed ustar archive of the skill folder's regular files. The daemon writes every stored bundle itself, deterministically, with the `tar` crate:

- regular files only, no directory entries;
- paths relative, `/`-separated, sorted by UTF-8 bytes, at most 255 bytes so the ustar prefix field holds them;
- `Header::new_ustar()`, mtime 0, uid and gid 0, no user or group names, device numbers 0;
- mode 0755 for a file whose first two bytes are `#!`, else 0644. The browser cannot read exec bits, and this keeps a skill's scripts runnable.

The digest is the sha256 of that archive, from `ring`, which the workspace already declares. The one new dependency is the `tar` crate, for writing deterministically and reading with path checks. The pull request names it.

**Storage.** A machine holds a bundle when `<home>/skills/<digest>.tar` exists, mode 0600. Every writer, upload or fetch, writes `<home>/skills/<digest>.<uuid>.part`, checks the sha256, and renames it over `<digest>.tar`. A writer always renames, even when the digest is already held, so the file time is fresh. There is no store table and no unpacked copy.

**Cleanup.** `skills::bundle::cleanup(home, &settings, now)` deletes every `<digest>.tar` and `.part` file that no live skill names and whose file time is more than an hour before `now`. The hour covers an upload whose `PutSkill` has not landed yet, and a fetch in progress. Because a store always renames, re-uploading an old version cannot leave an hour-old file for cleanup to take. A delivery opens each tar before it unpacks it, so an unlink during unpacking does not break it. The fetcher's loop calls `cleanup` (see Peer fetch).

### Upload

The browser walks the picked folder with the File System Access API and builds a ustar archive per skill in `web/src/skillPicker.ts`, with no library and no directory entries. It need not be canonical: the daemon rewrites it. The walk skips `.git`, `node_modules`, `.venv`, `__pycache__` and `.DS_Store` at any depth, and does not follow links.

`POST /api/skills`, mounted behind `api::same_site` as schedules are, takes one skill's archive as `application/x-tar`. Its body limit is 13 MiB: 10 MiB of content plus 2,000 headers and their padding is just under 12 MiB. The daemon refuses with `422`, naming the reason, when:

- the archive does not parse;
- an entry is absolute, holds `..` or an empty part, is longer than 255 bytes, or is a link, a directory, a device or a FIFO;
- two entries have the same path;
- there is no `SKILL.md` at the root;
- the frontmatter, the YAML between a first line `---` and the next `---` line, read with `serde_yaml_ng`, has no string `name` matching the pattern or no string `description` of 1 to 1,024 characters;
- the files total more than 10 MiB, or there are more than 2,000.

A body over the limit is `413`. Otherwise the daemon:

1. notes whether its local copy holds a live skill of that name;
2. rewrites the archive into canonical form and stores it;
3. sends `PutSkill` with a new random id through `Coordinator::edit`, which forwards it to the acting machine when this one is not acting;
4. answers `201 {"id": <id or null>, "replaced": bool}`. `id` is the live skill of that name in the local copy once the edit's stamp has arrived, and `null` when it has not arrived yet. `replaced` is step 1's answer. A coordinator refusal goes through `edit_status`, as with schedules.

An upload of a name already held, with an unchanged bundle, still goes through the whole route, because P6 hooks into every upload of a held name.

`POST /api/skills/{id}/remove`, also behind `same_site`, sends `RemoveSkill` and answers `204`. An unknown id is `404`.

There is no list route. The browser reads `state.settings.skills`.

### Peer fetch

`POST /api/skills/bundle` takes `{"digest": ..., "from": u64, "len": u64}`. `digest` must be 64 lowercase hex characters and `len` 1 to 2 MiB, else `422`. It answers `200` with up to `len` bytes of `<digest>.tar` from `from`, as `application/octet-stream`. An answer shorter than `len` is the end of the file, so `from` at or past the length answers `200` with an empty body. It answers `404` when this machine does not hold the digest. A peer reaches it through `Peers::call`, so each answer stays well inside the 4 MiB carried-body cap. `api/carry.rs`'s `target` gains `["skills", "bundle"] => Some(Target::View)`, since `sync/call.rs::serve` refuses any path not on that list. `call.rs`'s `needs()` gains an arm that gates the route at protocol 12.

The fetcher, `skills::fetch::Fetcher`, runs one task per daemon:

- **Its loop** ticks every 15 seconds and on a wake from a launch. On each tick it reads `store.settings_since(seen)`, the way the schedule loop does, and on start and on each change calls `cleanup`.
- **On each tick**, for each live skill whose digest this machine does not hold, it asks online peers in priority order, starting at offset 0. A `404`, a failed call or a stalled peer moves to the next peer, starting again at offset 0. It stops at a short chunk, or when it has read more than `size + 2 MiB` bytes, which is a bad peer. A sha256 mismatch deletes the part and moves to the next peer. A digest still missing is tried again on the next tick, so a peer that comes back is asked.
- **One fetch per digest** runs at a time. `Fetcher::wait(digests, deadline)` wakes the loop and returns when every digest is held or the deadline passes, whatever the peers are doing.
- **Missing skills.** `Fetcher` keeps the digests a launch gave up on. It is an `attention::Source`. For each skill that is live, whose digest a launch gave up on, and that this machine still does not hold, it raises `skill_missing:<skill id>`: `<name> isn't on <machine> yet; a session started without it.` The item clears itself when the bundle arrives or the skill is removed. The web's `kindName` gains `skill_missing`.

### Delivery

**The session's skills folder** is `skills::folder(data_dir, id)`, which is `<data_dir>/sessions/<id>/skills/`. It is a pure function of the session id, so it can be found again after a restart. A factory session's folder from `sessions/factory.rs::folder` is the parent, `<data_dir>/sessions/<id>/`. Layout:

```
<data_dir>/sessions/<id>/skills/
  foundry/.claude-plugin/plugin.json   {"name":"foundry"}
  foundry/skills/<name>/...            unpacked from each live skill's tar
  lessons-delivered/                   P6's, not written by P5
```

**Wiring.** `Sessions` is built before `Peers` in `daemon.rs`, so it gets the fetcher through a `with_skills(Arc<Fetcher>)` setter backed by a `OnceLock`, the pattern `with_secrets` uses. `daemon.rs` builds the fetcher once `Peers` exists, hands it to `Sessions`, spawns its loop, and adds it as an attention source. A daemon with no fetcher set delivers whatever bundles it holds and waits for none.

**At start**, `skills::deliver(data_dir, id, &settings, &fetcher)` runs in `Inner::start` right after the id is chosen, before the first file is written and before the session is live:

1. It takes the live skills. Where two share a name, it keeps the higher stamp.
2. If any digest is not held, it calls `fetcher.wait` with a deadline 30 seconds away, on tokio time.
3. On the blocking pool, it unpacks each held bundle into `foundry/skills/<name>/`, rechecking each name and each entry path, and writes `plugin.json`.
4. It returns `Delivery { folder, skills: Vec<(String, String)> }`, the name and digest of each skill it delivered, or `None` when there were no live skills, in which case no folder is made.

A failed unpack, such as a full disk, fails the start as a failed settings write does: `discard` runs, and the person sees the error.

The `Delivery` feeds the rest of the start. `claude::allow_skills(&mut Value, &Path)` adds `permissions.additionalDirectories: [<folder>/foundry]` to the settings JSON from `settings_json` or `factory_settings_json`, so a skill can read its own `references/` and scripts without a permission prompt. `lessons-delivered/` stays outside the grant. `launch` gains `--plugin-dir <folder>/foundry`.

This holds for every session Foundry starts on a host: manual, scheduled and factory. The factory's own `factory-build` still comes from where it does today.

**At end.** `skills::end(data_dir, id)` removes `skills::folder(data_dir, id)`, then removes its parent if it is empty, ignoring any failure there, so a manual session leaves no empty folder. It runs:

- in the `Event::Exited` branch of `event_locked`, before `remove_files`. That one branch covers an exit, an archive, which kills the terminal, and a terminal found gone after a restart, because `Inner::end` goes through it. If the daemon stops between the two, `open_sessions` still finds the three files, applies the exit again, and `skills::end` runs again;
- in `discard`, for a failed start.

`take_up` keeps the folder of a session that is still running. The factory sweeper `sweep_ended` skips a session whose `skills/` folder still exists, so `skills::end` is the only thing that removes it.

**Factory sessions on Vims.** A factory session's files in its workspace live under `turns::session_dir(session)`, which is `/workspace/.foundry/<session>/`. Its skills folder is `<session_dir>/skills/`.

- Before turn 1's launch, the worker runs a keyed step, `Step::Skills` in `factory/vims/keys.rs`, the way the body file is a keyed step. It builds the host folder through `skills::deliver`, calling the fetcher's wait through the runtime handle the worker already blocks on. It then sends one `vims exec` built by `skills::vims_exec(dir)`: stdin is a tar of the host folder written by the `tar` crate, and the script is `mkdir -p <dir>.part && tar -x -C <dir>.part && mv <dir>.part <dir>`. A `PRECONDITION_FAILED` answer is retried as the other keyed steps are, in `worker.rs::retry`. The host copy is removed once the exec has succeeded.
- Every turn passes `--plugin-dir <session_dir>/skills/foundry` when `Step::Skills` is recorded for the session, and not otherwise. A session started before E, or with no live skills, runs without it.
- A failed delivery step does not stop the turn. The turn launches without the flag, and the fetcher raises the missing-skill item for each skill as on the host.
- No exec removes the folder. It goes when the workspace is removed. P6 harvests before stop or remove.

Manual Vims sessions (P2e) are not built. When they are, their launch calls `skills::vims_exec` with their own session directory and passes the same flag.

A running session never changes. It keeps the copy it started with, whatever is uploaded or removed after.

### Seams for P6

These are the points P6 (`P6-skill-lessons.md`) builds on. P5 provides each point. P6's issues add the calls.

1. **Session end.** In `skills::end`, before the folder is removed, from the `Exited` branch of `event_locked`, which `Inner::end` reaches at restart. The folder is removed even when P6's step fails. P6 may move the `skills::end` and `remove_files` calls into its spawned end task, keeping their order.
2. **The folder of a session.** `skills::folder(data_dir, id)`. This is what P6 calls the session root: `foundry/` and `lessons-delivered/` sit inside it. On factory Vims, `<session_dir>/skills/` with the same layout.
3. **Before launch.** After `skills::deliver` returns and before the settings file is written and `launch` runs. On factory Vims, inside `Step::Skills`, before the tar is sent, so P6's files go with it.
4. **Settings.** P5's `allow_skills` grants `<folder>/foundry` through `permissions.additionalDirectories`. P6 adds only its own `Edit` rule.
5. **Folder handles.** After each successful upload, unchanged ones included, the page stores `{ handle: FileSystemDirectoryHandle, path: string }` in IndexedDB (database `foundry-skills`, store `handles`), keyed by skill name. `handle` is the picked root and `path` is the skill's folder relative to it (`""` for a skill folder). A failed upload leaves any earlier entry as it was.
6. **Upload and removal.** In `api/skills.rs`: after `PutSkill` is accepted for a name step 1 found held, whether or not the bundle changed, with the new bundle's `references/field-lessons.md` bytes or `None`; and after `RemoveSkill` is accepted, with the id.

### UI

New calls live in `web/src/skillApi.ts`. `web/src/api.ts` gains the `skills` field and the `stamps` field (`Record<string, { seq: number; by: string }>`, already on the wire) on `SharedSettings`, and the `Skill` type. IndexedDB access lives in `web/src/skillHandles.ts`, with `get` and `put`, faked in tests since jsdom has no IndexedDB.

Settings gains a Skills category after Schedules. Its nav summary reads `12 skills`, or `None`.

`SettingsSkills.tsx`:

- **Add skills** calls `showDirectoryPicker`. Where the browser lacks it, the button is disabled with the note "Adding skills needs Chrome or Edge."
- **The picked folder.** If it holds `SKILL.md`, it is one skill. If not, each direct child folder holding `SKILL.md` is a skill. If neither, the page says "That folder has no SKILL.md, and no folder in it has one."
- **The review list** has a row per skill: its folder name, its size, and one of:
  - `new`;
  - `replaces` (a live skill has the folder's name);
  - `refused`, with the reason. A skill over 10 MiB or 2,000 files lists its five largest files with their sizes.

  The daemon reads the frontmatter. A skill whose frontmatter it refuses fails at import with the daemon's reason.
- **Import** uploads the rows that are not refused, one at a time, showing `12 of 40`. A row that fails shows the API's message and the import goes on. Each success stores its handle (seam 5).
- **The library** lists `state.settings.skills` by name. Each row shows:
  - the name, and the first line of the description;
  - the size;
  - `/foundry:<name>`, with a copy button;
  - Remove, after a confirm;
  - "Duplicate name" on each skill whose stamp is lower than another skill's of the same name, by `Stamp`'s order.

## Risks

- **The description list costs context and could be cut short.** Every session lists every skill's name and description, as Claude Code does for installed skills. A probe on Claude Code 2.1.322 with 301 plugin skills, each with a description of about 250 characters, still chose the last one by description and ran it by slash. Claude Code does not document a listing budget, so a much larger library, or a later version, may shorten the list. Issue D's contract test pins the behaviour. The 1,024-character description cap bounds what one skill adds.
- **A plugin must be passed as its own folder.** In the probe, a folder of plugins skipped a child that had no `plugin.json`. Delivery passes `<folder>/foundry` directly and writes `plugin.json` anyway.
- **A repo skill wins the bare name.** When a repo's `.claude/skills` has a skill with the same name, `/<name>` runs the repo's. `/foundry:<name>` always reaches Foundry's, and the Skills page shows that form.
- **A first session after an upload can miss a skill.** If no online peer holds the bundle within 30 seconds, the session starts without it and the missing-skill item says so. The usual cause is that the uploading machine is asleep.
- **Two skills can share a name after a split.** Both creates pass on their own side. Delivery uses the higher stamp, and the page flags the other for removal.
- **Vims sends the whole folder once per session.** Tom's library is about 25 MB under the cap. Issue E starts with a `vims_contract.rs` test that sends 25 MB on `vims exec` stdin inside the exec timeout. If it fails, E sends one exec per skill instead and says so on the issue. A per-box digest cache is the fix if that proves slow.
- **Each host session unpacks the whole library.** About 25 MB of writes per session for Tom's library, removed at session end. A hard-linked shared copy would save the writes, but P6 rewrites files inside the folder, and a write through a hard link would change the shared copy.
- **The protocol bump.** No skill can be created until every listed machine speaks protocol 12.

**Council round 1, not adopted.** Sol asked for a per-edit receipt recorded with numbering, so an upload on a machine that is not acting answers the accepted id at once. The route instead reads the id from the local copy, as schedules do, and answers `null` when the stamp has not arrived; nothing depends on that id. Sol also asked for a protocol check on the actual sending link, which P4's council declined for the same reason: a forwarded edit is still numbered once. And Sol asked for a shared per-digest reservation across upload, fetch, delivery and cleanup. Unique part names, a rename on every store, the hour's grace and opening a tar before unpacking it cover the same races with no lock.

## Cut

Six issues. A comes first. B and C follow in a line, and D and E build on C. F waits for D, so the UI cannot add a skill before a session can use it. A skill added through the API between B and D waits on each machine until delivery ships.

| # | Issue | Files | Blocked by |
|---|-------|-------|------------|
| A | Protocol 12 skill setting: `SkillId`, `Skill`, the two edits, the `breaks` rules, field checks and rewrite, the remove-stays-removed merge exception, the gating family at each site, the create-only rollout rule, the attention text | `foundry-proto/src/{ids,messages,settings}.rs`, `foundryd/src/coordinator.rs`, `foundryd/src/attention.rs`, `foundryd/tests/fleet/coordinator.rs` | none |
| B | Bundles and routes: the `tar` dependency, canonical archive, validation, digest, storage and `cleanup` (`skills/bundle.rs`), the upload, remove and chunk routes and their mount, the carry allowlist entry, the `needs()` arm | `Cargo.toml`, `crates/foundryd/Cargo.toml`, `Cargo.lock`, `foundryd/src/lib.rs`, a new `foundryd/src/skills/{mod,bundle}.rs`, `foundryd/src/api/mod.rs` (`pub mod skills;`), a new `foundryd/src/api/skills.rs`, `foundryd/src/api/carry.rs` (`target` and its test), `foundryd/src/sync/call.rs`, `foundryd/src/daemon.rs` (mount) | A |
| C | Fetcher: `Fetcher`, its loop, `wait`, the cleanup call, the missing-skill source and `Kind::SkillMissing`, its spawn and source registration, and a two-machine fleet test where the second machine fetches a bundle uploaded on the first | a new `foundryd/src/skills/fetch.rs`, `foundryd/src/skills/mod.rs`, `foundryd/src/attention.rs`, `foundryd/src/daemon.rs` (spawn and `attention`), `web/src/attention/attention.ts` and its test (`kindName`), `foundryd/tests/fleet/main.rs`, a new `foundryd/tests/fleet/skills.rs` | B |
| D | Host delivery: `skills::folder`, `skills::deliver`, `skills::end`, `with_skills`, `allow_skills`, `--plugin-dir`, the sweeper skip, and a `#[ignore]` contract test that a delivered skill loads by `/foundry:<name>`, by bare `/<name>` and by description | a new `foundryd/src/skills/deliver.rs`, `foundryd/src/skills/mod.rs`, `foundryd/src/sessions/{mod,claude,factory,tests}.rs`, `foundryd/src/daemon.rs` (`with_skills`), `foundryd/tests/claude_contract.rs`, `foundryd/tests/fleet/skills.rs` (a session on the second machine gets the skill) | C |
| E | Factory Vims delivery: the 25 MB stdin contract test first, `skills::vims_exec`, `Step::Skills` and its retry, the flag on every turn, the fetcher handed to the worker | `foundryd/src/skills/{mod,deliver}.rs`, `foundryd/src/factory/vims/{keys,turns,worker,fake}.rs`, `foundryd/src/factory/vims/worker/turns.rs`, `foundryd/src/factory/vims/turns/tests.rs`, `foundryd/src/factory/vims/worker/tests.rs`, `foundryd/src/factory/vims/worker/tests/turns.rs`, `foundryd/src/factory/mod.rs`, `foundryd/src/daemon.rs`, `foundryd/tests/vims_contract.rs` | D |
| F | UI: Settings → Skills, the picker and archive builder, the review list, import, the library rows, `skillHandles.ts`, typed `stamps` | `web/src/{api,skillApi,skillPicker,skillHandles,settingsNav,SettingsPage,SettingsSkills}.ts(x)` and their tests, including `settingsNav.test.ts` | D |

P6's issues name D (host seams), E (Vims seams), B (upload and removal seam) and F (the Skills page) as their blockers.

## Tests

- **Unit, setting.**
  - `breaks`: create; replace by name keeping the id; replace picks the higher-stamped of two same-name skills; create over a removed id; each field refusal (name, description, digest, size, files); remove of an unknown id.
  - The rewrite to `PutSkill` with the computed value.
  - Merge: higher stamp wins; a removal survives a put from the far side of a split.
  - The protocol gating at every site, and the create-only rollout rule with a listed peer whose protocol is unknown.
  - The serde shapes, and an old copy with no `skills` field.
- **Unit, bundle.**
  - The same files in a different order, with different mtimes, give the same digest.
  - A `#!` file gets 0755, any other 0644.
  - Each refusal: unparseable, `..`, an absolute path, a 256-byte path, a link, a directory entry, a duplicate path, no `SKILL.md`, a bad name, a missing description, 10 MiB plus one byte, 2,001 files.
  - A store of a held digest renames and refreshes the file time.
  - Cleanup deletes an unreferenced tar over an hour old, and keeps a referenced one and an unreferenced one under an hour old.
- **Unit, fetch.**
  - Chunks assembled in order, ending on a short chunk, including an empty one at an exact multiple of 2 MiB.
  - A `404` or a failed call moves to the next peer from offset 0.
  - A digest mismatch deletes the part.
  - More than `size + 2 MiB` bytes stops the fetch.
  - Two waiters share one fetch, and `wait` returns at its deadline with a stalled peer.
  - A missing digest is tried again on the next tick.
  - The missing-skill item is raised after a launch gives up and clears when the bundle arrives or the skill is removed.
- **Unit, delivery.**
  - The folder layout and `plugin.json`.
  - Two skills with one name: the higher stamp is delivered.
  - A digest missing after the wait: the session starts without it.
  - No skills: no folder, no flag, no `additionalDirectories`.
  - `deliver` runs before the settings file is written, and its folder is in the settings JSON and the argv.
  - `skills::end` runs on exit, on a failed start and on a terminal found gone at restart; it removes an empty parent and keeps a factory session's parent.
  - `take_up` keeps the folder, and the sweeper skips a session whose `skills/` folder exists.
- **Route.**
  - Upload: `201` new; `201` replaced; `413`; one `422`; an upload on a machine that is not acting answers `id: null` before the copy arrives.
  - Remove: `204` and `404`.
  - Chunk: `200`, short `200` at the end, `404`, `422` for a bad digest.
  - A carried chunk call through `Peers::call` reaches the route.
- **Vims.**
  - The contract test: 25 MB on stdin inside the exec timeout.
  - `Step::Skills` sends a tar of the host folder and unpacks it through a `.part` folder; it is retried on `PRECONDITION_FAILED`.
  - Every turn passes the flag when the step is recorded, and no turn does when it is not.
  - A failed step launches the turn without the flag.
- **Contract,** `#[ignore]`, `FOUNDRY_CONTRACT=1`: a delivered skill runs by `/foundry:<name>`, by bare `/<name>`, and when a prompt describes its job without naming it.
- **Fleet.** A bundle uploaded on one machine is fetched by the other, and a session started there gets the skill.
- **Component.**
  - The picker: skill folder, library folder, neither.
  - The walk skips the ignore list.
  - Each review state, including the five largest files on an over-cap skill.
  - Import goes on past a failed row, and stores a handle only for a success.
  - The library rows, copy, Remove and the duplicate flag by stamp order.
