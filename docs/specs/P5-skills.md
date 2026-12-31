# P5: Skill library and delivery

Product: Foundry, a dark software factory that also runs manual sessions.

Status: approved by council 2026-12-01 (claude, gemini, grok and sol, no dissent), version 7. See [docs/specs/README.md](README.md) for build status. Every design choice below was settled with Tom in the brainstorm and is logged as `[b]` in the shared decisions log. P6 (`P6-skill-lessons.md`, the field-lessons loop) builds on the seams named under "Seams for P6". The paste-trap fix that lets a long first prompt start with `/<skill>` is its own issue and is not part of this spec. Superseded in part by [machine-skills.md](machine-skills.md): its library, bundles, peer fetch, upload and delivery.

Version 2 answered the first council round on version 1. Versions 3 to 7 answered the rounds after it. Together they make these changes:

- issue A waits for PR #733 and takes the next free protocol number;
- the upload route layers its own body limit;
- archive paths follow ustar's 100 and 155 byte fields, and the browser checks the same rules;
- the browser reads the frontmatter `name` for "replaces" and for the folder-handle key, and the route returns the name;
- P6's hooks get every accepted upload, and removal passes the name;
- one lock covers a bundle rename and cleanup's unlink, and delivery opens its tars before it waits;
- each chunk call has a timeout, and launch-requested digests go first;
- `open_sessions` treats a leftover skills folder as an unfinished exit;
- issue D lists the fake agent;
- the fetcher starts a launch's digests at once, outside a limit of four background fetches;
- startup removes a skills folder that no session record names;
- on factory Vims:
  - turn 1 passes `--plugin-dir` only when the skills folder exists on the box, and later turns follow turn 1's choice;
  - the delivery exec is idempotent, stages per key, publishes with one portable `mv` and removes any loser's folder, is checked for a running workspace, and is looked up before it is rebuilt;
  - an unanswered exec counts as an attempt, the just-sent key is looked up before advancing, an unreadable status is a failed delivery, and success drops the step;
  - the tar's root is the flag's folder;
  - a failed delivery raises no false item;
- the browser's name read is a preview and never refuses.

