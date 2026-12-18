# 131. Tab in the palette lists what is under the picked row, and only there

Status: accepted, 2026-12-19

## Context

Rounds of the jump palette gave `Tab` a list on more and more kinds of row: a terminal's menu, an ended session's `Resume` and its workspace's menu, a Flow card's and a GitHub row's items, `New task in <project>`. The other kinds had none, yet the foot read `⇥ actions` whatever was picked, and `Tab` on such a row was left to the browser, which moved the focus out of the search box to the dialog's close button. The next letters typed went nowhere and the next `Enter` closed the palette. A `New shell in <workspace>` row named a workspace but offered nothing of it, and a folded row (ADR 0125) answered `Enter` but not `Tab`.

## Decision

- `Tab` on a `New shell in <workspace>` row lists that workspace's menu, the board's own `workspaceActs`, and the wide preview lists the same under `Tab lists`, as it does for an ended session.
- `Tab` on a folded row lists its members, as `Enter` does.
- `Tab` on any other row without a list (views, actions, settings, `Show <n> more`, and `Archive <workspace>…`, whose `Enter` asks first and which offers nothing more) does nothing, and the cursor stays in the search box. `Shift+Tab` is left to the browser.
- The foot shows `⇥ actions` only while the picked row has a list.

## Code

- `web/src/jumpActs.ts`: `rowActs`, `actsName`
- `web/src/JumpPalette.tsx`: `Panel`
- `web/src/Peek.tsx`: `Peek`
- `web/src/KeySheet.tsx`: `keyGroups`
