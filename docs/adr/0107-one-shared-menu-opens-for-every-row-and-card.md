# 107. One shared menu opens for every row and card

Status: accepted, 2026-12-10

## Context

Every terminal row and every workspace card had its own Radix `ContextMenu`. With 100 workspaces and 200 terminals, the Board and the docked session list mounted over 400 menu roots, and switching views mounted them all again. Radix `ContextMenu` has no `open` prop, so one menu cannot be opened for whichever row was clicked. Measured on the same machine, the shared menu cut `s1_web_view_switch` from about 53 ms to about 41 ms at p50.

## Decision

`TerminalActions` holds one `DropdownMenu` for all row and card menus. It anchors the menu to a zero-size span at the pointer and keeps only the terminal or workspace id it opened for. Each render looks that id up in the current fleet, and the menu closes once the id is gone. `useMenuTrigger` gives a row or card its right-click and its 700 ms touch long-press, cancelled by pointer up, move or cancel. `TerminalMenu` and `WorkspaceMenu` build on it. A row claims the event only when its terminal is in the fleet, so the card menu under it opens otherwise. Escape returns focus to the element that opened the menu. A new right-click menu goes through `useMenuTrigger` and the shared menu, not a `ContextMenu` of its own. A menu opened from a button, like `TerminalMenuButton`, stays a plain `DropdownMenu` with its own trigger.

## Code

- `web/src/TerminalMenu.tsx`: `TerminalActions`
- `web/src/TerminalMenu.tsx`: `useMenuTrigger`
- `web/src/TerminalMenu.tsx`: `TerminalMenu`
- `web/src/TerminalMenu.tsx`: `WorkspaceMenu`
- `web/src/TerminalMenu.tsx`: `TerminalMenuButton`
