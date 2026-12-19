# 125. The palette folds alike actions into one row until you type

Status: accepted, 2026-12-19

## Context

With nothing typed, the jump palette's `Actions` part listed 55 rows on the seeded fleet, and on a real fleet about 80: one `Filter Flow: <name>` per project and machine, one `Settings: <page>` per Settings page and one `New shell in <workspace>` per workspace, each family a block of rows that read alike, so the handful of real actions (`New task`, `Next that needs you`, the theme, the keys) was a short stretch in a long scroll. Under `All` the short list (ADR 0121) hid the New shell rows behind a `Show all 28` row that, once opened, put all 28 back.

## Decision

With nothing typed, outside the open-beside list, each family of two or more alike rows is one option in the place of its first member: `Filter Flow: …`, `Settings: …` and `New shell in …`, with what it holds named on the line under it, how many at the right, and `On · <name>` when a Flow filter it holds is on. Its option is named `<title>, pick one of <n>`. Enter or a click lists its members in place, behind a back button named like the actions list's, with what was typed kept aside; typing narrows them by the same search as the whole list, Enter opens one as before, and Escape, Shift+Tab or Backspace in an empty box goes back to the row. The wide preview of the row lists every member. Typing in the main box lists every member as its own row, as before, so nothing is found only through a family. A command joins a family by its `family`; every `New shell in …` row is one family.

## Code

- `web/src/jumpFamily.ts`: `fold`, `familyOf`, `kinOf`, `memberName`
- `web/src/jump.ts`: `Command`, `Destination`
- `web/src/commands.tsx`: `useCommands`
- `web/src/JumpPalette.tsx`: `Panel`
- `web/src/JumpRow.tsx`: `RowBody`, `RowIcon`
- `web/src/Peek.tsx`: `Peek`
