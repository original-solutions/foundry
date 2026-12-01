# Skills implementation plan

**Goal:** A person uploads skills once, from Settings → Skills. Every Claude Code session Foundry starts, on any machine, then has them: manual, scheduled and factory sessions. A long first prompt that starts with `/<skill>` still loads the skill. Lessons that sessions append to a skill's `references/field-lessons.md` come back to Foundry from every machine and can be written back to the folder the skill came from.

**Architecture:** Three specs, built as twelve issues.
- **The long-prompt fix:** a skill prompt too long to paste is typed as one short line naming a private body file.
- **P5:** a `Skill` shared setting on protocol 12. Each machine stores bundles as tars keyed by digest and fetches a missing one from a peer. Each session gets a per-session plugin folder, `foundry`, passed with `--plugin-dir`.
- **P6:** a `Lesson` shared setting on protocol 13. Each delivered `field-lessons.md` carries the held lessons. A harvest at turn end and session end reads what was appended. The Skills page writes lessons back through File System Access.

**Tech stack:** as P1 to P4. Rust with tokio, axum, serde. One crate new to `Cargo.lock`, `tar` (task 3). `foundryd` also declares `icu_normalizer` and `unicase` directly for P5's path rule; both were already in `Cargo.lock`. Web: React 19, TanStack Router and Query, Tailwind, Vitest with Testing Library.

**Specs:**
- [long-skill-prompts.md](long-skill-prompts.md);
- [P5-skills.md](P5-skills.md);
- [P6-skill-lessons.md](P6-skill-lessons.md).

Each task names the spec sections it implements, and the builder reads them. Where this plan and a spec differ, "Notes against the specs" at the end says which wins.

**How this plan is executed:** each task is one GitHub issue on `original-solutions/foundry`, filed with the `factory-issue` skill and built by the factory. Each task title lists its blockers in brackets; `#707` is an existing issue, the rest are task numbers. Every blocker is a tracker link. The plan gives each task its files, the interfaces other tasks rely on, and its acceptance tests. It leaves the code to the builder, which works test-first.

## Global constraints

- P1 to P4's constraints still hold:
  - one binary;
  - Tailscale and localhost only;
  - a machine writes only its own records;
  - no secret in a log line, error, record or API response;
  - nothing ordered by wall-clock time;
  - no `unsafe` without `// SAFETY:`.
- Tests first. No production change without a failing test before it.
- The gate is the one in `AGENTS.md`. Contract tests stay `#[ignore]`. `claude_contract.rs` runs with `FOUNDRY_CONTRACT=1`. `vims_contract.rs` runs with `FOUNDRY_VIMS_CONTRACT=1`, `FOUNDRY_VIMS_TEMPLATE` and `FOUNDRY_VIMS_TOKEN`. A task that adds a contract test runs it before opening its PR and pastes the result. If it cannot run it, the PR says the run is owed and uses `Refs #N`, not `Closes #N`, so the issue stays open, and its dependants stay blocked, until a person has run the test once and closed it. Task 6 is the exception (see its task).
- Edit only the files your task names, plus `crates/foundryd/tests/comment_baseline.txt`, which every Rust task may edit. When a task names a file another open task also edits, it names its anchor, and stays inside it. That covers its tests too: a task appends its tests in its own `mod` block, named after the task's subject, not at the end of a shared test module.
- New code carries no comments. `tests/no_comments.rs` checks each file against `crates/foundryd/tests/comment_baseline.txt`. A task whose edit changes a file's count rewrites the baseline with `FOUNDRY_COMMENT_BASELINE=write`, and resolves a merge conflict in the baseline by running that again on the rebased branch.
- New wire fields are `#[serde(default)]` and skipped when empty, as `schedules` is. A copy or record written before these tasks still parses.
- Protocol numbers: P5 takes 12 (`SKILLS_SINCE`) and P6 takes 13 (`LESSONS_SINCE`). Main is at 10, and #733 (closing #707) takes 11. If a number is taken when its task is built, the task takes the next free one, and every later number in both specs shifts with it.
- Any task that changes a type in `foundry-proto` that reaches the web regenerates `web/src/generated/wire.ts` with `FOUNDRY_BLESS=1 cargo nextest run -p foundry-proto wire_ts`. A task that changes `foundryd/src/web_limits.rs` regenerates `web/src/generated/limits.ts` with `FOUNDRY_BLESS=1 cargo nextest run -p foundryd web_limits`.
- Web copy follows the specs' wording exactly where they quote it.

