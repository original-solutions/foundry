# 26. A coordinator move waits until the list shows the new order

Status: accepted, 2026-12-01

## Context

The coordinator list reorders only when the new settings arrive. A second move computed from the old order would undo the first.

## Decision

After a move is accepted, `CoordinatorOrder` holds further moves until the shown order differs from the order at acceptance. It then forgets that order, so the old order coming back later does not start the wait again.

## Code

- `web/src/SettingsMachines.tsx`: `CoordinatorOrder`
