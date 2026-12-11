# 93. New terminals start on any online machine, and an empty card names its ended session

Status: accepted, 2026-12-01

## Context

A card's workspace could get a new session or shell only on the machine serving the page, though the daemon already carries those starts to the machine that owns the workspace. A card whose session's terminal had closed said "No terminals", which read the same as a workspace nothing had run in. The guide says what the card and its menu offer (`docs/guide/board.md`, Terminals and Right-click).

## Decision

- A workspace is offered a new session or shell when it is on the machine serving the page or on a machine the daemon reports online. One whose machine is offline or not known gets neither, since the start would not reach it.
- A right-click on a card opens its workspace's menu. A right-click on a terminal row opens that terminal's menu instead, and only that one. The same holds for a press and hold on a touch screen: the row's menu claims the press, and the card's menu does not open for a press its row claimed.
- The card's menu and a terminal's menu build their workspace entries with one function, so they offer the same ones. While a workspace is archiving, its card's menu leaves out the new terminals and Archive, as the card's buttons already do.
- A card with no open terminal names its newest session whose terminal closed, with the state it ended in. Newest is by the session record's version, never by a clock.

## Code

- `web/src/TerminalMenu.tsx`: `startsIn`
- `web/src/TerminalMenu.tsx`: `workspaceActs`
- `web/src/TerminalMenu.tsx`: `WorkspaceMenu`
- `web/src/TerminalMenu.tsx`: `claimed`
- `web/src/fleet.ts`: `endedOf`
- `web/src/WorkspaceCard.tsx`: `EndedRow`