## Review focus

The conditions most likely to hurt in use. Each has a test in the task named.

1. **A long scheduled prompt that starts with `/<skill>`**, on a machine whose permission mode would ask before reading a file. The skill loads, the session reads the body file with the Read tool, and no `permission_prompt` comes (task 1).
2. **A bundle missing when a session starts.**
   - A manual or scheduled session waits up to 30 seconds, then starts without the skill and raises `skill_missing`.
   - A factory start, host or Vims, never waits, so one factory pass is never held up for every project (tasks 4, 5 and 6).
3. **A mixed fleet during the upgrade.** No skill is created and no lesson is added until every listed machine speaks the new protocol. Replace, remove and export still work with a sleeping peer (tasks 2 and 8). A refused lesson add is sent again by the next harvest (task 9).
4. **Two Vims delivery execs overlap after a retry.** One complete folder is published, and no staging folder is left behind, on Linux and on the macOS CI job (task 6).
5. **A secret in an appended lesson.** It is hidden before the lesson leaves the machine. An unreadable secret store adds nothing, on the host and on Vims (tasks 9 and 10).
6. **A re-upload after Write to folder.** Only lessons that are written, or whose text is in the new file, are dropped. A lesson captured between the write and the upload stays (task 11).

## Order and lanes

| Task | Blocked by | Unblocks |
|------|------------|----------|
| 1 long prompts | none | 5 |
| 2 skill setting | #707 | 3, 8 |
| 3 bundles and routes | 2 | 4, 11 |
| 4 fetcher | 3 | 5 |
| 5 host delivery | 4, 1 | 6, 7, 9 |
| 6 Vims delivery | 5 (and the probe before ready) | 10 |
| 7 Skills page | 5 | 12 |
| 8 lesson setting | 2 | 9, 11 |
| 9 host lessons | 8, 5 | 10 |
| 10 Vims lessons | 9, 6 | none |
| 11 lesson routes | 8, 3 | 12 |
| 12 lessons on the page | 11, 7 | none |

- Task 1 starts at once.
- P5's tasks run in a line, because each needs the last one's code.
- Task 8 runs beside tasks 3 to 5.
- After task 5, tasks 6, 7 and 9 can run together.
- Edits to `daemon.rs` at different places do not chain tasks, as P6 says for B and D. Tasks 9, 10 and 11 each edit it at their own place (the lessons queue and its consumer, the `Factory::run` call, the lessons mount), so task 11 runs beside tasks 9 and 10.
- Planned stops for a person: tasks 1, 5 and 9 add `claude_contract.rs` tests. No factory test spends model calls, so their runs are likely owed. Each of those PRs then uses `Refs`, and its dependants wait until a person runs the contract test and closes the issue. Task 6 waits for the hand probe before it is ready. These waits are planned, not stalls.

The factory's run and gate limits (Settings → Factory) set how many build at once. The longest chain is six tasks deep, such as 2, 3, 4, 5, 9, 10.

## Interfaces shared by tasks

These are the names and shapes that tasks built at different times must agree on. Types may change where the code demands it. Names and meaning may not.

