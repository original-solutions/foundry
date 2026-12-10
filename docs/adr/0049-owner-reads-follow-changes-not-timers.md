# 49. Owner reads run on a change, and on a timer only while work moves

Status: accepted, 2026-12-01

## Context

A changes read runs git several times, and a fleet has dozens of workspaces. A shipping read runs git and asks GitHub on the owning machine. A waiting or stuck session changes only when a hook arrives, and a hook is a state change. A turn that ends may have pushed or opened a pull request.

## Decision

`BOARD_BUSY_EVERY` polls a workspace's changes only while an agent in it works. Otherwise the board reads on show and on a terminal state change. `addsSteps` reads steps on a timer only for starting and working sessions. `useRereadTrailsOnChange` in `web/src/poll.ts` re-reads a trail when its glyph changes, not its label, which can change with the run's stage without new steps. Every view of a trail (the Timeline, the catch-up card, the Steps panel and the preview) spreads `readAgainOnlyOnChange` and calls `useRereadTrailsOnChange`, so a trail whose owner answered 404 or 400 is read again only when its session's state changes. A view that switches its trail read on later, as the preview's `LastTurn` does once it rests, keeps a gone read switched on, because switching a query on reads it again.

A shipping read stays fresh for `SHIPPING_STALE`, 30 s. The board calls `useRereadOnStateChange` once for all its cards. It marks a workspace's changes and shipping entries out of date when one of its terminals changes state, whether or not the card shows its pull request or next steps at that moment, and keeps doing so when the card moves lanes and mounts again. `useCardPr`, `useCardChanges` and `ShipLine` only read those entries, so one change is read once.

`ChangesButton` reads nothing until the changes have been opened once. `FactoryView` re-reads the overview when the socket's statuses or the settings' `seq` change, so a failed read heals on the next change without a timer.

## Code

- `web/src/poll.ts`: `BOARD_BUSY_EVERY`
- `web/src/labels.ts`: `addsSteps`
- `web/src/StepsPanel.tsx`: `StepsPanel`
- `web/src/poll.ts`: `useRereadTrailsOnChange`
- `web/src/poll.ts`: `readAgainOnlyOnChange`
- `web/src/Peek.tsx`: `LastTurn`
- `web/src/shippingRead.ts`: `SHIPPING_STALE`
- `web/src/poll.ts`: `useRereadOnStateChange`
- `web/src/TerminalHeader.tsx`: `ChangesButton`
- `web/src/FactoryView.tsx`: `FactoryView`
