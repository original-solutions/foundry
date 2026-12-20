# Settings: Skills

A user keeps a library of skills for the whole fleet at `/settings/skills`: adds skill folders from this browser, copies each skill's slash command, removes skills, and handles the lessons sessions note about a skill.

Source: web/src/SettingsSkills.tsx, web/src/skillPicker.ts, web/src/skillApi.ts, web/src/skillHandles.ts, web/src/lessonsApi.ts, web/src/lessonWrite.ts, web/src/settingsNav.ts

## Sub-features

- **Empty library**: with no skills the page reads `No skills yet. Choose Add skills to add one.`
- **Add skills**: button `Add skills` opens the browser's folder picker for one skill folder or a library folder.
- **Picker unsupported**: where the browser has no folder picker, `Add skills` is disabled and the note `Adding skills needs Chrome or Edge, with Foundry open at localhost or over HTTPS.` shows.
- **No SKILL.md**: a pick with no `SKILL.md` anywhere shows `That folder has no SKILL.md, and no folder in it has one.`
- **Review**: list `Review` has one row per skill folder with its name, size and state `new`, `replaces` or `refused` (with reason and its five largest files), and `Name checked on import` when the name could not be read.
- **Import**: button `Import` sends the non-refused rows one at a time as `1 of 2`, each row ends `imported as <name>`; button `Cancel` or `Done` closes the review.
- **Library**: list `Library` has a row per skill with its name, first description line, size and command `/foundry:<name>`.
- **Find a skill**: searchbox `Find a skill` above `Library` keeps the rows whose name or description holds every typed word (any case), marks the words, shows each kept row's whole description, and status `Skills shown` reads `2 of 21 skills` (`21 skills` while empty); none kept reads `No skill matches "<words>".`; Esc or button `Clear the find` empties it.
- **Copy command**: button `Copy /foundry:<name>` copies the command, or selects it and says `Selected: press Ctrl+C or ⌘C to copy it.`
- **Remove**: button `Remove <name>` asks first; `Remove skill` confirms, `Cancel` backs out.
- **Duplicate name**: a skill is marked `Duplicate name` when a newer one has the same name.
- **Lessons band**: region `Lessons to write` reads `2 new lessons in 2 skills. Write them to your skill folders, then run apply-field-lesson there and upload again.`, with `Write all` when more than one skill has new lessons.
- **Lesson chips**: a skill row shows `1 new lesson` and `1 written, waiting for upload`; rows with new lessons sort first.
- **Lessons list**: button `Show lessons for <name>` opens list `New lessons` and list `Written to folder`, each lesson with its project and date; `Show all` / `Show less` expands a long one.
- **Discard lesson**: button `Discard` asks first; `Discard lesson` confirms, `Cancel` backs out.
- **Write lessons**: button `Write 1 lesson to folder` (or `Download 1 lesson` where the browser cannot write to folders) adds the lessons to `references/field-lessons.md` in the skill's folder and moves them to `Written to folder`.
- **Locked by an older coordinator**: when the acting coordinator speaks a protocol older than `SKILLS_SINCE`, `Add skills`, `Import` and each `Remove` are disabled with `A skill can be edited once the acting coordinator speaks protocol <n>`; below `LESSONS_SINCE`, `Write all`, `Discard` and the write buttons are disabled with `A lesson can be edited …`.
- **Nav summary**: the `Skills` entry in the settings list reads `None`, `<n> skills`, or `<n> skills · <m> new lessons`.

## How to get to it (user POV)

- URL `/settings/skills`.
- Link `Settings` in the top bar (role `banner`), then `Skills` in the settings list (fleet group). On a narrow screen the categories are a row above the page.
- Button `Jump to`, then the settings row for Skills if listed.

## Driving it

Preconditions:

- The app from the README's `Run the app`, desktop width, with no skills in the library and no `fm-settings-skills-*` skill.
- The stack has no git skill source: skills only enter through the browser's native folder picker or `POST /api/skills`. The native picker cannot be driven, so steps marked "needs a skill" seed one by upload (see Gotchas).