```rust
// foundry-proto (task 2, P5 "The setting")
pub struct Skill { pub id: SkillId, pub name: String, pub description: String,
                   pub digest: String, pub size: u64, pub files: u32 }
// Edits: PutSkill { skill }, RemoveSkill { id }. Key: skill:<uuid>.

// foundry-proto (task 8, P6 §3)
pub struct Lesson { pub id: LessonId, pub skill: String, pub text: String,
                    pub session: SessionId, pub project: Option<ProjectId>,
                    pub at: u64, pub exported: bool }
// Edits: AddLesson { lesson }, ExportLesson { id }, RemoveLesson { id }. Key: lesson:<32 hex>.

// foundryd::skills (tasks 3 to 6)
pub fn folder(data_dir: &Path, id: SessionId) -> PathBuf;         // <data_dir>/sessions/<id>/skills
pub struct Delivery { pub folder: PathBuf, pub skills: Vec<(String, String)> } // (name, digest)
// Host (task 5): opens held bundles, waits up to `wait` for missing ones, unpacks into `into`.
pub async fn deliver(data_dir: &Path, into: &Path, settings: &SharedSettings,
                     fetcher: Option<&Fetcher>, wait: Duration) -> io::Result<Option<Delivery>>;
// Never waits; calls fetcher.want for missing digests (task 5 writes it, factory starts and task 6 use it).
pub fn deliver_now(data_dir: &Path, into: &Path, settings: &SharedSettings,
                   fetcher: Option<&Fetcher>) -> io::Result<Option<Delivery>>;
pub fn tar_folder(dir: &Path) -> io::Result<Vec<u8>>;               // task 6: the Vims stdin, rooted at dir's children
pub fn end(data_dir: &Path, id: SessionId);
pub fn vims_exec(dir: &str, key: &str, tar: Vec<u8>) -> Exec;
// skills::bundle (task 3)
pub fn path(data_dir: &Path, digest: &str) -> PathBuf;              // <data_dir>/skills/<digest>.tar
pub fn lessons_file(bundle: &Path) -> io::Result<Option<Vec<u8>>>;  // the bundle's references/field-lessons.md
// skills::fetch
pub trait Chunks { /* chunk(peer, digest, from, len) -> bytes */ }
impl Fetcher { pub async fn wait(&self, digests: &[String], deadline: tokio::time::Instant);
               pub fn want(&self, digests: &[String]); }

// foundryd::sessions::claude
pub fn quote_path(path: &str) -> String;                     // task 1
pub fn allow_skills(settings: &mut Value, folder: &Path);    // task 5: additionalDirectories <folder>/foundry
pub fn allow_lessons(settings: &mut Value, folder: &Path);   // task 9: one Edit rule inside <folder>/foundry

// foundryd::lessons (task 9 creates it; task 10 adds to it)
pub fn prepare(folder: &Path, skills: &[(String, String)],
               settings: &SharedSettings) -> io::Result<()>;  // task 9: lessons files and delivered copies
pub fn write_prompt(folder: &Path, shown_as: &str) -> io::Result<()>; // task 10: lessons-prompt.md, Vims only
pub fn id(session: SessionId, skill: &str, text: &str) -> LessonId;

// foundryd::api::lessons (task 11, beside the routes)
pub fn taken(settings: &SharedSettings, skill: &str, file: Option<&[u8]>) -> Vec<LessonId>;
pub fn of_skill(settings: &SharedSettings, skill: &str) -> Vec<LessonId>;
```

```ts
// web/src/skillHandles.ts (task 7). IndexedDB database "foundry-skills", store "handles", key = the name the upload route returned.
export interface SkillHandle { handle: FileSystemDirectoryHandle; path: string } // path "" for a skill folder
export function get(name: string): Promise<SkillHandle | undefined>;
export function put(name: string, entry: SkillHandle): Promise<void>;
```

On factory Vims, `carry_launch` (`factory/vims/worker/turns.rs`) runs, in this order: `deliver_now` into the temp folder (task 6), `lessons::prepare` and `lessons::write_prompt` (task 10, inserted between), then `tar_folder` and `vims_exec` (task 6). The Vims worker is synchronous, so nothing on this path is `async`. On the host, `Inner::start` runs `deliver` into `skills::folder(data_dir, id)` (task 5), then `lessons::prepare` (task 9).

Session folder layout, from P5 "Delivery":

