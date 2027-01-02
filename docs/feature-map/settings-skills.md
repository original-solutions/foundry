# Settings: Skills

A user sees at `/settings/skills` every skill in each machine's skills hub (`.claude/skills` in the home of the user `foundryd` runs as), copies a skill's slash command, finds a skill by its name or what it does, and handles the lessons sessions note about a skill. The page adds and removes nothing: a skill enters or leaves by changing a machine's hub.

Source: web/src/SettingsSkills.tsx, web/src/SkillFinder.tsx, web/src/findSkills.ts, web/src/lessonsApi.ts, web/src/settingsNav.ts, crates/foundryd/src/skills/hub.rs

## Sub-features

- **No hub**: each machine with no skills hub is named under the list as `<machine> has no skills hub.`; with no hub anywhere the page shows only its intro and that line.
- **Library**: list `Library` has one row per skill name, however many machines hold it: its name, the machines that hold it (`fm-machine only` for one, `Mac, VPS` for more), the first line of its description, and its command `/<name>`.
- **Find a skill**: searchbox `Find a skill`, beside the page's heading on a wide page and above `Library` on a narrow one, stays in view while the page scrolls. It keeps the rows whose name or description holds every typed word (any case), marks the words, shows each kept row's whole description, and status `Skills shown` reads `1 of 2 skills` (`2 skills` while empty); none kept reads `No skill matches "<words>".`; Esc or button `Clear the find` empties it.
- **Copy command**: icon button `Copy /<name>`, inside the command's chip, copies the command and shows a tick and `Copied` for two seconds, or selects it and says `Selected: press Ctrl+C or ⌘C to copy it.`
- **Skipped**: list `Skipped` names each hub folder whose name is not a skill name: `fm-machine skips Bad_Name: a skill name is lowercase letters, digits and hyphens.`
- **Lessons band**: region `Lessons` reads `2 new lessons in 2 skills.` followed by the writer line: `<machine> writes them to its skills folders.`, `No machine writes lessons yet. To have them written to your skills automatically, run this once on the machine that holds your skills source:`, `Mac and VPS both write lessons. Turn it off on one.` or `Mac, VPS and Pi all write lessons. Leave it on for one.` Only when no machine writes, the command `foundryd lessons write-here on` shows under that line in its own box with a `Copy` button, then `From then on, that machine adds each new lesson to the skill's references/field-lessons.md by itself. It never commits.`
- **Lesson chips**: a skill row with lessons shows `3 new` on a wide page and `3 new lessons` on a narrow one, where a row with none reads `No new lessons` once the lessons are read. The row with the most new lessons comes first, and rows with equally many sort by name. A lesson whose skill no hub holds still gets a row with no machines.
- **Lessons list**: button `Lessons` (accessible name `Show lessons for <name>`, then `Hide lessons` and `Hide lessons for <name>`) opens list `New lessons`, each lesson with its project and date; `Show all` / `Show less` expands one longer than three lines.
- **Discard lesson**: button `Discard` asks first; `Discard lesson` confirms, `Cancel` backs out.
- **Locked by an older coordinator**: below `LESSONS_SINCE`, `Discard` is disabled with `A lesson can be edited …`.
- **Nav summary**: the `Skills` entry in the settings list reads `None` when no machine has a hub, or `<n> skills`. New lessons show as a badge, `<m> new`, and the link's accessible name says `<m> new lessons`.

## How to get to it (user POV)

- URL `/settings/skills`.
- Link `Settings` in the top bar (role `banner`), then `Skills` in the settings list (group `Intelligence`). On a narrow screen, use the back link `‹ Settings` above the page (button `All settings`), then `Skills` in dialog `All settings`.
- Button `Jump to`, then the settings row for Skills if listed.

## Driving it

Preconditions:

- The app from the README's `Run the app`, desktop width. The launch's `HOME` is `$RUN/home`, which has no `.claude/skills`, so `fm-machine` starts with no hub.
- A skill enters by writing a folder into `$RUN/home/.claude/skills`; the machine reports its hub within a few seconds (wait about 8 seconds, then reload).