After merge (#743), a check against the code amended it:

- the generated wire types and shared limits join the Cut;
- the fetcher takes a small chunk trait, so its tests have a seam;
- factory starts, host and Vims, do not wait for a missing bundle;
- the protocol shift and the asserts are spelled out;
- `vims_exec`'s arguments and timeout are named, an unreadable first lookup waits as the body step's does, and the bad-peer bound follows the file count.

## Why

Scheduled tasks (P4) and New task sessions start Claude Code with a prompt and nothing else. A repo's own `.claude/skills` reaches every machine because a workspace is a checkout. Tom's personal and cross-project skills do not. They live in `~/EA/skills` on one Mac, and the VPS and every Vims workspace have none of them. A schedule that says `/weekly-deps` works on the Mac and fails everywhere else.

Foundry also must not depend on what a machine has installed. The `factory-build` check (`MachineHeld.skill`) is that pattern, and P5 does not copy it.

## Goal

A person adds a skill to Foundry once, from Settings, by picking the folder it lives in. From then on every Claude Code session Foundry starts, on any machine (Mac, VPS or Vims), in any slot, has it: a scheduled run, a New task session with no factory, and a factory build. A session reaches a skill in both of Claude Code's usual ways:

- by slash command, `/foundry:<name>`, or the bare `/<name>` when the repo has no skill of that name;
- by the model choosing it from its description, with only the name and description in context until the skill is used.

Exit criterion: on a two-machine fleet (Mac and VPS), Tom uploads `~/EA/skills` from Chrome on the Mac, at Foundry's `localhost` address. The review list shows the four skills over 10 MB as refused, each with its largest files, and imports the rest. A schedule set for the next minute, with the prompt `/foundry:<skill> ...`, runs on the VPS, and the session uses the skill. A New task session on the VPS whose prompt describes a skill's job, without naming it, uses that skill. Re-uploading one skill with a changed `SKILL.md` gives the next session the new text, while a session already running keeps the old copy.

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
- Manual Vims sessions. P2e has not built them. Its launch uses `factory::vims::skills::vims_exec` when it is built (see Delivery).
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

**Protocol 12.** Issue A is blocked by open PR #733, which takes protocol 11 (`HOST_GATES_SINCE`). When A is built, it takes `PROTOCOL + 1` from main, expected to be 12, as `SKILLS_SINCE`. P6 takes the number after it. This spec says 12 throughout. If 12 is taken when A is built, every 12 below, and the frozen 11 parser test, shift with it, and P6's numbers shift too. `SettingKey` gains `is_skill()`, and `since()` returns `SKILLS_SINCE` for it. The family copies the schedule pattern at each site:

- `settings.rs`:
  - the `skills` field and `skill_seen`;
  - the `for_protocol` clear;
  - `SettingKey`: the variant, `is_skill`, `since`, `Display` and `FromStr`;
  - `SettingValue::Skill`;
  - the two edits and their `key` and `value` arms;
  - a frozen protocol 11 parser test, beside the existing frozen tests in that file, that round-trips a projected copy. Protocol 11 changes no settings field, so its shape is protocol 9's.
- `coordinator.rs`:
  - a `skill_seen` map, raised by `numbered` and read by `merge` for a skill key, and rebuilt from setting and overwritten-item stamps as `schedule_seen` is;
  - the `is_top` rebuild;
  - `keep_skills` in `with_copy`, restoring the whole skill family below 12 as `keep_schedules` does;
  - a `skill_removed` arm in `merge`'s removed check, beside `schedule_removed`, where absence counts as removal only when a removed stamp exists;
  - a skill branch in `older` and in `passed_on_refusal`;
  - the `since()` gate, `behind`, and the `keys`, `get` and `put` arms.
- `messages.rs`: the asserts on each `*_SINCE` constant stay, `REFUSED_FIELDS_SINCE == 10` and `HOST_GATES_SINCE == 11` among them. Both asserts that this build speaks `PROTOCOL` (after #733, `PROTOCOL == HOST_GATES_SINCE` and the literal `PROTOCOL == 11`) become `PROTOCOL == SKILLS_SINCE` and `PROTOCOL == 12`.

**Rollout.** Replaced by the protocol floor ([ADR 0114](../adr/0114-a-link-below-the-protocol-floor-is-refused.md)): `MIN_PROTOCOL` is above `SKILLS_SINCE`, so a machine below 12 is refused at the hello. No skill edit is refused for a machine's protocol, `since()` returns `MIN_PROTOCOL` for a skill key, no copy is cut for a peer below 12 or merged from one, and the frozen protocol 11 parser test is gone. `skill_seen` stays. As first built: a create is refused unless every listed machine speaks protocol 12, as with schedules. A replace or a remove needs only the acting machine to speak 12. Forwarding uses the existing gate in `passed_on_refusal`, as schedule edits do.

**Wire types.** `SharedSettings`, `SettingValue` and `Edit` reach the web through `web/src/generated/wire.ts`, generated by `foundry-proto/src/wire_ts.rs`. A gives `SkillId` a visit there if it needs one, and regenerates the file with `FOUNDRY_BLESS=1 cargo nextest run -p foundry-proto wire_ts`.

**The overwritten item.** Its label is the skill's name. `value_text` in `attention.rs` prints `<name> · <size> · <first 8 of digest>`.

### Bundles

A bundle is an uncompressed ustar archive of the skill folder's regular files.

**Paths.** The same rules hold in the browser (`skillPicker.ts`, as `refused`) and in the daemon (`skills/bundle.rs`, as `422`). The numbers both sides use (10 MiB, 2,000 files, the name pattern, 100 and 155 bytes) come from `foundryd/src/web_limits.rs` into `web/src/generated/limits.ts`, as other shared limits do. A path is valid when all of these hold:

- it is relative and `/`-separated;
- no part is empty, `.` or `..`;
- it fits ustar's name field: at most 100 bytes, or split at one `/` into a prefix of at most 155 bytes and a name of at most 100 bytes;
- no two files share a path;
- no two paths are equal after Unicode NFC normalization and full Unicode case folding (`SKILL.md` beside `skill.md` or `ſKILL.md`, `straße.md` beside `STRASSE.md`, `é.md` written as U+00E9 beside `é.md` written as `e` and U+0301), since a case-insensitive or normalizing file system such as APFS would unpack them as one file;
- no file's path is a folder of another file's path (`a` beside `a/b`), compared after the same normalization and folding (`A` beside `a/b`).

Two strings are equal after NFC exactly when they are equal after NFD, so the daemon compares the canonical caseless form of Unicode's definition D145: NFD, then full case folding (`ß` to `ss`, `ſ` to `s`), then NFD again, with `icu_normalizer` and `unicase`, in `canonical_caseless` in `skills/bundle.rs`. Every check of a skill's paths uses that function, Delivery's recheck at unpack included. It is not `workspaces::fold`, which upper-cases then lower-cases each character with the standard library: that leaves `ẞ` apart from `ß` and `ss`, and the standard library has no normalization. Both crates are already in `Cargo.lock` under other dependencies, and `crates/foundryd/Cargo.toml` names them directly. The browser's picker in `skillPicker.ts` builds the same key with no library: NFD, then `toLowerCase` and `toUpperCase` on every character but dotless `ı` (upper-casing would join `ı` to `i`, and full case folding keeps them apart), then NFD again. Its key is upper case where the daemon's is lower case, and only equality of keys is used. The two agree on every character assigned in both the browser's Unicode version and `unicase`'s. `unicase` can fold a character newer than that version (it folds U+1DF95, unassigned in Unicode 17, to `ss`); the picker lets such a pair through and the daemon refuses it.

**The stored archive.** The daemon writes every stored bundle itself, deterministically, with the `tar` crate:

- regular files only, no directory entries;
- paths sorted by UTF-8 bytes;
- `Header::new_ustar()`, mtime 0, uid and gid 0, no user or group names, device numbers 0;
- mode 0755 for a file whose first two bytes are `#!`, else 0644. The browser cannot read exec bits, and this keeps a skill's scripts runnable.

The digest is the sha256 of that archive, from `ring`, which the workspace already declares. The one crate new to `Cargo.lock` is `tar`, for writing deterministically and reading with path checks. The pull request names it. `icu_normalizer` and `unicase`, which the path rule under Paths uses, were already in `Cargo.lock`, and `foundryd` declares them directly.

**Storage.** A machine holds a bundle when `<data_dir>/skills/<digest>.tar` exists, mode 0600. Every writer, whether upload or fetch:

1. writes `<data_dir>/skills/<digest>.<uuid>.part`;
2. checks its sha256;
3. takes `skills::bundle::LOCK`, a process-wide mutex;
4. renames the part over `<digest>.tar`.

A writer always renames, even when the digest is already held, so the file time is fresh. There is no store table and no unpacked copy.

**Cleanup.** `skills::bundle::cleanup(data_dir, &settings, now)` takes `LOCK`, then deletes:

- every `<digest>.tar` that no live skill names and whose file time is more than an hour before `now`;
- every `.part` file more than an hour old, whatever its digest;
- everything under `<data_dir>/skills/tmp/` more than an hour old.

The hour covers an upload whose `PutSkill` has not landed yet, and a fetch in progress. Because a writer renames under the same lock, cleanup can never judge an old file and then unlink a fresh one. The fetcher's loop calls `cleanup` (see Peer fetch).

### Upload

The browser walks the picked folder with the File System Access API and builds a ustar archive per skill in `web/src/skillPicker.ts`, with no library and no directory entries. It need not be canonical: the daemon rewrites it. The walk skips `.git`, `node_modules`, `.venv`, `__pycache__` and `.DS_Store` at any depth, and does not follow links. `skillApi.ts` sends it as a raw body, not through `api.ts`'s JSON `post`.

`POST /api/skills`, mounted behind `api::same_site` as schedules are, takes one skill's archive as `application/x-tar`. The route layers `DefaultBodyLimit::max(13 * 1024 * 1024)`, since axum's default is 2 MiB: 10 MiB of content plus 2,000 headers and their padding is just under 12 MiB. The daemon refuses with `422`, naming the reason, when:

- the archive does not parse;
- an entry is a link, a directory, a device or a FIFO;
- an entry's path breaks a rule under Paths;
- there is no `SKILL.md` at the root;
- the frontmatter, the YAML between a first line `---` and the next `---` line, read with `serde_yaml_ng`, has no string `name` matching the pattern, or no string `description` of 1 to 1,024 characters;
- the files total more than 10 MiB, or there are more than 2,000.

A body over the limit is `413`. Otherwise the daemon:

1. notes whether its local copy holds a live skill of that name;
2. rewrites the archive into canonical form and stores it;
3. sends `PutSkill` with a new random id through `Coordinator::edit`, which forwards it to the acting machine when this one is not acting;
4. answers `201 {"id": <id or null>, "name": <name>, "replaced": bool}`. `id` is the live skill of that name in the local copy when that copy holds the edit's stamp, and `null` when it does not yet. `replaced` is step 1's answer, as this machine saw it. A coordinator refusal goes through `edit_status`, as with schedules.

`POST /api/skills/{id}/remove`, also behind `same_site`, sends `RemoveSkill` and answers `204`. An unknown id is `404`.

There is no list route. The browser reads `state.settings.skills`.

### Peer fetch

**The route.** `POST /api/skills/bundle`, behind `same_site` like the rest, takes `{"digest": ..., "from": u64, "len": u64}`.

- `digest` must be 64 lowercase hex characters and `len` 1 to 2 MiB, else `422`.
- It answers `200` with up to `len` bytes of `<digest>.tar` from `from`, as `application/octet-stream`. An answer shorter than `len` is the end of the file, so `from` at or past the length answers `200` with an empty body.
- It answers `404` when this machine does not hold the digest.

A peer reaches the route through `Peers::call`, so each answer stays well inside the 4 MiB carried-body cap. Two allowlists name it:

- `api/carry.rs`'s `target` gains `["skills", "bundle"] => Some(Target::View)`, since `sync/call.rs::serve` refuses any path not on that list.
- `call.rs`'s `needs()` gains the arm `["", "api", "skills", "bundle"]`, which gates the route at protocol 12. The protocol floor stands in its place ([ADR 0114](../adr/0114-a-link-below-the-protocol-floor-is-refused.md)).

**The fetcher**, `skills::fetch::Fetcher`, runs one task per daemon.

- **Its loop** ticks every 15 seconds, and when a launch wakes it. On each tick it:
  - reads `store.settings()`, as the schedule loop does;
  - calls `cleanup`, once the first settings have arrived (`seq` > 0): before them no live skill names any bundle, so it would delete every one held;
  - fetches every live skill's digest that this machine does not hold. Digests a launch is waiting on go first.
- **A fetch** asks online peers in priority order, starting at offset 0.
  - Each `Peers::call` is wrapped in a 20-second timeout.
  - A `404`, a failed or timed-out call, or a bad peer moves to the next peer, starting again at offset 0. A bad peer is one that sends more than `size + 1024 × (files + 1)` bytes in total, the most a canonical archive of that skill can be.
  - The fetch stops at a short chunk. A sha256 mismatch deletes the part and moves to the next peer.
  - A digest still missing is tried again on the next tick, so a peer that comes back is asked.
- **Concurrency.** Each digest's fetch runs in its own task, one task per digest at a time. Background fetches, for digests no launch waits on, run at most four at once. A digest a launch waits on starts at once, outside that limit, even while background fetches stall. The loop takes launch wakes while fetches are in flight.
- **The seam.** The fetcher reaches peers through a trait, `skills::fetch::Chunks`, with one method, `chunk(peer, digest, from, len)`. `Peers` implements it with `Peers::call`. Unit tests give a fake that can stall, fail or answer `404`.
- **Waiting.** `Fetcher::wait(digests, deadline)` wakes the loop and returns when every digest is held or that waiter's deadline passes, whatever the peers are doing.
- **Missing skills.** `Fetcher` keeps the digests a launch's wait gave up on, and it is a `raise::Source`. It raises `skill_missing:<skill id>` for each skill that:
  - is live;
  - has a digest a launch gave up on;
  - this machine still does not hold.

  The item reads `<name> isn't on <machine> yet; a session started without it.`, with the todo `Wake a machine that has it, or upload it again.` It clears itself when the bundle arrives or the skill is removed. The web's `AttentionKind` union and `kindName` gain `skill_missing`.
- **Asking without waiting.** `Fetcher::want(digests)` wakes the loop with those digests first and returns at once. A digest asked for this way counts as given up on, for the item above.

### Delivery

**The session's skills folder** is `skills::folder(data_dir, id)`, which is `<data_dir>/sessions/<id>/skills/`. It is a pure function of the session id, so it can be found again after a restart. A factory session's folder from `sessions/factory.rs::folder` is the parent, `<data_dir>/sessions/<id>/`. Layout:

```
<data_dir>/sessions/<id>/skills/
  foundry/.claude-plugin/plugin.json   {"name":"foundry"}
  foundry/skills/<name>/...            unpacked from each live skill's tar
  lessons-delivered/                   P6's, not written by P5
```

**Wiring.** `Sessions` is built before `Peers` in `daemon.rs` and is shared by then. It therefore gets the fetcher through `set_skills(&self, Arc<Fetcher>)`, backed by a `OnceLock` as `secrets` is. `daemon.rs` then:

1. builds the fetcher once `Peers` exists;
2. calls `set_skills`;
3. spawns the fetcher's loop;
4. adds the fetcher as an attention source.

A daemon with no fetcher set delivers whatever bundles it holds and waits for none.

**At start**, `skills::deliver(data_dir, id, &settings, fetcher)` runs in `Inner::start` right after the id is chosen, before the first file is written and before the session is live:

1. It takes the live skills. Where two share a name, it keeps the higher stamp.
2. It opens every bundle this machine holds. A tar that is gone before it opens counts as missing.
3. If any digest is missing, a manual or scheduled start calls `fetcher.wait` with a deadline 30 seconds away, on tokio time, then opens the bundles that arrived. A factory start does not wait: it calls `fetcher.want` and goes on with what it holds. One factory pass serves every project, and a host factory start reaches `Inner::start` from that pass through `block_on`, so a wait there would hold up every project. `deliver` takes `Wait::Up(Duration)` or `Wait::No` for this.
4. On the blocking pool, it unpacks each opened bundle into `foundry/skills/<name>/`, rechecking each name and each entry path, and writes `plugin.json`. An open file stays readable if cleanup unlinks it.
5. It returns `Delivery { folder, skills: Vec<(String, String)> }`, the name and digest of each skill it delivered. With no live skills it returns `None`, and no folder is made.

A failed unpack, such as a full disk, fails the start as a failed settings write does: `discard` runs, and the person sees the error.

The `Delivery` feeds the rest of the start:

- `claude::allow_skills(&mut Value, &Path)` adds `permissions.additionalDirectories: [<folder>/foundry]` to the settings JSON from `settings_json` or `factory_settings_json`. A skill can then read its own `references/` and scripts without a permission prompt. `lessons-delivered/` stays outside the grant.
- `launch` gains `--plugin-dir <folder>/foundry`.
- `foundry-fake-agent` accepts and ignores `--plugin-dir`, as it does `--model`, so session tests with skills still start.

This holds for every session Foundry starts on a host: manual, scheduled and factory. The factory's own `factory-build` still comes from where it does today.

**At end.** `skills::end(data_dir, id)` removes `skills::folder(data_dir, id)`. It then removes the folder's parent if it is empty, ignoring any failure there, so a manual session leaves no empty folder. It runs in two places:

- **The `Event::Exited` branch of `event_locked`, before `remove_files`.** That one branch covers an exit, an archive (which kills the terminal), and a terminal found gone after a restart, because `Inner::end` goes through it.
- **`discard`,** for a failed start.

A removal that fails is logged.

**`open_sessions`.** Its finished-session check also requires the skills folder to be gone. A daemon that stopped between `skills::end` and `remove_files`, or a removal that failed, gets the exit applied again at the next start, which runs `skills::end` again.

**Folders with no record.** `deliver` unpacks before the session's record exists. A daemon that stops in that window leaves a folder no record names. At startup, beside `remove_orphan_given`, the daemon runs `skills::end` for each `<data_dir>/sessions/<uuid>/skills/` whose id has no record and no settings file. A live session always has both.

**Leaving the folder alone.** `take_up` keeps the folder of a session that is still running. The factory sweeper `sweep_ended` skips a session whose `skills/` folder still exists, so `skills::end` is the only thing that removes it.

**Factory sessions on Vims.** A factory session's files in its workspace live under `turns::session_dir(session)`, which is `/workspace/.foundry/<session>/`. Its skills folder there is `<session_dir>/skills/`.

- **The flag.** `LAUNCH_SCRIPT` decides it on the box, with no host state:
  - Turn 1 adds `--plugin-dir "$dir/skills/foundry"` to Claude's arguments when that folder exists, and then writes the empty marker `$t/plugin` in its turn folder.
  - Turn `n > 1` adds the flag only when `$dir/turn-1/plugin` exists.

  A delivered folder only exists after a complete unpack. So a session keeps on every turn the choice turn 1 made, even if a late delivery lands mid-session. A session started before E, and one with no live skills, run without the flag. After a failed delivery the flag is still turn 1's folder check.
- **The step.** `start_session_of` reads the live skills from the worker's store settings and adds `Step::Skills` (in `factory/vims/keys.rs`) to the session's attempts only when there are some.
- **Before turn 1's launch,** while `Step::Skills` is in the attempts, `carry_launch` first looks the step's key up (`op_by_key`).
  - Only when Vims holds no operation for it, and the workspace runs (`Ready::Run`), does the worker build anything. A workspace asleep or not ready is handled as the body step handles it, and nothing is built.
  - It reads the settings, releases the store lock, and runs `skills::deliver` with `Wait::No` into `<data_dir>/skills/tmp/<session>.<uuid>/`. No store lock is held across a Vims call.
  - It sends one `vims exec` built by `factory::vims::skills::vims_exec(dir, key, tar) -> Exec`, with `dir` `<session_dir>/skills`, the step's key, and the tar bytes as stdin. The script reads `$dir` from `$1`, the key from `$2` and the tar's length in bytes from `$3`, and the exec's timeout is `cli::LIMIT`'s 30 seconds. It reads exactly that many bytes of standard input with `head -c` into `$p.tar`, never up to end of file. Such an exec is sent without `--no-wait`, because on vims 0.1.0 an `exec --no-wait` that carries standard input never starts its command. It still carries its key, and with its `--timeout` it runs to the end even if the call is let go. Its operation is read from the `operation` event the exec streams, and a call that gets no answer finds it by its key, as any other does. A length that is not a number exits 2, and fewer bytes than the length exit 1 after removing the staging folder and the partial tar. Stdin is a tar, written by the `tar` crate, of the temp folder's children, so its paths start at `foundry/` with no extra top folder. The script is shown below. `$dir` is `<session_dir>/skills`, and `$tag` is the exec's key with each `/` replaced by `-`, so each exec stages into its own flat folder. It uses plain POSIX `mv`, since the script tests also run on the macOS CI job, where `mv -T` does not exist.

- When `$dir` is absent, `mv` is one atomic rename, so the folder appears complete or not at all.
- When an overlapping exec published first, `mv` puts the staging folder inside `$dir` under its own unique name, and the next line removes it. Claude loads only `$dir/foundry`, so that brief extra folder is never read.
- The script exits 0 when `$dir/foundry` is there at the end, whoever published it.

    ```sh
    dir=$1; tag=$(printf %s "$2" | tr / -); len=$3
    umask 077
    [ -d "$dir/foundry" ] && exit 0
    digits "$len" "the length of standard input"
    p="$dir.part.$tag"
    rm -rf "$p" "$p.tar"
    mkdir -p "$p" || exit 1
    take "$len" "$p.tar" || { rm -rf "$p" "$p.tar"; exit 1; }
    tar -x -f "$p.tar" -C "$p" && mv "$p" "$dir"
    rm -rf "$p" "$p.tar" "$dir/${p##*/}"
    [ -d "$dir/foundry" ]
    ```

    `digits` and `take` are the shared helpers of `factory::vims::stdin_take!`, which the relay and turn scripts use too.

  - The host temp folder is deleted when the exec call returns, whatever its outcome. `cleanup` takes any left by a crash.
  - If `deliver` returns `None`, the step is dropped and nothing is sent.
- **While the operation runs,** turn 1 waits for it, as it waits for the body file.
- **Success.** When the operation exits 0, `Step::Skills` is dropped from the attempts with `write_entry`, as the body step clears `launch.body`, and turn 1 goes on. No later pass looks the key up again.
- **Retries.** `Step::Skills` gets the `PRECONDITION_FAILED` arm in `worker.rs::retry` that the body and turn steps have. An exec call that Vims does not answer (`launch_op` turns it into `Held::Wait`) also counts as an attempt. Both are bounded by `PRECONDITION_ATTEMPTS`. Before advancing to a new key, including at the bound, the worker looks up the key it just sent. If Vims holds an operation for it, the worker polls that operation while it reports running.
- **An unreadable lookup** before the first send is held as `Held::Wait`, as the body step holds one, and counts as an attempt.
- **A failed delivery:** a refusal, a non-zero exit, an operation with no exit code, an operation whose status cannot be read, a lookup that cannot be read once the attempts are used up, a local `deliver` or tar error, or the attempts used up. The step is dropped from the attempts, a warning naming the session and the workspace is logged, and turn 1 launches. The flag then follows turn 1's check alone. If an earlier exec published the complete folder before that check, every turn gets the flag. If not, no turn does, even if a publish lands later. Digests the wait gave up on raise the existing missing-skill item. Any other failure raises no item.
- **Wiring.** `VimsWorker` gets the data dir and the fetcher through a `with_skills` builder, like `paced`, so `VimsWorker::new` and `read` keep their signatures. `Factory::run` passes them through.
- **Removal.** No exec removes the folder on the box. It goes when the workspace is removed, as the session's other files do. P6 harvests before stop or remove (seam 1).

Manual Vims sessions (P2e) are not built. When they are, their launch calls `factory::vims::skills::vims_exec` with their own session directory, and their launch script passes the flag by the same rules.

A running session never changes. It keeps the copy it started with, whatever is uploaded or removed after.

### Seams for P6

These are the points P6 (`P6-skill-lessons.md`) builds on. P5 provides each point. P6's issues add the calls.

1. **Session end.**
   - On the host, in `skills::end`, before the folder is removed, from the `Exited` branch of `event_locked`, which `Inner::end` reaches at restart. The folder is removed even when P6's step fails. P6 may move the `skills::end` and `remove_files` calls into its spawned end task, keeping their order.
   - On factory Vims, in `factory/vims/worker/ends.rs::end`, after the turns settle and before the workspace is stopped or removed. `end_sessions_of` goes through it. P6's issue adds that call and lists the file.
2. **The folder of a session.** `skills::folder(data_dir, id)`. This is what P6 calls the session root: `foundry/` and `lessons-delivered/` sit inside it. On factory Vims it is `<session_dir>/skills/`, with the same layout.
3. **Before launch.** On the host, after `skills::deliver` returns and before the settings file is written and `launch` runs. On factory Vims, after `deliver` builds the temp folder and before the tar is sent, so P6's files go with it.
4. **Settings.** P5's `allow_skills` grants `<folder>/foundry` through `permissions.additionalDirectories`. P6 adds only its own `Edit` rule, inside `<folder>/foundry`.
5. **Folder handles.** After each successful upload, unchanged ones included, the page stores `{ handle: FileSystemDirectoryHandle, path: string }` in IndexedDB (database `foundry-skills`, store `handles`). The key is the `name` the route returned. `handle` is the picked root and `path` is the skill's folder relative to it (`""` for a skill folder). A failed upload leaves any earlier entry as it was.
6. **Upload and removal.** In `api/skills.rs`:
   - after every accepted `PutSkill`, with the skill's name and the new bundle's `references/field-lessons.md` bytes, or `None`;
   - after every accepted `RemoveSkill`, with the id and the name, read from the local copy before the edit.

   P6 decides what each one changes.

### UI

**Files.**
- New calls live in `web/src/skillApi.ts`.
- `web/src/api.ts` re-exports `Skill` and `SkillId` from `./generated/wire`, which A regenerates. `SharedSettings.skills` and `stamps` are already typed there.
- IndexedDB access lives in `web/src/skillHandles.ts`, with `get` and `put`, faked in tests since jsdom has no IndexedDB.

Settings gains a Skills category after Schedules. Its nav summary reads `12 skills`, or `None`.

`SettingsSkills.tsx`:

- **Add skills** calls `showDirectoryPicker`. The browser offers it only in Chrome and Edge, on a secure page. Where it is missing, the button is disabled with the note "Adding skills needs Chrome or Edge, with Foundry open at localhost or over HTTPS."
- **The picked folder.** If it holds `SKILL.md`, it is one skill. If not, each direct child folder holding `SKILL.md` is a skill. If neither, the page says "That folder has no SKILL.md, and no folder in it has one."
- **The name.** For each skill, the browser tries to read the frontmatter `name`: the first `name:` line between the first `---` line and the next, with surrounding quotes removed. This is a preview only. When it finds no name it can read, the row stays importable and says "Name checked on import". The daemon's check accepts or refuses the upload, and the name it returns is the handle key.
- **The review list** has a row per skill: its folder name, its frontmatter name when it differs, its size, and one of:
  - `new`;
  - `replaces` (a live skill has the previewed frontmatter name);
  - `refused`, with the reason. A skill over 10 MiB or 2,000 files lists its five largest files with their sizes, and a path that breaks a rule is named.
- **Import** uploads the rows that are not refused, one at a time, showing `12 of 40`. A row that fails shows the API's message and the import goes on. Each success stores its handle (seam 5).
- **The library** lists `state.settings.skills` by name. Each row shows:
  - the name, and the first line of the description;
  - the size;
  - `/foundry:<name>`, with a copy button;
  - Remove, after a confirm;
  - "Duplicate name" on each skill whose stamp is lower than another skill's of the same name, by `Stamp`'s order.
- **Find a skill**, a field above the library that stays in view while the library scrolls, keeps the rows whose name or description holds every word typed, in any case, in the library's order. It marks those words, shows each kept row's whole description, and counts `3 of 60 skills` (`60 skills` while empty). With no row kept it says `No skill matches "<words>".` Esc, or the clear button, empties it. It filters the page only and sends nothing.

## Risks

- **The description list costs context and could be cut short.** Every session lists every skill's name and description, as Claude Code does for installed skills. A probe on Claude Code 2.1.322 with 301 plugin skills, each with a description of about 250 characters, still chose the last one by description and ran it by slash. Claude Code does not document a listing budget, so a much larger library, or a later version, may shorten the list. Issue D's contract test pins the behaviour. The 1,024-character description cap bounds what one skill adds.
- **A plugin must be passed as its own folder.** In the probe, a folder of plugins skipped a child that had no `plugin.json`. Delivery passes `<folder>/foundry` directly and writes `plugin.json` anyway.
- **A repo skill wins the bare name.** When a repo's `.claude/skills` has a skill with the same name, `/<name>` runs the repo's. `/foundry:<name>` always reaches Foundry's, and the Skills page shows that form.
- **A factory session can miss a skill a manual one would wait for.** A factory start, host or Vims, takes only the bundles its machine holds, so the pass never waits on a peer. A skill uploaded moments before a claim may be absent from that run; the missing-skill item says so, and the next run has it. Vims delivery still blocks the pass for up to 30 seconds while `vims exec` uploads the tar (`cli::LIMIT`).
- **A first session after an upload can miss a skill.** If no online peer holds the bundle within 30 seconds, the session starts without it and the missing-skill item says so. The usual cause is that the uploading machine is asleep. The item is raised by the machine that started the session and shows in that machine's list, as `gateway_unhealthy` does.
- **Two skills can share a name after a split.** Both creates pass on their own side. Delivery uses the higher stamp, and the page flags the other for removal.
- **Vims sends the whole folder once per session.** Tom's library is about 25 MB under the cap. `cli::LIMIT` bounds the whole `vims` call, stdin included, at 30 seconds. Issue E starts with a `vims_contract.rs` test that sends 25 MB on `vims exec` stdin within that limit. If it fails, E stops and asks on the issue for a decision. A per-box digest cache is the likely answer.
- **Each host session unpacks the whole library.** About 25 MB of writes per session for Tom's library, removed at session end. A hard-linked shared copy would save the writes, but P6 rewrites files inside the folder, and a write through a hard link would change the shared copy.
- **The picker needs a secure page.** Uploading works from Chrome or Edge at `localhost`, or over HTTPS. Foundry opened over plain HTTP at a Tailscale address cannot add skills. The disabled button says so.
- **The protocol bump.** No skill can be created until every listed machine speaks protocol 12. The protocol floor now stands in place of that refusal ([ADR 0114](../adr/0114-a-link-below-the-protocol-floor-is-refused.md)).

**Council requests not adopted.**

- *A per-edit receipt,* recorded with numbering, so an upload on a machine that is not acting answers the accepted id at once. The route instead reads the id from the local copy, as schedules do, and answers `null` when the stamp has not arrived. Nothing depends on that id.
- *A protocol check on the actual sending link.* P4's council declined this for the same reason: a forwarded edit is still numbered once.
- *A per-digest reservation* across upload, fetch, delivery and cleanup. The same races are covered by unique part names, one lock over rename and unlink, the hour's grace, and opening a tar before waiting.
- *Skipping the post-answer sync wait for chunk calls.* The 20-second timeout around each call bounds it.
- *A recovery marker for a failed folder removal.* `open_sessions` already applies the exit again while the folder exists.
- *An attention item for a failed Vims delivery.* The warning is logged, and the session still runs. Only a bundle the machine lacks raises an item.
- *Removing the Vims folder when a session ends but its workspace stays.* The session's other files stay too, under a folder no later session uses.

## Cut

Six issues. A waits for PR #733. B and C follow A in a line, and D and E build on C. F waits for D, so the UI cannot add a skill before a session can use it. A skill added through the API between B and D waits on each machine until delivery ships.

| # | Issue | Files | Blocked by |
|---|-------|-------|------------|
| A | Protocol 12 skill setting: `SkillId`, `Skill`, the two edits, the `breaks` rules, field checks and rewrite, the remove-stays-removed merge exception, the gating family at each site, the create-only rollout rule, the attention text | `foundry-proto/src/{ids,messages,settings,wire_ts}.rs`, `web/src/generated/wire.ts`, `foundryd/src/coordinator.rs`, `foundryd/src/attention.rs`, `foundryd/tests/fleet/coordinator.rs` | PR #733 |
| B | Bundles and routes: the `tar` dependency, path rules, canonical archive, validation, digest, storage, `LOCK` and `cleanup` (`skills/bundle.rs`), the upload, remove and chunk routes, their body limit and mount, the carry allowlist entry, the `needs()` arm | `Cargo.toml`, `crates/foundryd/Cargo.toml`, `Cargo.lock`, `foundryd/src/lib.rs`, a new `foundryd/src/skills/{mod,bundle}.rs`, `foundryd/src/api/mod.rs` (`pub mod skills;`), a new `foundryd/src/api/skills.rs`, `foundryd/src/api/carry.rs` (`target` and its test), `foundryd/src/sync/call.rs`, `foundryd/src/daemon.rs` (mount), `foundryd/src/web_limits.rs`, `web/src/generated/limits.ts` | A |
| C | Fetcher: `Fetcher`, the `Chunks` trait and its fake, `want`, its loop, the call timeout, the per-digest tasks and the limit of four, `wait`, the cleanup call, the missing-skill source and `Kind::SkillMissing`, its spawn and source registration, and a two-machine fleet test where the second machine fetches a bundle uploaded on the first | a new `foundryd/src/skills/fetch.rs`, `foundryd/src/skills/mod.rs`, `foundryd/src/attention.rs`, `foundryd/src/daemon.rs` (spawn and `attention`), `web/src/attention/attention.ts` and its test (`AttentionKind` and `kindName`), `foundryd/tests/fleet/main.rs`, a new `foundryd/tests/fleet/skills.rs` | B |
| D | Host delivery: `skills::folder`, `skills::deliver` and its `Wait`, `skills::end`, `set_skills`, `allow_skills`, `--plugin-dir`, the `open_sessions` check, the startup sweep of folders with no record, the sweeper skip, the fake agent's flag, and a `#[ignore]` contract test | a new `foundryd/src/skills/deliver.rs`, `foundryd/src/skills/mod.rs`, `foundryd/src/sessions/{mod,claude,factory,tests}.rs`, `foundryd/src/daemon.rs` (`set_skills`), `crates/foundry-fake-agent/src/main.rs`, `foundryd/tests/claude_contract.rs`, `foundryd/tests/fleet/skills.rs` (`deliver` on the second machine gets the skill) | C |
| E | Factory Vims delivery: the 25 MB stdin contract test first, `factory::vims::skills::vims_exec`, `Step::Skills`, the readiness check and lookup-first send, its retry and success, the flag and the turn-1 marker in `LAUNCH_SCRIPT`, the `with_skills` builder | `foundryd/src/skills/{mod,deliver}.rs`, `foundryd/src/factory/vims/{keys,turns,worker,fake}.rs`, `foundryd/src/factory/vims/worker/turns.rs`, `foundryd/src/factory/vims/turns/tests.rs`, `foundryd/src/factory/vims/worker/tests.rs`, `foundryd/src/factory/vims/worker/tests/turns.rs`, `foundryd/src/factory/mod.rs`, `foundryd/src/daemon.rs`, `foundryd/tests/vims_contract.rs` | D |
| F | UI: Settings → Skills, the picker, the frontmatter name, path checks and archive builder, the review list, import, the library rows, `skillHandles.ts` | `web/src/{api,skillApi,skillPicker,skillHandles,settingsNav,SettingsPage,SettingsSkills}.ts(x)` and their tests, including `settingsNav.test.ts` | D |

P6's issues name D (host seams), E (Vims seams), B (upload and removal seam) and F (the Skills page) as their blockers.

## Tests

- **Unit, setting.**
  - `breaks`:
    - create;
    - replace by name keeping the id;
    - replace picks the higher-stamped of two same-name skills;
    - create over a removed id;
    - each field refusal (name, description, digest, size, files);
    - remove of an unknown id.
  - The rewrite to `PutSkill` with the computed value.
  - Merge: higher stamp wins; a removal survives a put from the far side of a split.
  - The protocol gating at every site, the frozen protocol 11 parser round-trip, and the create-only rollout rule with a listed peer whose protocol is unknown.
  - The serde shapes, and an old copy with no `skills` field.
- **Unit, bundle.**
  - The same files in a different order, with different mtimes, give the same digest.
  - A `#!` file gets 0755, any other 0644.
  - Each refusal:
    - unparseable;
    - `..`, `.` and an empty part;
    - an absolute path;
    - a 101-byte name with no split, and a split whose prefix is 156 bytes;
    - a link, and a directory entry;
    - a duplicate path, and `a` beside `a/b`;
    - no `SKILL.md`, a bad name, and a missing description;
    - 10 MiB plus one byte, and 2,001 files.
  - A store of a held digest renames and refreshes the file time.
  - Cleanup:
    - deletes an unreferenced tar over an hour old, and keeps a referenced one and an unreferenced one under an hour old;
    - deletes an old part file of a live digest, and an old folder under `tmp/`;
    - waits on `LOCK` while a writer renames.
- **Unit, fetch.**
  - Chunks are assembled in order, ending on a short chunk, including an empty one at an exact multiple of 2 MiB.
  - A `404`, a failed call or a call past 20 seconds moves to the next peer from offset 0.
  - A digest mismatch deletes the part.
  - More than `size + 1024 × (files + 1)` bytes stops the fetch.
  - A launch-requested digest arrives while four background fetches stall.
  - `want` returns at once, and the digest it names is fetched first and counts as given up on.
  - Two waiters share one fetch, and each `wait` returns at its own deadline with a stalled peer.
  - A missing digest is tried again on the next tick.
  - The missing-skill item is raised after a launch gives up, and clears when the bundle arrives or the skill is removed.
- **Unit, delivery.**
  - The folder layout and `plugin.json`.
  - Two skills with one name: the higher stamp is delivered.
  - A digest missing after the wait: the session starts without it.
  - A factory start with a missing digest does not wait, calls `want`, and starts without it.
  - A replace landing during the wait does not lose the bundle opened before it.
  - No skills: no folder, no flag, no `additionalDirectories`.
  - `deliver` runs before the settings file is written, and its folder is in the settings JSON and the argv.
  - `skills::end`:
    - runs on exit, on a failed start, and on a terminal found gone at restart;
    - removes an empty parent, and keeps a factory session's parent.
  - `open_sessions` applies the exit again while the skills folder exists.
  - At startup, a skills folder with no record and no settings file is removed, and a live session's folder beside it is kept.
  - `take_up` keeps the folder, and the sweeper skips a session whose `skills/` folder exists.
  - A session test with live skills starts the fake agent with `--plugin-dir`.
- **Route.**
  - Upload:
    - `201` new, with `name`;
    - `201` for a body between 2 and 13 MiB;
    - `201` replaced;
    - `413` at 13 MiB plus one byte;
    - one `422`;
    - an upload on a machine that is not acting answers `id: null` before the copy arrives.
  - Remove: `204` and `404`.
  - Chunk: `200`, a short `200` at the end, `404`, and `422` for a bad digest.
  - A carried chunk call through `Peers::call` reaches the route.
- **Vims.**
  - The contract test: 25 MB on stdin within `cli::LIMIT`.
  - `Step::Skills` is added only when live skills exist.
  - `carry_launch` looks the key up before it builds the tar, and builds nothing while an operation is held or while the workspace does not run.
  - An unreadable first lookup waits and counts as an attempt; the step is dropped only once the attempts are used up.
  - Exit 0 drops `Step::Skills`, and the next pass looks nothing up.
  - A successful extract leaves `<session_dir>/skills/foundry/.claude-plugin/plugin.json`.
  - The script:
    - unpacks through a flat staging folder named by its key, and removes it after;
    - exits 0 when the folder exists;
    - with two overlapping execs, publishes one complete folder, leaves no staging folder inside `$dir` and none beside it, and passes on the macOS job as on Linux.
  - `PRECONDITION_FAILED` and an unanswered exec are retried at most `PRECONDITION_ATTEMPTS` times, then the step is dropped and turn 1 launches, and the flag follows turn 1's folder check.
  - A failed step is dropped, logged, raises no item, and turn 1 launches.
  - `LAUNCH_SCRIPT` on turn 1 passes the flag and writes the marker when `<dir>/skills/foundry` exists, and does neither otherwise.
  - A later turn passes the flag only when turn 1's marker exists. A folder published before turn 1's check gives every turn the flag. One published after it gives no turn the flag. Both timings are tested with the attempts used up as well.
  - Before advancing a key, the just-sent key is looked up, and an operation found running is polled. An unreadable operation status drops the step, and turn 1 launches.
  - The host temp folder is gone after the exec returns.
- **Contract,** `#[ignore]`, `FOUNDRY_CONTRACT=1`. A delivered skill:
  - runs by `/foundry:<name>` and by bare `/<name>`;
  - runs when a prompt describes its job without naming it;
  - reads a file in its own `references/` with no permission denial, in a session without `--dangerously-skip-permissions`.
- **Fleet.** A bundle uploaded on one machine is fetched by the other, and `deliver` there gets the skill.
- **Component.**
  - The picker: skill folder, library folder, neither.
  - The walk skips the ignore list.
  - The frontmatter name: read, quoted, and unreadable (the row stays importable as "Name checked on import").
  - Each review state, including the five largest files on an over-cap skill and a path that breaks a rule.
  - Import goes on past a failed row, and stores a handle under the returned name only for a success.
  - The upload is sent as a raw body.
  - The library rows, copy, Remove, and the duplicate flag by stamp order.
