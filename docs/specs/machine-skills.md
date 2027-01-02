# Machine skills

Product: Foundry, a dark software factory that also runs manual sessions.

Status: approved by Tom 2026-12-20, version 4; versions 5 and 6 are proposed. Brainstormed with Tom on 2026-12-20. Reviewed by council over four rounds (claude, gemini, grok, astra, glmu): rounds 3 and 4 had no blocking item from any seat, and all five approve version 4; its round-4 fixes (the frontmatter alias, the placing host on the run, the drain pin) are folded in. Version 5 changes only the install command MS3 and MS8 quote (#2074), version 6 changes only MS15 (#2080), and both wait for Tom's approval. It replaces P5's library and delivery ([P5-skills.md](P5-skills.md)) and P6's write-back ([P6-skill-lessons.md](P6-skill-lessons.md), §4), and keeps P6's capture. See [docs/specs/README.md](README.md) for build status.

Version 2 changes:

- one shared, trusted stage instead of one per session; manual sessions that already load the hub as personal skills get no `--add-dir`;
- Read rules on the hub and its source folders, never their parents, and Edit deny rules so no session writes into the hub;
- the lessons prompt is keyed on the skill's name, and the source's lessons file is never deleted;
- Vims: a fresh tar per run, P5's ignore list, `factory-build` always in it and the run held when it does not arrive; both launch paths (headless turns and the relay) named; a new marker for in-flight sessions;
- the relaxed lesson rule, the retry on an older coordinator's refusal, the `settings.skills` filters, the composer and the schedule rewrite all move into issue A;
- appending checks the file did not change under it, skips folders outside a git work tree, and drops P6's already-exported lessons once;
- the running-session promise holds only on Vims;
- `PutSkill`, not `AddSkill`; an ADR; fuller file lists and tests.

Version 3 changes:

- a symlink inside a skill is followed only into a hub skill's source folder, never a parent;
- rules are `Read(//<dir>/**)` and `Edit(//<dir>/**)`, the hub stage is denied too, the deny-under-bypass contract run gates issue A, and a session working in the skills repo itself gets no deny;
- P6's lessons grant and prompt stay for every session that sees the hub, and review, arbiter and Director sessions get no lessons;
- Vims: `Step::Skills` is required for every factory run, a host with no hub holds the run at once, a failed delivery is recorded before the step is dropped, the relay marks its folder trusted, and an old session's exec still succeeds;
- `exported` lessons are dropped on every pass, appended ids are remembered until their removal lands, and the remaining drain race is stated;
- the composer reads every machine's hub, and the page's filter and nav move into issue A.

Version 4 changes: a skill's identity is its folder name, with P5's frontmatter names mapped on migration; both Vims shapes mark their folder trusted; a local factory build re-checks `factory-build` before launch; the placing host owns a Vims run's first delivery; the drain exception covers only the session's own repo; issue A leaves the Vims bundle path alone until B; wording left over from version 2 is fixed.

Version 5 changes (proposed, waiting for Tom's approval): MS3 and MS8 quote the install command with the clone joined to the install by `;` instead of `&&`, so pasting it on a machine where `~/rawphp-skills` already exists still installs `factory-build` (#2074, from [onboarding-personas.md](onboarding-personas.md) OP2 version 4); MS8's bare reason is 288 characters, under `REASON_MAX_CHARS`.

Version 6 changes (proposed, waiting for Tom's approval): MS15's suggestions follow the machine the New task box is set to, a named machine, this machine or Vims keeps **Start** off for a skill its hub lacks, and placement passes over a machine whose hub lacks the skill a prompt names (issue #2080).

## Why

P5 made Foundry keep its own skill library. A person picks folders in Chrome, Foundry stores them as tar bundles keyed by digest, peers fetch the bundles from each other, and every session gets a fresh copy, loaded as a plugin named `foundry` (`/foundry:<name>`). P6 then sends a skill's lessons back to the folder it was uploaded from through Chrome's File System Access, and decides which lessons were taken by comparing them with the next upload.

That is roughly 7,800 lines (`crates/foundryd/src/skills/`, `crates/foundryd/src/api/skills.rs`, `web/src/SettingsSkills.tsx`, `web/src/skillPicker.ts`, `web/src/skillHandles.ts`, `web/src/lessonWrite.ts`) that keep a second copy of something every machine can already have. Tom's skills live in one git repo (`~/EA/skills`). The skills hub installs them into `~/.agents/skills`, and every agent client on the machine (Claude Code, Codex, Grok) reads them through a symlink. Factory sessions start with `--setting-sources project,local` and see none of them except `factory-build`, which `stage_factory_skill` links in by hand. Manual sessions on another account's `CLAUDE_CONFIG_DIR` see none of them either.

P5 said Foundry "must not depend on what a machine has installed", because the VPS and Vims had none of Tom's skills. Git removes that reason for every machine Foundry runs on: each one clones the skills repo and runs its installer. Vims workspaces are thrown away after each run, so the host that places a run sends its hub with it. The reversal is recorded in an ADR (Cut A).

## Goal

A skill installed in a machine's hub works in every Claude Code session Foundry starts on that machine (manual, scheduled and factory), under its own name, `/<name>`, and by the model choosing it from its description. A factory run on Vims gets the hub of the host that placed it. Foundry keeps no copy of any skill. Lessons sessions capture are appended to the skill's source folder on one machine, where the person drains them with `apply-field-lesson` and commits.

Exit criterion: on a two-machine fleet (Mac and VPS), both machines have the skills repo cloned and installed, and no skill is uploaded to Foundry.

- A schedule set for the next minute, with the prompt `/<skill> ...`, runs on the VPS, and the session uses the skill.
- A New task session on the VPS whose prompt describes a skill's job, without naming it, uses that skill.
- A factory build placed on Vims from the Mac runs `/factory-build` from the Mac's hub.
- A VPS session appends a lesson. Within a minute of the turn ending, the Mac, which has the lessons switch on, appends it to `~/EA/skills/<name>/references/field-lessons.md`, and the Skills page no longer lists it.
- After a skill changes in git and the VPS pulls, the next VPS session uses the new text.

## Scope

In:

- How a host session sees the machine's hub, and what it may do there.
- How a factory run on Vims gets the placing host's hub.
- The lessons switch, and appending lessons to a skill's source folder.
- What the Skills page and the composer show.
- Removing the library, bundles, peer fetch, upload, picker and Chrome write-back, and the data they leave.

Out:

- Getting skills onto a machine. That is `git clone`, the skills repo's installer and `git pull`, done by a person or a scheduled task. Foundry does not run them.
- Choosing a subset of skills per project or per session kind. Every session sees the whole hub (Risks).
- Capturing lessons. P6 §1 to §3 stay as built, apart from what MS9 and MS10 change.
- Bash writing into the hub. Only the sandbox in [session-permissions.md](session-permissions.md) can stop a shell command, and MS2 gives that spec the paths to deny.
- Manual Vims sessions. P2e built them (#792, #795) and they keep the Vims profile's own skills; giving them the hub is a later change.

## Words

- **Hub**: the folder Claude Code reads the service user's personal skills from, `<service home>/.claude/skills`, the path `held.rs` already finds (`service_home`). On Tom's Mac it is a symlink to `~/.agents/skills`, whose entries are symlinks into `~/EA/skills`.
- **Hub skill**: a child of the hub whose name fits `skill_name_ok` and whose resolved folder holds a `SKILL.md`. Its name is the child's name, which is what Claude Code's slash command uses; the frontmatter `name` can differ (on Tom's Mac, `factory-build`'s says `build`) and is not its identity. Children starting with `.` (`.system`, `.trash`, `.backups`) fail the name rule and are never hub skills. A child with a `SKILL.md` whose name fails the rule (upper case, an underscore) is not a hub skill for Foundry: it is left out of the list, the Vims tar and lessons, and the page names it under "Skipped" (MS14). Claude Code may still load it on a host.
- **Source folder**: a hub skill's folder with every symlink resolved (`std::fs::canonicalize`). On the Mac, `~/EA/skills/<name>`.
- **Hub stage**: `<data_dir>/hub-stage/`, one folder per machine holding one symlink, `.claude/skills`, to the hub path as found (unresolved).
- **Session folder**: P5's `skills::folder(data_dir, id)` = `<data_dir>/sessions/<id>/skills/`, which keeps P6's `lessons/`, `lessons-delivered/` and nothing else on a host.

## Design

### Host sessions

**MS1. Seeing the hub.** At daemon start, and again before any session start that finds it missing or pointing elsewhere, the daemon writes the hub stage, replacing the link by a rename. A session gets `--add-dir <hub stage>` unless it already loads the hub as personal skills: a manual or scheduled session that passes no `--setting-sources` and has no `CLAUDE_CONFIG_DIR` (it reads `~/.claude/skills` itself, and a second path would list every skill twice). So:

| Session | `--add-dir <hub stage>` |
|---------|------------------------|
| Factory build and its feedback rounds (`project,local`) | yes |
| Manual or scheduled, default account | no |
| Manual or scheduled, another account's `CLAUDE_CONFIG_DIR` | yes |
| Review, arbiter, Director, council seat (`--setting-sources ""`) | no, as today |

A resumed session follows its kind's row.

The contract run (Tests) confirms each row: in the first three, each skill is listed once and `/x` loads; in the last, no hub skill is listed. If it shows Claude Code reads personal skills from `$CLAUDE_CONFIG_DIR/skills` and the row above double-lists, the issue changes that row to the form the run shows.

- **Trust.** Before a launch that passes the flag, the start marks the hub stage trusted with `mark_trusted_locked` in the state file that session reads: the account's `.claude.json` when `CLAUDE_CONFIG_DIR` is set, otherwise the service user's. It is one path per machine, so each state file gains one entry, ever. This replaces today's mark on `<data_dir>/factory-skill`.
- `--setting-sources` stays as it is for every kind, so the person's own hooks, permissions and MCP servers still stay out of factory sessions.
- The repo's own `.claude/skills` still applies. When a repo skill and a hub skill share a name, the repo's wins, as Claude Code does for any project and personal skill (Risks).
- `--plugin-dir` and the `foundry` plugin go. A skill is `/<name>`.
- A machine with no hub (the path does not exist or is not a folder) writes no hub stage and passes no flag. Its sessions have only the repo's own skills.
- **Live, not pinned.** The link is live. A host session that reads a skill's file after a `git pull` reads the new file, and a pull that is part way through can show a half-updated skill. Only Vims runs, which get a copy, keep what they started with (Risks).

**MS2. What a session may do in the hub.** For every host session that sees the hub (the table's "yes" rows and the default-account row), the **hub paths** are the hub stage, the hub path as found, the resolved hub, and each hub skill's source folder. Never a parent.

- `allow_read` gains a folder form that writes `Read(//<path>/**)`. Each hub path gets one. Paths are given both as found and resolved; the contract run records which ones Claude Code needs, and the issue keeps only those.
- A new `deny_edit` writes `Edit(//<path>/**)` deny rules for the same paths. `Edit` covers the Edit and Write tools ([P6](P6-skill-lessons.md) §1, measured on 2.1.332), so a session cannot change a skill or create a `references/field-lessons.md` in one through either. Deny rules win over allow rules.
- **The drain.** A session whose worktree is inside the git work tree that holds some source folders (the skills repo itself) gets no deny rules for those source folders, so `apply-field-lesson` and skill edits work there as in any repo. Source folders in other repos keep their deny rules. The drain runs in the clone the hub points at, not in a Foundry worktree of it, since only the clone holds the appended lessons.
- **The bypass gate.** Factory sessions run with `--dangerously-skip-permissions`, and `docs/claude-code-contract.md` records that bypass allows edits default mode refuses. Issue A's contract run (Tests) must show the deny rule refusing an Edit and a Write through the hub stage path and the resolved path in a factory session. It is a gate: issue A does not merge with that run owed. If the run shows the deny does not hold under bypass, factory sessions get a `PreToolUse` hook that refuses Edit and Write on the hub paths instead; if that does not hold either, the factory row gets a copy of the hub in its session folder, built as MS6 builds the Vims tar, and no live link. The issue records which form held.
- `allow_skills` and its `permissions.additionalDirectories` entry go. P6's `allow_lessons` stays: `additionalDirectories` on `<session folder>/lessons` and `Edit(//<session folder>/lessons/*.md)`, as measured in `docs/claude-code-contract.md`, for every session that sees the hub, the default-account row included.
- [session-permissions.md](session-permissions.md) gets the same list for its sandbox: SP4's "the skill stage" becomes the hub paths for `allowRead`, and the same paths go in SP2's `denyWrite`, except the source folders in the repo a session is working in. Whichever spec is built second makes that edit.

**MS3. The factory-build special case goes.** `stage_factory_skill`, `skill_stage`, `<data_dir>/factory-skill/` and `local_factory_args`'s `--add-dir` for it are replaced by MS1. `factory-build` is a hub skill like any other. `held.rs` keeps its check under the same field (`MachineHeld.skill`), now true when the hub holds a hub skill named `factory-build`, so placement's rule ("no `factory-build`, no factory run") does not change. Because `skill` can lag one check (MS4), a local factory build checks the hub for `factory-build` again just before launch, and the run goes `stuck` with "this machine's skills hub has no factory-build; to install it, run this as the user foundryd runs as: git clone https://github.com/rawphp/skills ~/rawphp-skills; cd ~/rawphp-skills/factory-build && AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh" when it is gone. The command is `FACTORY_BUILD_INSTALL` in `crates/foundryd/src/skills/hub.rs`.

**MS4. What a machine reports.** `held.rs`'s check also lists the hub skills into a new `MachineHeld.hub: Option<Vec<HubSkill>>` (`#[serde(default)]`, skipped when `None`). `None` means no hub. `HubSkill { name, description, alias }`, where `alias` (`Option<String>`, `#[serde(default)]`, skipped when `None`) is the frontmatter `name` when it differs from the folder name, and the description is read from `SKILL.md`'s frontmatter and cut to `SKILL_DESCRIPTION_MAX` characters; a `SKILL.md` that cannot be read or has no `description` gives an empty one. The list is sorted by name. `MachineHeld.skipped: Vec<String>` (`#[serde(default)]`, skipped when empty) names the children MS14 lists as skipped.

The check runs every 5 seconds (`CHECK_EVERY`). Each check lists the hub's children and stats each one's `SKILL.md`, so a skill repaired in place is seen at once; it parses a `SKILL.md`'s frontmatter again only when its `FileStamp` changed. A hub that is part way through a reinstall can drop `factory-build` for one check; `skill` goes false only after two checks in a row miss it.

**MS5. End.** A host session's end removes its session folder (P5's `skills::end`), which holds only lessons, and the startup pass for session folders no record names stays. Nothing removes the hub stage or follows its link. A test pins that ending a session leaves the hub stage, the hub and every source folder in place.

### Vims

**MS6. The hub tar.** Every Vims factory session has `Step::Skills` in its attempts. `has_live_skills()` (`factory/vims/worker/turns.rs`), which read `SharedSettings.skills`, goes. `Factory::with_skills` passes the hub path instead of the fetcher. A worker whose machine has no hub, or whose hub has no `factory-build`, makes the run stuck at once, as MS8 says. The host that placed the run makes its first delivery. The placing machine is recorded at create as `placed_by: Option<MachineId>` on the run's Vims record (`#[serde(default)]`, skipped when `None`; `None` is a run from before this build). A machine that takes the run over before turn 1 first looks for a delivery the workspace already holds and reuses it; otherwise, when it is not `placed_by`, it makes the run stuck as MS8 says. So a run never gets a different machine's hub than the one it was placed with. The worker builds the tar fresh for each run on the blocking pool and sends it through P5's `Step::Skills` exec (`factory::vims::skills::vims_exec`) as today. The ask of Vims (`ask_vims` in `factory/vims/rules.rs`) no longer checks that the Vims profile holds `factory-build` (`check_skill`, `profile_skill`): the hub delivers it (Tom, 2026-12-20). The tar holds:

- `.claude/skills/<name>/...` for each hub skill, from its source folder;
- P6's `lessons/`, `lessons-delivered/` and `lessons-prompt.md` (MS9), for the skills the tar holds and no others.

Inside a skill, entries named in P5's ignore list (`.git`, `node_modules`, `.venv`, `__pycache__`, `.DS_Store`) and the skill's own `references/field-lessons.md` are left out. A symlink inside a skill is followed only when it resolves inside some hub skill's source folder and is not a folder it is already inside (no cycles); what it brings in counts against the caps and the ignore list. Any other symlink is left out. The source lessons file read for MS9 obeys the same rule. Every entry path is checked as P5 checks one. Each file left out for a reason other than the ignore list is named in the run's log.

**MS7. Size.** A hub skill over `SKILL_MAX_BYTES` (10 MiB) or `SKILL_MAX_FILES` (2,000) files after the ignore list is left out, and the log names it and its size. The whole tar is capped at 25 MB, the size P5's stdin contract test proved within `cli::LIMIT`; past it, the largest other skills are left out first. `factory-build` is never left out: if it alone breaks a limit, the run is held as below, with "factory-build is <size> and <files> files, over the Vims limit". The 25 MB is measured on the finished tar, lessons files and headers included. Measured on Tom's Mac on 2026-12-20: 156 skills, 67.8 MB after the ignore list; 152 skills and 4.3 MB after the per-skill caps; `factory-build` is 90 KB.

**MS8. Launch.** Both Vims launch paths change in the same issue:

- **Headless turns.** `LAUNCH_SCRIPT` (`factory/vims/turns.rs`): turn 1 checks `[ -d "$dir/skills/.claude" ]`, and when it holds passes `--add-dir "$dir/skills"` and the lessons prompt and writes the marker `$t/hub`. Turn `n > 1` passes them only when `$dir/turn-1/hub` exists. A session started before this build has `$dir/turn-1/plugin` and keeps `--plugin-dir "$dir/skills/foundry"` on its later turns until it ends.
- **The relay.** `relay_skills` (`factory/vims/worker/relay.rs`) passes `--add-dir "<folder>/skills"` and the lessons prompt when the tar published, never `--plugin-dir`.
- **Trust.** Before turn 1 in `LAUNCH_SCRIPT`, and before launch in the relay's script, the box marks `$dir/skills` (`<folder>/skills` on the relay) trusted in the workspace user's `.claude.json`, as `mark_trusted` does on a host. It is harmless where Claude Code would not ask; the contract run confirms both shapes load `/factory-build` with no prompt.
- **The exec.** `vims_exec`'s script exits 0 at its start when `$dir/.claude` or `$dir/foundry` exists, so a session started before this build that runs the step again still succeeds; its final check is for `$dir/.claude`. `$dir` there is the exec's unpack root, `<session_dir>/skills`.
- **A build workflow of the project's own.** For a run whose project names one ([P2-factory.md](P2-factory.md), "The build workflow"), read that skill for `factory-build` in MS3's check before launch, in MS6, in MS7's "never left out" and in the next point. Its stuck reasons are its own and carry no install command, as Foundry does not know where the skill comes from: `this machine's skills hub has no <skill>, which this project's Build workflow names`, and on Vims `the skills hub did not reach the Vims workspace; this project's Build workflow names the skill <skill>`.
- **A failed delivery holds the run.** P5 launched turn 1 after a failed `Step::Skills`. Now the tar carries `factory-build`, so turn 1 and the relay launch only once `skills/.claude/skills/factory-build/SKILL.md` exists in the workspace. A delivery that fails after its attempts, a host with no hub or no `factory-build`, or a tar without it, makes the run `stuck` with "the skills hub did not reach the Vims workspace; if the placing machine's hub has no factory-build, run this there as the user foundryd runs as: git clone https://github.com/rawphp/skills ~/rawphp-skills; cd ~/rawphp-skills/factory-build && AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh" (or MS7's size reason). A reason that says why the hub did not arrive gives that after the command, in brackets, so the 300-character cap on a run's reason (`REASON_MAX_CHARS`) can cut the why but never the command. The run's `stuck` state is written before `Step::Skills` leaves the attempts, so a daemon restart in between cannot launch turn 1. `relay_skills` returns the failure instead of an empty argument list. The Director or a person retries the run.

### Lessons

**MS9. Where a session's lessons file starts.** P6 §1 stays: each session's lessons file is `<session folder>/lessons/<name>.md`, the appended prompt points it there, and the delivered copy sits in `<session folder>/lessons-delivered/`. Changes:

- `LESSONS_PROMPT` is keyed on the name, not the load path, since a session may see a hub skill under the hub stage, `~/.claude/skills` or its resolved path: "For any skill `<name>` that has a file `<session folder>/lessons/<name>.md`, that file is its field lessons. Before you run such a skill, read it in full... Append it with the Edit tool, or the Write tool when the file does not exist yet, never with a shell command. ... This file is the skill's lessons path even where the skill's own text names `references/field-lessons.md` or any other path." The rest of P6's text stays. It stays one line whatever the number of skills. It names the Edit and Write tools because SP2 of `docs/specs/session-permissions.md` denies Bash writes to the lessons folder.
- Each lessons file starts from the hub skill's `references/field-lessons.md`, read from the source folder (the stub when it has none), then each held lesson for the skill that the text does not already hold (P6 §2 step 2). `prepare_one` reads the source file and never deletes or changes it; today it unlinks the delivered copy, which would now be the source.
- A lessons file is written for every hub skill on a host, and for every skill the tar holds on Vims. On a host it is written before launch into the session folder; on Vims into the tar (MS6).
- Lessons files, `LESSONS_PROMPT` and `allow_lessons` go only to sessions that see the hub. Review, arbiter and Director sessions and council seats ([council.md](council.md), CN2) get none, as they get no hub; today they get all three.

**MS10. A lesson names any skill.** Built in issue A, with the change that starts harvesting hub skills:

- `AddLesson`'s refusal "holds no skill with that name to add a lesson to" (`lesson_verdict` in `coordinator/edit_rules.rs`) becomes "the skill name is not 1 to 64 lowercase letters, digits and hyphens" (`skill_name_ok`). The 50-per-skill cap and the other refusals stay. No protocol change.
- An acting coordinator from before this build still refuses with the old phrase. `From<CoordinatorError> for NotAdded` sorts a refusal holding "holds no skill with that name" as `NotAdded::Again`, like `LESSON_ROLLOUT`, so P6's queue retries it (10 tries, 30 seconds apart) and the next harvest sends it again after that. A session-end lesson refused through that whole window is lost; updating the coordinating machines first avoids it.
- Every filter that keeps only lessons whose skill is held goes: `GET /api/lessons` (`api/lessons.rs`), delivery, the page's counts and `settingsNav.ts`. A lesson shows whatever its skill.

**MS11. The lessons switch.** One machine is switched on to write lessons into its source folders: `foundryd lessons write-here on|off`, stored in the machine's data dir, and reported as `MachineHeld.writes_lessons: bool` (`#[serde(default)]`, skipped when false). It is local to the machine, so it needs no settings family and no protocol. `on` also warns on stderr, and still exits 0, when the machine's hub holds no skills, or names the hub skills whose source folder is not inside a git work tree, whose lessons MS12 skips. The Skills page names the machine that has it on, and says when none does or when more than one does (MS14).

**MS12. Appending.** Every 30 seconds and whenever the settings copy changes, the daemon with the switch on first removes every held lesson whose `exported` is true, without appending: P6 already wrote those to a folder, and the person may have drained them. Doing it on every pass also catches one a late peer brings back. Then, for each held lesson whose skill is a hub skill here:

1. Skip the lesson, leaving it held, when the source folder is not inside a git work tree (no `.git` found walking up). A real folder inside the hub, outside the skills repo, would lose an appended lesson on reinstall.
2. Resolve `<source folder>/references/field-lessons.md`. Skip, logged, when `references/` or the file is a symlink or resolves outside the source folder. Create `references/` and the file with the stub title `# <name> field lessons` when missing.
3. Read the file. If it already holds the lesson (P6 §2 step 2), go to step 5.
4. Write the file with the lesson appended (P6's separators) next to itself, read the original again, and rename over it only if its bytes have not changed since step 3; otherwise start this skill over, up to three times, then leave the lesson held for the next check. A crash leaves the old file or the new one. One skill's file is handled by one task at a time.
5. Only after the rename succeeds, or the file already held it, send `RemoveLesson`. The daemon keeps the ids it appended in memory until their removal lands, and never appends one of them again; a failed removal is sent again on the next pass. A restart loses that memory, so a lesson appended, then drained before its removal lands, then followed by a restart, is appended once more. That is accepted.

A held lesson names a skill by name. Lessons captured under P5 name the frontmatter name; a lesson matches the hub skill whose folder name is that name or, failing that, whose `alias` is. MS9's lessons files and the page use the same match.

It appends only. It never commits, never edits a line already there, and never touches a file outside `references/field-lessons.md`. A failed read or write is logged once per lesson with the skill's name and the lesson's id, never its text, and retried on later checks without logging again. A lesson for a skill this machine's hub does not hold stays held, and the page lists it until it is appended or discarded.

Two machines with the switch on can each append the same lesson to different source folders before either removal lands. The page warns when more than one machine has it on; the append is not otherwise guarded. A drain that rewrites the file in the instant between step 4's second read and its rename can lose that drain's change or the appended lesson; the window is a few milliseconds and is accepted (Risks).

**MS13. What goes from P6.** `ExportLesson`'s sender, `POST /api/lessons/exported`, `api::lessons::taken`, the re-upload check, the removal of a skill's lessons when the skill is removed, Write to folder, Write all, Download, and the IndexedDB folder handles. `Lesson.exported` stays on the wire for parsing, is never set, and is read only by MS12's removal on every pass. `ExportLesson` stays parseable and is refused with "lessons are written by the machine with the lessons switch on".

### What a person sees

**MS14. The Skills page.** `/settings/skills` shows three things and adds nothing:

- **Lessons.** The band reads `<n> new lessons in <m> skills.` and then one of: `<machine> writes them to its skills folders.`; `No machine writes lessons yet. To have them written to your skills automatically, run this once on the machine that holds your skills source:`; or `<a> and <b> both write lessons. Turn it off on one.` Only when no machine writes, the command `foundryd lessons write-here on` follows on its own line, in its own box with a `Copy` button, and under it `From then on, that machine adds each new lesson to the skill's references/field-lessons.md by itself. It never commits.` `Copy` reads `Copied` for two seconds; when the browser refuses the clipboard, the command is selected and `Selected: press Ctrl+C or ⌘C to copy it.` shows. Each skill with lessons shows its list (project, date, text, `Show all` / `Show less`) and `Discard`, as today.
- **Skills.** One row per name across every machine's `hub`, with the description from the first machine that has one and the machines that have it, for example `Mac, VPS` or `Mac only`. The row with the most new lessons comes first, then by name. `Find a skill` works as built; the page's look, and where the field sits, are the `skills` frames of [settings-design.md](settings-design.md). The row's copy button copies `/<name>`. Under the list, `<machine> has no skills hub.` for each such machine.
- **Skipped.** When any machine reports `skipped`, a line per machine: `<machine> skips <names>: a skill name is lowercase letters, digits and hyphens.`

`Add skills`, Review, Import, Remove, `Duplicate name`, the `/foundry:` command, `written, waiting for upload` and every Write and Download button go. The settings list entry (`settingsNav.ts`, fed by `SettingsPage.tsx`, which now passes the machines' `held`) reads `<n> skills`, the count of distinct hub skill names, or `None` when no machine has a hub, with new lessons as a badge, `<m> new`.

**MS15. The composer and schedules.** Built in issue A, with the change that drops the `foundry` plugin, so nothing runs in between with the old form:

- The New task box's slash suggestions (`web/src/slashSkills.ts`, `Composer.tsx`) read every machine's `hub` names from `state.held` in `FleetViewContext` as `NewSession.tsx` does, and insert `/<name> `. With **let Foundry choose**, or with **Repeat** set, they are the union of every machine's hub. With a named machine they are that machine's hub, and with this machine or Vims they are this machine's hub (`listMachines().me`); Vims takes this machine's hub (MS6). A machine that has reported no hub suggests none.
- A prompt names a skill when it matches `^/([a-z0-9-]+)(\s|$)` and the name is a skill in at least one machine's hub (`namedSkill` in `web/src/slashSkills.ts`, `named_skill` in `crates/foundryd/src/placement.rs`). Any other prompt, such as `/code-review`, `/loop 5m`, a plugin command, `/Users/x` or plain text, is never checked.
- With a named machine, this machine or Vims, a prompt naming a skill that machine's hub lacks keeps **Start** off, with the line `<machine name> has no <name> skill. Pick a machine that has it, or let Foundry choose.` under the box (`noSkill` in `web/src/composerPlan.ts`). **let Foundry choose** is never kept off by it.
- Placement (`place` in `crates/foundryd/src/placement.rs`), for a task you let Foundry choose a machine for and for a scheduled run, passes over a machine whose hub lacks the named skill, or that has reported no hub, with the reason `<machine>: no <name> skill`. A direct API create on a named machine is not checked.
- On the acting coordinator's first pass of `schedule::run` after it starts, after its hold and before any schedule fires, it rewrites each held schedule whose prompt starts with `/foundry:<name>` to start with `/<folder>`, through the existing schedule edit. `<folder>` is the folder name of a hub skill on any machine whose `alias` is `<name>` (P5 named skills by frontmatter), and `<name>` itself when a hub skill has that folder name. A prompt whose `<name>` matches no machine's hub skill or alias is left as it is. While such a prompt is left and some machine has reported no hub, or while the coordinator refused a rewrite, each later pass tries again, so a machine that reports after the first pass still gets its skill mapped. Once every machine has reported a hub and every rewrite was taken, or after a day of passes (5760 at 15 s), the rewrite stops until the next start, and a schedule edited by a person in the meantime is rewritten then. The day bounds the tries because a machine with no hub, or a retired machine whose held record stays, reports `None` (MS4) as a machine that has not reported yet does, so neither can be told apart.

### Removal and migration

**MS16. Old data.** At startup the daemon deletes `<data_dir>/skills/` (the bundle store), `<data_dir>/skills-cache/`, `<data_dir>/factory-skill/`, and any session folder that still holds a `foundry/` folder from a session that has ended. The `Skill` family stays on the wire so older copies parse. `PutSkill` is refused with "skills come from each machine's hub". `RemoveSkill` keeps working, so held entries can be cleared; nothing reads them. The fetcher, its attention source, the missing-skill item, and the bundle routes in `api/carry.rs` and `sync/call.rs` go.

**MS17. Mixed versions.** During an update:

- An older host session can ask an updated peer for a bundle it no longer serves. It waits P5's 30 seconds and starts without it.
- A headless Vims session started before the update keeps its `plugin` marker and its old flag (MS8). A relay session started before the update that the relay launches again goes `stuck`; relay runs are off by default and few.
- An older acting coordinator refuses lessons for hub skills; MS10's retry covers the common case.

These last only while the fleet is part way through an update, and are accepted.

## Risks

- **Context.** Every session loads the name and description of every hub skill: about 156 on Tom's Mac, over 10k tokens, factory builds included. Tom's own interactive sessions pay this today. If it costs factory builds too much, a filter is a later spec.
- **Live skills on a host.** A `git pull` during a host session changes what it reads next (MS1). Pulling between runs avoids it.
- **A machine that has not pulled.** Sessions there run an older skill. The Skills page's `Mac only` and per-machine names show it. Foundry does not pull.
- **A broken hub entry on one machine** (a dangling symlink, a missing `SKILL.md`) is not a hub skill there and shows as missing from that machine on the page.
- **A repo skill shadows a hub skill.** `/foundry:<name>` could not collide; `/<name>` can. A repo that ships its own `factory-build` or `release` wins in its own sessions.
- **Bash can still write into the hub.** MS2's deny rules stop the Edit and Write tools only. The sandbox in [session-permissions.md](session-permissions.md) closes the rest.
- **Hub skills and secrets.** The Vims tar carries the hub to a third-party VM, and every host session can read every source folder. A person who keeps a secret in a skill folder exposes it to every session and every Vims run.
- **The drain race.** MS12's compare-then-rename leaves a few milliseconds in which a drain's rewrite and an append can collide. The loop writes only while lessons are held, so draining when the page shows none pending avoids it.
- **Uncommitted lessons.** Appended lessons sit uncommitted in the Mac's skills clone until Tom commits, and can block a `git pull --rebase` there. Other machines see a lesson only after that commit is pushed and pulled.

## Cut

| Issue | Files | Blocked by |
|-------|-------|------------|
| A. feat: every host session sees the machine's skills hub | `crates/foundryd/src/sessions/claude.rs`, `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/sessions/factory.rs`, `crates/foundryd/src/skills/hub.rs` (new), `crates/foundryd/src/skills/mod.rs`, `crates/foundryd/src/skills/deliver.rs`, `crates/foundryd/src/factory/held.rs`, `crates/foundry-proto/src/factory.rs`, `crates/foundryd/src/lessons.rs`, `crates/foundryd/src/coordinator.rs`, `crates/foundryd/src/coordinator/edit_rules.rs`, `crates/foundryd/src/api/lessons.rs`, `crates/foundryd/src/schedule.rs`, `crates/foundryd/src/sessions/hooks.rs` (only if the bypass gate needs the hook), `crates/foundry-fake-agent/src/main.rs`, `crates/foundryd/tests/claude_contract.rs`, `crates/foundryd/tests/fleet/skills.rs`, `docs/claude-code-contract.md`, `docs/adr/<next>-sessions-read-the-machine-skills-hub.md`, `web/src/slashSkills.ts`, `web/src/Composer.tsx`, `web/src/settingsNav.ts`, `web/src/SettingsPage.tsx`, `web/src/SettingsSkills.tsx` (the lesson filter and counts only), `web/src/generated/wire.ts` | none |
| B. feat: a Vims run gets the placing host's skills hub | `crates/foundryd/src/skills/hub.rs`, `crates/foundryd/src/skills/deliver.rs`, `crates/foundryd/src/factory/mod.rs`, `crates/foundryd/src/factory/vims/turns.rs`, `crates/foundryd/src/factory/vims/worker.rs`, `crates/foundryd/src/factory/vims/worker/turns.rs`, `crates/foundryd/src/factory/vims/worker/relay.rs`, `crates/foundryd/src/factory/vims/relay/scripts.rs`, `crates/foundryd/src/daemon.rs`, `crates/foundry-proto/src/factory.rs`, `web/src/generated/wire.ts`, `crates/foundryd/src/factory/vims/rules.rs` | A |
| C. feat: the machine with the lessons switch appends lessons to its skills source | `crates/foundryd/src/lessons.rs`, `crates/foundryd/src/main.rs`, `crates/foundryd/src/factory/held.rs`, `crates/foundry-proto/src/factory.rs`, `crates/foundryd/src/api/lessons.rs`, `crates/foundryd/src/coordinator/edit_rules.rs`, `crates/foundryd/src/daemon.rs`, `web/src/SettingsSkills.tsx`, `web/src/SettingsPage.tsx`, `web/src/settingsNav.ts`, `web/src/lessonsApi.ts`, `web/src/generated/wire.ts` | A |
| D. refactor: the skill library, bundles, peer fetch and Chrome write-back go | `crates/foundryd/src/skills/bundle.rs`, `crates/foundryd/src/skills/fetch.rs`, `crates/foundryd/src/skills/mod.rs`, `crates/foundryd/src/api/skills.rs`, `crates/foundryd/src/api/carry.rs`, `crates/foundryd/src/api/mod.rs`, `crates/foundryd/src/sync/call.rs`, `crates/foundryd/src/daemon.rs`, `crates/foundryd/src/attention.rs`, `crates/foundryd/src/coordinator/edit_rules.rs`, `crates/foundryd/src/web_limits.rs`, `crates/foundryd/src/web_types.rs`, `web/src/generated/limits.ts`, `web/src/generated/rest.ts`, `web/src/skillPicker.ts`, `web/src/skillHandles.ts`, `web/src/lessonWrite.ts`, `web/src/skillApi.ts`, `web/src/attention/attention.ts`, `docs/feature-map/settings-skills.md`, `docs/guide/settings.md` | A, B, C |

Issue A changes host sessions only. Until B merges, A leaves the Vims bundle path as it is: `deliver_now`, `tar_folder`, `vims_exec`, `LAUNCH_SCRIPT`, `relay_skills`, and `prepare_one`'s unlink of a bundle copy's `references/field-lessons.md`. MS9's "never deletes" applies to the source file a host session reads.

Every file that loses comments rewrites `crates/foundryd/tests/comment_baseline.txt`. A change that breaks a literal, match or pass-through in another file fixes it and names it, as the repo's build rules say. P5's and P6's tasks in [skills-plan.md](skills-plan.md) that are still open are closed when A is cut.

## Tests

- **Unit, the hub (A).** Hub skills from a folder holding a real skill folder, a symlinked one, a dangling symlink, a child without `SKILL.md`, `.system`, and `Bad_Name` with a `SKILL.md`: the first two are listed with their descriptions, `Bad_Name` is in `skipped`, the rest are neither. A missing hub path gives `None`; one that is a file gives `None`. An unchanged hub re-reads no `SKILL.md`. `skill` stays true through one check that misses `factory-build` and goes false on the second.
- **Unit, the stage (A).** The hub stage's `.claude/skills` links to the unresolved hub path and is rewritten when the hub path changes. For each row of MS1's table, the flag is passed or not as the table says, and the hub stage is marked trusted in the state file that session reads (the account's `.claude.json` with `CLAUDE_CONFIG_DIR`) and only when the flag is passed. Ending a session leaves the hub stage, the hub and every source folder in place.
- **Unit, permissions (A).** The settings hold `Read(//<path>/**)` and an `Edit(//<path>/**)` deny rule for the hub stage, the hub path, the resolved hub and each source folder; no rule or `additionalDirectories` entry for any parent; and P6's `additionalDirectories` entry and `Edit` allow for `<session folder>/lessons`, on the default-account row too. A session whose worktree is inside the skills repo has no deny rules for the source folders in that repo, and keeps them for the hub stage, the hub path, the resolved hub and source folders in other repos. Review, arbiter and Director settings have no lessons grant and no prompt.
- **Unit, lessons files (A).** A hub skill with `references/field-lessons.md` starts its session lessons file from that text; one without starts from the stub; a held lesson the text already holds is not added again; one it does not hold is added with P6's separators. After preparation the source file's bytes are unchanged. Files are written for every hub skill. `LESSONS_PROMPT` names `<session folder>/lessons/<name>.md` and no load path.
- **Unit, lesson rules (A).** `AddLesson` for a skill no setting holds is accepted when the name fits and refused when it does not. The old phrase "holds no skill with that name" sorts as `NotAdded::Again`. `GET /api/lessons` returns a lesson whose skill no setting holds.
- **Unit, composer and schedules (A).** Slash suggestions are the union of the machines' hub names and insert `/<name> `. A schedule prompt `/foundry:weekly-deps now` becomes `/weekly-deps now`; `/foundry:build go`, with a hub skill `factory-build` whose frontmatter says `build`, becomes `/factory-build go`; `/weekly-deps now` and `/Users/x` stay. A `/foundry:<name>` that matches no hub skill or alias stays.
- **Unit, local factory launch (A).** A factory build whose hub loses `factory-build` between placement and launch goes `stuck` with its reason and does not launch.
- **Unit, the tar (B).** It holds `.claude/skills/<name>/` for each hub skill and the session's lessons files, and real `tar -x` extracts every entry. It leaves out `.git`, `node_modules` and `references/field-lessons.md`; a skill over 10 MiB, logged by name; the largest others first past 25 MB; a symlink that resolves outside every hub skill's source folder, and a symlink cycle, logged. It always holds `factory-build`. A symlink into another hub skill's source folder is followed; one into a sibling folder outside every source folder is not. A skill left out has no lessons files in the tar. The 25 MB cap is checked on the finished tar.
- **Unit, Vims launch (B).** `Step::Skills` is in every Vims factory session's attempts, whatever the shared library holds. A failed delivery, a host with no hub, a hub that loses `factory-build` between placement and delivery, and a tar without `factory-build`, leave turn 1 and the relay unlaunched and the run `stuck` with its reason; a restart after the failure does not launch turn 1. The exec exits 0 for a folder holding only `foundry/`. `LAUNCH_SCRIPT` and the relay script mark the skills folder trusted before launch. A machine that takes a run over before turn 1 reuses a published delivery and otherwise makes the run stuck as MS8 says. `LAUNCH_SCRIPT` turn 1 with `skills/.claude` passes `--add-dir "$dir/skills"` and writes `hub`; turn 2 follows `turn-1/hub`; a session with `turn-1/plugin` keeps `--plugin-dir`. `relay_skills` passes `--add-dir` and never `--plugin-dir`.
- **Unit, appending (C).** A lesson the file does not hold is appended, then removed. One it already holds is removed without appending. A missing `references/` is made with the stub. A file changed between read and rename is redone; one that keeps changing leaves the lesson held. A failed write sends no removal. An appended lesson whose removal fails is not appended again on the next pass, and its removal is sent again. A source folder outside a git work tree, and a symlinked `references/`, leave the lesson held. A held lesson for `build` matches hub skill `factory-build` through its `alias`, reported by another machine. Every pass removes `exported: true` lessons without appending, including one that arrives after the first pass.
- **Unit, the page (C).** Each of the three lessons band sentences, the `Mac only` and `Mac, VPS` rows, the no-hub line, the skipped line, and the nav entry's three forms.
- **Unit, removal (D).** `PutSkill` is refused with its text; `RemoveSkill` still removes. Startup deletes the bundle store, `skills-cache/`, `factory-skill/` and an ended session's leftover `foundry/` folder.
- **Fleet (A, C).** `crates/foundryd/tests/fleet/skills.rs` becomes: a session on machine B harvests a lesson for a hub skill no setting holds, and it is held on every copy (A); with the switch on machine A, it is appended to A's source folder and then gone from every copy (C).
- **Contract (A), `#[ignore]`, `FOUNDRY_CONTRACT=1`.** On a real Claude Code, with a hub of about 160 skills whose entries are symlinks to folders elsewhere:
  - for each row of MS1's table, started with that row's real flags: in the first three rows each skill is listed once, `/x` loads, a prompt describing one skill's job picks it, and no trust prompt shows; in the last row no hub skill is listed;
  - a scheduled session reads `x`'s `references/` file with no permission prompt;
  - an Edit of `x`'s `references/field-lessons.md` and a Write of a new file in `x`, each through the hub stage path and the resolved path, are refused in a factory session, which runs with `--dangerously-skip-permissions` (the bypass gate, MS2);
  - a scheduled session told to record a lesson for `x` appends `<session folder>/lessons/x.md` with no permission prompt and leaves the source unchanged;
  - the two Vims shapes, headless `claude -p` and the relay's interactive start, each with `--add-dir` of a fresh unpack root and a fresh home, load `/factory-build` with no trust prompt.

  The run records the Claude Code version and which `Read` paths (as found or resolved) MS2 needed in `docs/claude-code-contract.md`. Issue A pastes the result. The bypass-gate rows cannot be owed; the other rows may be, with `Refs`. Issue B runs the Vims rows.
