# 121. The palette opens on a short list

Status: accepted, 2026-12-18

## Context

With nothing typed the jump palette listed everything: on a real fleet about 45 live terminals, 30 ended sessions, 26 actions and 40 `New shell in …` rows, some 140 options. The `Show` row (ADR 0120) lists one part at a time, but `All` stayed a long scroll in which the parts after the live sessions were rarely reached, and the person opening the palette to glance at the fleet read a wall of rows.

## Decision

With nothing typed, under `All`, the palette lists every piece of work under `Needs you`, at most three pieces of work under each other heading (`Working`, `Idle`, `Unreachable`, `Ended sessions`, `Do`), and the `New shell in …` rows as one folded row (ADR 0125; it was `Show all <n>` until alike actions were folded, which put every row back once opened). A heading that leaves pieces out ends with an option `Show <n> more` (`Show all <n>` when it shows none), named `Show <n> more under <heading>`, that names what it leaves out on its own line; Enter or a click lists that heading whole until the palette closes, and the selection lands on the first row it adds. A heading never leaves out a single piece, since its row would take the same room. Each heading's count is of the whole list. Typing lists everything that matches, as before, and picking a part in `Show` lists that part whole but for its folded alike actions (ADR 0125), so every row stays found by typing.

## Code

- `web/src/jumpBrief.ts`: `brief`, `tally`, `section`
- `web/src/jump.ts`: `Destination`
- `web/src/JumpPalette.tsx`: `Panel`
- `web/src/jumpFamily.ts`: `fold`
