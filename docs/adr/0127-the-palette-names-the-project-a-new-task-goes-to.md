# 127. The palette's New task row names the project the task goes to

Status: accepted, 2026-12-19

## Context

The jump palette's last row, `New task “<words>”`, opened the task box with the typed words and nothing else, so the box was always set to the first project. On a fleet of several projects a task typed while looking at a storefront terminal, or typed as `storefront add a dark mode toggle`, opened set to `docs-site`, and only a look at the box's project buttons caught it. The row was also the last of the list, so a task whose words matched a few sessions was several arrow presses away.

## Decision

With two or more projects, the row names the project the box opens set to, `New task “<words>” in <project>`, chosen in this order: a project's name typed as the first word (case aside, with or without a colon), which then leaves the task; the project of the terminal open behind the palette; the project `Filter Flow` shows only; the first project. The row passes that project to the box, which stays where the project can still be changed. The wide preview names the project and why it was chosen. `Tab`, or the row's actions button, lists `New task in <project>` for every project, the row's own first, each opening the box set to that one. `⌘ Enter` (`Ctrl Enter` elsewhere) in the palette makes the typed words a task from whichever row is picked, and with nothing typed opens the box empty in that project; it does nothing where Enter offers no task (a lone number that matches nothing) or while `Tab` lists a row's actions or what a folded row holds. A fleet with one project reads and works as before.

## Code

- `web/src/jumpTask.ts`: `newTask`, `taskActs`, `chosenText`
- `web/src/jumpActs.ts`: `rowActs`
- `web/src/JumpPalette.tsx`: `Panel`
- `web/src/JumpRow.tsx`: `Lead`
- `web/src/Peek.tsx`: `Peek`
- `web/src/jump.ts`: `Destination`
- `web/src/App.tsx`: `Layout`