```
<data_dir>/sessions/<id>/skills/          skills::folder; on factory Vims <session_dir>/skills/
  foundry/.claude-plugin/plugin.json      {"name":"foundry"}, passed as --plugin-dir
  foundry/skills/<name>/...               one per delivered skill
  lessons-delivered/<name>.md             task 9 (P6), never inside the plugin
  lessons-prompt.md                       task 10 (P6), on Vims only, written by lessons::write_prompt
```

## Tasks

### 1. fix: a long first prompt that starts with /skill still loads the skill []

- **Spec:** long-skill-prompts.md, all of Design, Cut and Tests.
- **Files:**
  - `crates/foundryd/src/sessions/claude.rs`, `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/sessions/factory.rs` (the quoting moves out of `with_body_path`), `crates/foundryd/src/sessions/tests.rs`;
  - `crates/foundryd/tests/claude_contract.rs`, `crates/foundryd/tests/comment_baseline.txt`;
  - `docs/claude-code-contract.md`, `docs/specs/P2e-vims-pool.md` (the Launch sentence and key list).
- **Produces:** the pure function that chooses the prompt or the line and body, the new `SessionError` variant, `claude::quote_path`, the body file `<sessions dir>/<id>.prompt.md` and its removal, and one `Read(//…)` rule appended to `permissions.allow` on the plain branch.
- **Tests:** the spec's Tests section. Unit tests go in `claude.rs`. Session tests go in `sessions/tests.rs`, and restart and orphan cases go in `sessions/mod.rs` `adopt_tests`. The contract test goes through `start_with`. Review focus 1.

### 2. feat: protocol 12 carries uploaded skills as a shared setting [#707]

- **Spec:** P5 "The setting", "Edits and the coordinator rules" (all of it, including "Protocol 12", "Rollout", "Wire types" and "The overwritten item"), Tests "Unit, setting".
- **Files:**
  - `crates/foundry-proto/src/{ids,messages,settings,wire_ts}.rs`, `web/src/generated/wire.ts`;
  - `crates/foundryd/src/coordinator.rs`;
  - `crates/foundryd/src/attention.rs`, in its `SettingKey` and `SettingValue` matches and `value_text`;
  - `crates/foundryd/tests/fleet/coordinator.rs`.
