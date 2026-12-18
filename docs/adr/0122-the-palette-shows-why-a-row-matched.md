# 122. The palette shows why a row matched

Status: accepted, 2026-12-18

## Context

The jump palette matches typed words against more than a row shows: a terminal's project, branch, machine, pull request number and full state label. Typing a project name such as `billing` listed a dozen sessions with no `billing` anywhere on screen, and a machine name listed every terminal on it, so the person could not tell a right match from noise. A factory terminal's full label also carries a note that the factory archives its workspace when the run moves on, so `archive`, `session`, `shell` or `run` listed every factory terminal at rest.

## Decision

Once something is typed, each typed word is marked wherever the row shows it, the machine column included; the `New task “…”` row, which is the query itself, is not marked. A terminal, `New shell in …`, `Archive …` or ended-session row carries its facets (`project`, `branch`, `machine`, `state`, `issue`, `PR`), and when a typed word is not in what the row shows, the first facet that holds it shows as a small tag under the row's name, such as `project billing-api`. The machine tag shows only where the machine column is hidden, below the `sm` width. An indented option leaves out a tag its first row already shows. A long state starts at the word that matched. A factory row is matched by its own state and its run's stage but not by the note on who archives its workspace (`Row.stated`). Which rows match, and their order, stay as before.

## Amended 2026-12-19: their order

The order no longer stays as before. A row whose tag is its only way in, any tag but the machine, now goes under `Other matches` after the rows that show the words (ADR 0123).

## Code

- `web/src/jumpMatch.ts`: `typed`, `marks`, `because`, `clip`
- `web/src/jump.ts`: `Facet`, `destinations`, `leadOf`
- `web/src/JumpRow.tsx`: `RowBody`, `Marked`, `foundBy`
- `web/src/fleet.ts`: `Row.stated`, `rows`
- `web/src/JumpPalette.tsx`: `Panel`