- **Nav summary.** Open `/settings/skills`. The settings list entry `Skills` reads `None`.
- **Empty library.** (Before seeding.) Heading `Skills` shows, button `Add skills` is enabled in Chromium, and `No skills yet. Choose Add skills to add one.` shows.
- **Library.** (Needs a skill.) Seed `fm-settings-skills-library` with the command in Gotchas (HTTP 201). Reload. Row `fm-settings-skills-library` in list `Library` shows its description, a size (the seed's file size, e.g. `323 B`), and `/foundry:fm-settings-skills-library`. The nav entry reads `1 skill`.
- **Find a skill.** (Needs a skill.) Status `Skills shown` reads `1 skill`. Type `library` into searchbox `Find a skill`: the row stays, `library` is marked in its name, and the status reads `1 of 1 skill`. Type `nothing-here`: list `Library` is empty and `No skill matches "nothing-here".` shows. Press Esc: the field empties and the row is back.
- **Copy command.** Click button `Copy /foundry:fm-settings-skills-library`. The button reads `Copied` (accessible name `Copied /foundry:fm-settings-skills-library`). It was still `Copied` several seconds later, so do not wait for it to revert.
- **Remove cancel.** Click button `Remove fm-settings-skills-library`, then `Cancel`. The row remains and the `Remove` button is back.
- **Remove.** Click button `Remove fm-settings-skills-library`, then `Remove skill`. The row leaves list `Library` and `No skills yet...` shows. The nav entry reads `None`.
- **Persistence.** After the seed (before Remove), reload: the row is still in `Library`. After Remove, reload: it stays gone.
- **Cleanup.** Remove `fm-settings-skills-library` with its `Remove` then `Remove skill`, if it is still there. The library is empty and the nav entry reads `None`.

## Gotchas

- Skills are not read from a git source or repo; the library is filled only by `Add skills` (folder picker, Chrome or Edge, at `localhost` or HTTPS) or by uploading a tar to `POST /api/skills`.
- Unreachable here: Add skills, Review, Import, No SKILL.md, Picker unsupported. `Add skills` calls the native `showDirectoryPicker`; `playwright-cli` has `upload` (file inputs only) and no handler for the directory picker, so nothing can answer it. Prerequisite: a person at a real Chrome or Edge picking a folder. With the picker replaced by a script returning a folder, the page showed: row `new` with `1 file · 94 B`, `Import` giving `imported as <name>`, then `Done`; a second pick of the same name read `replaces`; an empty folder showed `That folder has no SKILL.md, and no folder in it has one.`. That is not the user path, so none of it is in Driving.
- Seed for the steps that need a skill: a tar with `SKILL.md` at its root whose frontmatter has `name: fm-settings-skills-library` and a one-line `description:` (a wrapped description is joined into one line in the row), posted with `curl -X POST -H 'content-type: application/x-tar' --data-binary @skill.tar $UI/api/skills` (or the API port). Verified: HTTP 201 and body `{"id":...,"name":"fm-settings-skills-library","replaced":false}`; the skill shows in `Library` at once. `GET /api/skills` is 405, so check the library on the page. A browser-added skill also remembers its folder in this browser; a seeded one does not, so Write falls back to asking for a folder.
- Unreachable: Duplicate name, lessons band, chips, lessons list, Discard and Write. Lessons come from a real session that writes its lessons file at the end of a turn, and the fake agent writes none (prerequisite: a real Claude session); `Duplicate name` needs a newer upload of one name from another machine. A lesson whose skill is not in the library still counts in `Lessons to write` and the nav summary and is written by `Write all`, but has no `Library` row.
- The skill's slash command is `/foundry:<name>`. Names are lowercase letters (with digits and hyphens as the frontmatter rule allows); a name with other characters is refused on upload.
- Review and import progress live in memory and survive leaving the page, but not a reload.
- The `Copy` button's accessible name is `Copy /foundry:<name>` (becomes `Copied /foundry:<name>`), not `Copy`.
- `Remove` asks first through two buttons in the row, not a dialog.
- Settings changes elsewhere on this page do not use the bottom save bar; skills and lessons act at once.
