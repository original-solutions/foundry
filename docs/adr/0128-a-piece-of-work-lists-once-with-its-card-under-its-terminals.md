# 128. A piece of work lists once, with its card under its terminals

Status: accepted, 2026-12-19

## Context

Once something is typed, the jump palette lists a Flow card under `Issues and pull requests` and a piece of work's terminals under `Needs you`, `Working`, `Idle` or `Unreachable` (ADR 0118). A factory run's terminals read as their issue (ADR 0119) and a card shows the state of the terminal that leads its work (ADR 0126), so typing an issue's number, or words of its title, listed the same title and the same state twice: the card first, then the same work again as the run's session with its shell and gate. The person read two rows to learn one thing, and Enter on the first row opened the Flow board rather than the session the number named.

## Decision

`nest` runs on the listed rows after the `Show` part is applied. A card whose work (the factory run of its workspaces, else its workspace) has a terminal in the list is not listed on its own: it moves to just after that work's last terminal and takes the heading of the work's first terminal (its standing, or `Other matches`), and the piece of work sits where the first of the two stood, so a number still lists its work first. The card is then an indented option like the work's other terminals: its row reads `Flow card` with its project, column and pull request, shows `#` and no state or machine of its own (the first row shows both), and its accessible name starts with its `#<n> <title>`. Enter, Tab and the preview on it are the card's own, as before. A card with no terminal in the list, and every card under `Issues`, stays a full row under `Issues and pull requests` as ADR 0126 says. Heads count pieces of work, so the card adds nothing to them. Nothing is hidden: the card is one more option in the same list.

## Code

- `web/src/jump.ts`: `nest`, `joined`, `under`, `FLOW_CARD`, `Destination`
- `web/src/jumpBrief.ts`: `section`
- `web/src/JumpRow.tsx`: `RowBody`
- `web/src/JumpPalette.tsx`: `Panel`