- **No hub.** Open `/settings/skills`. The settings list entry `Skills` reads `None`, heading `Skills` shows, the page reads `fm-machine has no skills hub.`, and there is no `Add skills`, `Import` or `Remove` button.
- **Library.** Seed two skills and one bad name:
  `H=$RUN/home/.claude/skills; mkdir -p $H/fm-settings-skills-library $H/fm-settings-skills-deps $H/Bad_Name`, then write `$H/fm-settings-skills-library/SKILL.md` with frontmatter `name: fm-settings-skills-library` and `description: Lists the library for the feature map.`, `$H/fm-settings-skills-deps/SKILL.md` with `name: deps` and `description: Updates the dependencies.`, and `$H/Bad_Name/SKILL.md` with any frontmatter. Wait, then reload. The nav entry reads `2 skills`. List `Library` has rows `fm-settings-skills-deps` then `fm-settings-skills-library`, each with `fm-machine only`, its description and its command (`/fm-settings-skills-deps`, named by the folder, not the frontmatter `deps`).
- **Skipped.** Below the list: `fm-machine skips Bad_Name: a skill name is lowercase letters, digits and hyphens.`
- **Find a skill.** Status `Skills shown` reads `2 skills`. Type `dependencies` into searchbox `Find a skill`: only `fm-settings-skills-deps` stays, `dependencies` is marked, and the status reads `1 of 2 skills`. Type `nothing-here`: `No skill matches "nothing-here".` shows. Press Esc: the field empties and the status reads `2 skills`.
- **Copy command.** Click button `Copy /fm-settings-skills-library` (with clipboard permission granted). It shows `Copied` (accessible name `Copied /fm-settings-skills-library`), the clipboard holds `/fm-settings-skills-library`, and 2.5 seconds later the button is the bare icon named `Copy /fm-settings-skills-library` again.
- **Narrow page.** Resize to 390 wide. Heading `Library` shows beside the search field, each row reads `No new lessons` and `fm-machine only`, and the page does not scroll sideways. Resize back to desktop width.
- **A skill leaves the hub.** `rm -r $H/fm-settings-skills-deps`, wait, reload. The nav entry reads `1 skill` and only `fm-settings-skills-library` is listed.
- **Cleanup.** `rm -r $RUN/home/.claude/skills`, or `stop.sh`, which deletes the run.

## Gotchas

- Skills come only from each machine's hub. There is no upload: `POST /api/skills` and `POST /api/skills/bundle` answer 404. `POST /api/skills/<id>/remove` stays, to clear an old held entry no page shows.
- A skill's command and identity are its folder name. A frontmatter `name` that differs is ignored for the row, though a lesson that names it lands on the folder's row.
- At start the daemon deletes what older builds wrote, by name and shape: in `<data_dir>/skills/` the `<digest>.tar` and `<digest>.<id>.part` files and each `tmp/<session>.<uuid>/` folder; in `<data_dir>/skills-cache/` each `.tmp-<uuid>/` folder and each `<digest>/` folder that holds `foundry/.claude-plugin/plugin.json`; in `<data_dir>/factory-skill/` the `.claude/skills/factory-build` link. Then it removes each of those folders once it is empty. Anything else in them stays (verified: stopped the daemon, planted those entries under `$DATA` beside `skills/backup.tar`, `skills/tmp/mine/notes.md` and a digest-named `skills-cache/<digest>/notes.md`, restarted it; the old entries and `factory-skill/` were gone, the three planted files stayed). An ended session that still has a `sessions/<id>/skills` folder is taken up at the restart: its lessons are harvested, then the folder, the old `foundry/` plugin with it, is removed.
- Unreachable here: Lessons band, chips, lessons list, Discard, the writer lines and the lock. Lessons come from a real session that writes its lessons file at the end of a turn, and the fake agent writes none (prerequisite: a real Claude session); `foundryd lessons write-here on` changes only the band: its writer line, and the command box and the sentence under it, which go once a machine writes. The lessons that machine then writes leave the page: first their chips and lists, and the band itself once none is left. Rows naming two machines need a second machine. `Selected: press Ctrl+C …` shows only where the browser refuses the clipboard.
- A skill row's `Copy` button has the accessible name `Copy /<name>` (becomes `Copied /<name>`), not `Copy`. The band's is `Copy foundryd lessons write-here on`.
- `Discard` asks first through two buttons in the lesson, not a dialog.
- Lessons act at once; the page does not use the bottom save bar.