- **Produces:** `SkillId`, `Skill`, `PutSkill` and `RemoveSkill`, the `breaks` rules and replace-by-name, the removed-stays-removed merge arm (`skill_removed`), the protocol 12 family at every site P5 lists, and the create-only rollout rule.
- **Tests:** P5 Tests "Unit, setting". Review focus 3: a create with a listed peer of unknown protocol is refused, and a replace and a remove pass.
- **Before starting:** check that `HOST_GATES_SINCE` exists on main and `PROTOCOL` is 11. If not (#707 closed without #733 merging), stop and ask on the issue. Do not take 11.

### 3. feat: skills upload as bundles, stored by digest on each machine [2]

- **Spec:** P5 "Bundles", "Upload", "Peer fetch" → "The route", and "Seams for P6" 6 (as `lessons_file`). Tests "Unit, bundle" and "Route".
- **Files:**
  - `Cargo.toml`, `crates/foundryd/Cargo.toml`, `Cargo.lock` (the `tar` crate, `default-features = false`);
  - `crates/foundryd/src/lib.rs`, new `crates/foundryd/src/skills/{mod,bundle}.rs`;
  - `crates/foundryd/src/api/mod.rs` (`pub mod skills;`), new `crates/foundryd/src/api/skills.rs`;
  - `crates/foundryd/src/api/carry.rs` (`target` and its test), `crates/foundryd/src/sync/call.rs` (the `needs()` arm);
  - `crates/foundryd/src/daemon.rs` (the mount, beside the schedules mount);
  - `crates/foundryd/src/web_limits.rs`, `web/src/generated/limits.ts` (the caps and ustar lengths).
- **Produces:**
  - Path rules, the canonical archive, validation, the digest, storage, `LOCK` and `cleanup`.
  - Three routes: `POST /api/skills`, `POST /api/skills/{id}/remove` and `POST /api/skills/bundle`.
  - `skills::bundle::path`, and `skills::bundle::lessons_file`, which reads `references/field-lessons.md` from a stored bundle, with its own unit test. Task 3 does not call it. Task 11 calls it from the upload route after an accepted put, and reads the skill's name before a remove. Task 3 adds nothing for lessons to `api/skills.rs`.
- **Tests:**
  - P5 Tests "Unit, bundle" and "Route", including `201` for a body between 2 and 13 MiB, `413` past the limit, and `id: null` from a machine that is not acting.
  - The PR names the new dependency.

### 4. feat: a machine fetches a missing skill bundle from a peer [3]

- **Spec:** P5 "Peer fetch" (the fetcher, its seam, waiting, `want`, missing skills). Tests "Unit, fetch" and "Fleet".
- **Files:**
  - new `crates/foundryd/src/skills/fetch.rs`, `crates/foundryd/src/skills/mod.rs`;
  - `crates/foundryd/src/attention.rs` (`Kind::SkillMissing` and the source, apart from task 8's anchors);
  - `crates/foundryd/src/daemon.rs` (building the fetcher once `Peers` exists, its spawn and its attention source);
  - `web/src/attention/attention.ts` and its test (`AttentionKind` and `kindName`);
  - `crates/foundryd/tests/fleet/main.rs` (`mod skills;`), new `crates/foundryd/tests/fleet/skills.rs`.
- **Produces:**
  - `Fetcher` with `Chunks`, `wait` and `want`;
  - the 15-second loop, with `cleanup` on each tick once the first settings have arrived;
  - per-digest tasks, with four background fetches at most;
  - the `skill_missing:<skill id>` item, with the spec's text and todo.
- **Tests:** P5 Tests "Unit, fetch", using a fake `Chunks`. The fleet test: a bundle uploaded on one machine is fetched by the other. Review focus 2, the fetch side.

### 5. feat: every host session gets every skill through --plugin-dir [4, 1]

- **Spec:** P5 "Delivery" (from the start of the section through "Leaving the folder alone"), "Seams for P6" 1 to 4 on the host. Tests "Unit, delivery", the delivery case in "Fleet", and "Contract".
- **Files:**
  - new `crates/foundryd/src/skills/deliver.rs`, `crates/foundryd/src/skills/mod.rs`;
  - `crates/foundryd/src/sessions/{mod,claude,factory,tests}.rs`, `crates/foundryd/src/daemon.rs` (only `set_skills`; task 4 builds the fetcher, spawns it and adds its attention source);
  - `crates/foundry-fake-agent/src/main.rs` (accepts and ignores `--plugin-dir`);
  - `crates/foundryd/tests/claude_contract.rs`, `crates/foundryd/tests/fleet/skills.rs`.
- **Produces:**
  - `skills::{folder, deliver, deliver_now, end}` and `Delivery`;
  - `set_skills`, `allow_skills`, and `--plugin-dir <folder>/foundry` in `launch`;
  - the end in the `Exited` branch and in `discard`;
  - the `open_sessions` check, the startup sweep and the sweeper skip;
  - `deliver` with 30 seconds for manual and scheduled starts, and `deliver_now` for factory starts.
- **Tests:**
  - P5 Tests "Unit, delivery".
  - The contract test: a delivered skill runs by `/foundry:<name>`, by bare name, and by description, and reads its own `references/` with no denial.
  - Review focus 2, the host side.
- **Blocked by 1:** both tasks edit `Inner::start`, the settings JSON, `sessions/factory.rs` and `sessions/tests.rs`.

### 6. feat: factory sessions on Vims get every skill [5]

- **Spec:** P5 "Delivery" → "Factory sessions on Vims", Seams for P6 1 and 3 on Vims, Risks "Vims sends the whole folder once per session". Tests "Vims".
- **Files:**
  - `crates/foundryd/src/skills/{mod,deliver}.rs`;
  - `crates/foundryd/src/factory/vims/{keys,turns,worker,fake}.rs`, `crates/foundryd/src/factory/vims/worker/turns.rs`;
  - `crates/foundryd/src/factory/vims/turns/tests.rs`, `crates/foundryd/src/factory/vims/worker/tests.rs`, `crates/foundryd/src/factory/vims/worker/tests/turns.rs`;
  - `crates/foundryd/src/factory/mod.rs` (`Factory::run` passes `with_skills`), `crates/foundryd/src/daemon.rs` (only the `Factory::run` call, to pass the data dir and fetcher);
  - `crates/foundryd/tests/vims_contract.rs`.
- **Produces:**
  - `skills::vims_exec(dir, key, tar)` and `skills::tar_folder`;
  - `Step::Skills`, with the lookup-first send, an unreadable first lookup held as `Held::Wait`, and the retry and success paths;
  - the turn-1 marker and the flag in `LAUNCH_SCRIPT`;
  - `with_skills` on `VimsWorker`, delivering with `deliver_now`.
- **Tests:**
  - The 25 MB stdin contract test within `cli::LIMIT`, in `vims_contract.rs`.
  - P5 Tests "Vims". Review focus 4.
- **Before ready:** the probe decides the design, so it cannot be owed. Before this issue is marked `factory:ready`, a person runs a hand probe with Vims credentials: 25 MB of random bytes on `vims exec` stdin into a running workspace, timed against `cli::LIMIT`'s 30 seconds, and records the time and result in the issue's Notes. That recorded pass is task 6's contract run. The builder adds the test to `vims_contract.rs` and does not call Vims, and the PR uses `Closes`. If the probe fails, the issue stays `factory:proposed` until P5 settles a per-box cache.

### 7. feat: Settings → Skills adds a skill or a library from a folder [5]

- **Spec:** P5 "UI", "Seams for P6" 5. Tests "Component".
- **Files:**
  - `web/src/{api,skillApi,skillPicker,skillHandles,settingsNav,SettingsPage,SettingsSkills}.ts(x)` and their tests, including `settingsNav.test.ts`.
- **Produces:**
  - the Skills category after Schedules;
  - the picker for a skill or a library, the frontmatter name preview and the path checks, using `generated/limits.ts`;
  - the archive builder, the review list, sequential import and the library rows;
  - `skillHandles.ts` as above.
- **Tests:**
  - P5 Tests "Component".
  - The button is disabled, with the spec's note, where `showDirectoryPicker` is missing.

### 8. feat: protocol 13 carries skill lessons as a shared setting [2]

- **Spec:** P6 "Words", §3 "Storage and merge" (all of it). Tests "Unit, edits" and the "Fleet" cases.
- **Files:**
  - `crates/foundry-proto/src/{ids,messages,settings,wire_ts}.rs`, `web/src/generated/wire.ts`;
  - `crates/foundryd/src/coordinator.rs`;
  - `crates/foundryd/src/attention.rs`, in its `SettingKey` and `SettingValue` matches and `value_text`, apart from task 4's `Kind` and source;
  - `crates/foundryd/tests/fleet/coordinator.rs`.
- **Produces:**
  - `LessonId`, `Lesson`, and the three edits;
  - the `breaks` rules, the export rewrite and the raw-export guard;
  - the OR merge of `exported`, and `lesson_removed`;
  - the protocol 13 family at every site P6 lists, and the add-only rollout rule.
- **Tests:** P6 Tests "Unit, edits" and "Fleet". Review focus 3.
- **Built after:** task 2 has merged its protocol 12 family. The frozen parser test this task adds is protocol 12's.

### 9. feat: host sessions read and capture field lessons for delivered skills [8, 5]

- **Spec:** P6 §1, §2 "Capture" up to "When, on Vims" (host parts), and "What P6 needs from P5" 1 to 4. Tests "Unit, harvest", "Unit, delivered file", "Sessions" and "Contract".
- **Files:**
  - `crates/foundryd/src/lib.rs`, new `crates/foundryd/src/lessons.rs`;
  - `crates/foundryd/src/sessions/{mod,claude,turns,tests}.rs`, `crates/foundryd/src/daemon.rs` (only the queue before `Sessions::new`, `with_lessons`, and the consumer's spawn beside `sessions.adopt()`; not the `Factory::run` call);
  - `crates/foundryd/tests/claude_contract.rs`, `docs/claude-code-contract.md` (the `Edit` rule form and the `--append-system-prompt` result);
  - `crates/foundry-fake-agent/src/main.rs` (accepts and ignores `--append-system-prompt`).
- **Produces:**
  - `LESSONS_PROMPT` and `--append-system-prompt`, added when a `Delivery` exists;
  - `allow_lessons`;
  - `lessons::prepare`, writing lessons files for `Delivery.skills` only and the delivered copies, called after `deliver` in `Inner::start`;
  - the harvest, walking `lessons-delivered/`, with `lessons::id` and hiding through `hide_body`;
  - `lessons::Queue` and its consumer;
  - the turn-end harvest after `next_state`;
  - the end task: wait, final harvest, then `skills::end` and `remove_files` in P5's order.
- **Tests:**
  - P6 Tests "Unit, harvest" (all but the Vims placeholder check, which is task 10's), "Unit, delivered file" and "Sessions".
  - The contract test, covering `--append-system-prompt` and the `Edit` rule form.
  - Review focus 5, the host side.

### 10. feat: factory sessions on Vims read and capture field lessons [9, 6]

- **Spec:** P6 §1 (the Vims prompt), §2 "When, on Vims" and the harvest script. Tests "Vims".
- **Files:**
  - `crates/foundryd/src/factory/vims/{turns,worker,fake}.rs`, `crates/foundryd/src/factory/vims/turns/tests.rs`;
  - `crates/foundryd/src/factory/vims/worker/{turns,ends,tests}.rs`, `crates/foundryd/src/factory/vims/worker/tests/turns.rs`;
  - `crates/foundryd/src/factory/mod.rs` (`Factory::run` passes `with_lessons`), `crates/foundryd/src/daemon.rs` (only the `Factory::run` call, to pass the sender);
  - `crates/foundryd/src/lessons.rs` (`write_prompt` and the parser).
- **Produces:**
  - `lessons::write_prompt`, and the calls to `prepare` and `write_prompt` in `carry_launch` between `deliver_now` and `tar_folder`;
  - the prompt flag in `LAUNCH_SCRIPT` on the turns that get `--plugin-dir`;
  - `HARVEST_SCRIPT` and its parser;
  - `Slot::Harvest` in `tidy_turns`;
  - `Slot::EndHarvest` in `ends.rs::end`, after `end_turn` and before stop or remove, which also covers `end_sessions_of`;
  - the `VimsState` marks, `with_lessons` on `VimsWorker`, and the placeholder check on `Scope.hide`.
- **Tests:** P6 Tests "Vims", and the Vims placeholder case of "Unit, harvest". Review focus 5, the Vims side.
- **Not blocked by 11:** task 11 does not edit `lessons.rs`, and its `daemon.rs` edit is the lessons mount, apart from this task's `Factory::run` call. Issue #768 says the same.

### 11. feat: lesson routes, and a re-upload clears the lessons it took [8, 3]

- **Spec:** P6 §4 "Re-upload" and "Removal", and §5 "API". Tests "Unit, `taken` and `of_skill`" and "Route".
- **Files:**
  - `crates/foundryd/src/api/mod.rs` (`pub mod lessons;`), new `crates/foundryd/src/api/lessons.rs` (the routes, `taken` and `of_skill`);
  - `crates/foundryd/src/daemon.rs` (only the mount, beside the skills mount);
  - `crates/foundryd/src/api/skills.rs` (after an accepted put, `bundle::lessons_file` and `taken`; before a remove, the name read from the local copy, and after it, `of_skill` unless another held skill still has the name).
- **Produces:**
  - `GET /api/lessons`, `POST /api/lessons/exported` and `POST /api/lessons/{id}/remove`;
  - `RemoveLesson` for taken lessons on every accepted put, and for all of a skill's lessons on its removal while no other held skill has its name.
- **Tests:** P6 Tests "Unit, `taken` and `of_skill`" and "Route". Review focus 6.
- **Blocked by 8 and 3, not 9:** `taken` and `of_skill` live in `api/lessons.rs`, so task 11 does not edit task 9's `lessons.rs`. It needs task 8's `Lesson` and `RemoveLesson`, and task 3's `api/skills.rs` and `bundle::lessons_file`.

### 12. feat: the Skills page shows new lessons and writes them back to the skill's folder [11, 7]

- **Spec:** P6 §4 "Write to folder", "No handle in this browser", "Write all", "A cancelled picker", "No File System Access" and "Discard", and §6. Tests "Component".
- **Files:**
  - `web/src/{api,lessonsApi,settingsNav}.ts`, `web/src/SettingsPage.tsx`, `web/src/SettingsSkills.tsx`;
  - new `web/src/lessonWrite.ts`;
  - their tests.
- **Produces:**
  - the nav count, the band and the row chips and order;
  - the open row's lesson list and Discard;
  - Write to folder through `skillHandles.get`, the re-pick, Write all, and the Download fallback.
- **Tests:** P6 Tests "Component". Review focus 6, the browser side: ids are sent only after the file closes.

## Notes against the specs

- **P5's Cut blocks issue A on PR #733.** A blocker must be an issue, so task 2 is blocked by #707, the issue #733 closes.
- **Task 5 also waits for task 1.** The long-prompt spec says it neither waits nor is waited on, but both tasks edit `Inner::start`, the settings JSON and `sessions/tests.rs`, so they are chained to avoid a collision.
- **Task 11 runs beside tasks 9 and 10.** P6 says its D can be built beside B, and task 11 is: it keeps `taken` and `of_skill` in `api/lessons.rs` and does not edit `lessons.rs`, and its `daemon.rs` edit is at a place of its own. Task 10 adds to task 9's `lessons.rs`, so it waits for task 9, not task 11.
- **P5's `deliver` is split in two.** P5 describes one `deliver` with a wait, reached on Vims from the pass thread with `block_on`. Since #747, factory starts never wait, and the Vims worker is synchronous. So the plan adds `deliver_now`, which never waits, and gives both an `into` path, so task 6 can deliver into its temp folder without editing the host call.
- **P5 seam 6 is a function, not a marker.** New code carries no comments, so task 3 provides `bundle::lessons_file` and task 11 makes the calls.
- **Task 6 needs a person first.** P5 makes the 25 MB probe the first step of its issue E. The factory has no Vims credentials, so a person runs it before the issue is ready.
- **Task 8 runs beside tasks 3 to 5.** P6 says it waits for P5's setting issue (task 2), and that holds. Task 8 and task 4 both edit `attention.rs` at different anchors, and each issue names its own.
- **Which text wins.** The departures named in these notes win over the specs: the task chains, `deliver` and `deliver_now` with their `into` path, `tar_folder`, `bundle::lessons_file` and `bundle::path`, `lessons::write_prompt`, and the person's probe for task 6. Everywhere else the plan only restates the specs as Rust and TypeScript signatures for tasks built apart. Where such a signature and the spec's prose differ, the spec wins, and the builder notes the difference in its PR.

## Filing

- File the twelve issues in task order as `factory:proposed`, each with its `type:` label (task 1 `fix`, the rest `feat`), following `factory-issue` steps 4 and 5. Link each issue's blockers before filing the next.
- The plan is merged to `main` before any issue is marked `factory:ready`.
- Each body's `## Outcome` is the task's title sentence. `## Acceptance criteria` comes from the task's Tests line and the global gate. `## Notes` names `docs/specs/skills-plan.md` and the task number, the spec sections, and any anchor it shares with another open task. It copies in the task's Files and Produces lines, and the shared signatures the task writes or calls, since the body is the builder's brief.
- Before linking, check open PRs for changed files that overlap each task's list (`factory-issue` step 5).
- Mark issues `factory:ready` only after every link reads back.
