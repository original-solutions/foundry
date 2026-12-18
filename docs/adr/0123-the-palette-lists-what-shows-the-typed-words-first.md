# 123. The palette lists what shows the typed words first

Status: accepted, 2026-12-19

## Context

Once something is typed, the jump palette matches a terminal, `New shell in …` or `Archive …` row by its project, branch, pull request and whole state as well as by what it shows (ADR 0122), and kept every match in the list's own order. Typing a workspace's name, such as `docs`, put a session found only by its project `docs-site` above the session named `docs`, because the first needed the person and the second was working. The person typed what they read; a row that reads it is the one they meant far more often than a row that only carries it in its project or branch. A machine's name is shown, in the machine column, so it does not count as hidden.

## Decision

`search` sinks a terminal, `New shell in …` or `Archive …` row found only through a facet it does not show (`hides`: any facet but the machine) below every other row the query finds, under one heading `Other matches` with how many pieces of work it holds, in the list's order, before settings found the same way (ADR 0063's "More settings") and the GitHub results. A row sinks only when some row of its own kind shows every typed word, so a project's name, which no session shows but its Flow cards do, still lists its sessions under `Needs you`, `Working`, `Idle` and `Unreachable`. A terminal whose piece of work has another terminal that shows the words stays with it (ADR 0118). Which rows match stays as before; views and actions still come first.

## Code

- `web/src/jump.ts`: `search`, `sunk`, `Destination`
- `web/src/jumpMatch.ts`: `hides`, `because`
- `web/src/jumpBrief.ts`: `section`, `OTHER_MATCHES`
- `web/src/JumpPalette.tsx`: `headTone`, `Panel`
