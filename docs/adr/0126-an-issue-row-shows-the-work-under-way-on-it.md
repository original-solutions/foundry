# 126. An issue or pull request row in the palette shows the work under way on it

Status: accepted, 2026-12-19

## Context

The jump palette lists the Flow board's cards under `Issues and pull requests` and GitHub's answers under `On GitHub`. A card's row read only its project, column and pull request, and its preview said only what Enter does, so finding an issue did not say whether anyone was on it, in what state, or where. A GitHub answer was dropped only when a card the typed words had found already showed its number, so an item the board works on could still be listed as a bare GitHub row whenever the words matched GitHub's title and not the card's, and a hand-made workspace whose branch names an issue (`t3/<n>`) was not found by that number at all, though the board links it to the issue.

## Decision

A card's issue is the board's own `issueOf`, so a hand-made workspace's card is found by the issue its branch names. A card whose lead terminal, the one the board leads the card with, is open in one of its workspaces carries that terminal's fleet row: the row shows its state glyph in place of `#`, its state at the right (first on the line under the name below 768 px), and `<workspace> / <name>` after the card's column; its machine sits in the machine column. The preview lists `Under way`: each of the card's workspaces with a terminal open, by name (and machine on a fleet of more than one), over its terminals with glyph, name and state, or `No terminal works on it now.` A GitHub answer whose project and number a Flow card holds is listed as that card instead, once, beside the cards the words found; while a filter hides that card the answer stays a GitHub row. An open or draft GitHub row, when the board was read and holds no card for it, says in its preview `Nothing on the Flow board works on it yet.` Nothing about the work is predicted: the rows and states are the fleet's own and the link is the board's.

## Amended 2026-12-19: a card under its terminals

When terminals of a card's work are listed too, the card no longer leads with that terminal's glyph, state and path: it sits under them as an indented `Flow card` option (ADR 0128), since the row above it already shows them.

## Code

- `web/src/jump.ts`: `Doing`, `destinations`, `foundRows`, `search`
- `web/src/JumpRow.tsx`: `RowBody`, `RowIcon`
- `web/src/Peek.tsx`: `Peek`
- `web/src/flow/place.ts`: `issueOf`
