# 49. Owner reads run on a change, and on a timer only while work moves

Status: accepted, 2026-12-01

## Context

A changes read runs git several times, and a fleet has dozens of workspaces. A shipping read runs git and asks GitHub on the owning machine. A waiting or stuck session changes only when a hook arrives, and a hook is a state change. A turn that ends may have pushed or opened a pull request.

## Decision

`BOARD_BUSY_EVERY` polls a workspace's changes in the preview only while an agent in it works. Otherwise the preview reads them when it opens. `addsSteps` reads steps on a timer only for starting and working sessions. `useRereadTrailsOnChange` in `web/src/poll.ts` re-reads a trail when its glyph changes, not its label, which can change with the run's stage without new steps. Every view of a trail (the catch-up card, the Steps panel, the preview and the steps in the Flow board's peek) spreads `readAgainOnlyOnChange` and calls `useRereadTrailsOnChange`, so a trail whose owner answered 404 or 400 is read again only when its session's state changes. Any other trail on screen is also read again when the window regains focus or the network returns. A view that switches its trail read on later, as the preview's `LastTurn` does once it rests, keeps a gone read switched on, because switching a query on reads it again.

A shipping read stays fresh for `SHIPPING_STALE`, 30 s, so `ShipLine` reads a workspace's shipping at most once in that time. `ShipChip` in the terminal header reads it the same way, with `retry: false` and `keepGone`, every `CHECKS_EVERY` only while its checks are pending, and again when the open terminal's glyph changes through `useRereadOnChange`, with no other timer.

`Before you merge`, in the Flow board's peek and merge confirm, reads one run's shipping and changes when it opens, and the changes of the project's other runs that are ready to merge, to find files they share. Each stays fresh for `SHIPPING_STALE`. On a timer, only the shipping read repeats, every `CHECKS_EVERY` while its checks are pending. In the peek of a run on this machine, its `Changes` row (`Glance`) also reads the run's own changes, every `GLANCE_EVERY` and whenever the window regains focus or the network returns, and `Before you merge` shows that same answer. When the window regains focus or the network returns, each answer older than `SHIPPING_STALE` is read again, so that someone who comes back to an open peek or confirm does not merge on an old answer. A card on the board makes none of these reads.

`At the gate`, in the same peek, reads one run's record when it opens and again when the run's activity changes, through `useRereadOnChange`, with no timer. It too is read again when the window regains focus or the network returns.

`ChangesButton` reads nothing until the changes have been opened once.

## Code

- `web/src/poll.ts`: `BOARD_BUSY_EVERY`
- `web/src/labels.ts`: `addsSteps`
- `web/src/StepsPanel.tsx`: `StepsPanel`
- `web/src/poll.ts`: `useRereadTrailsOnChange`
- `web/src/poll.ts`: `readAgainOnlyOnChange`
- `web/src/Peek.tsx`: `LastTurn`
- `web/src/flow/StepsPart.tsx`: `StepsPart`
- `web/src/shippingRead.ts`: `SHIPPING_STALE`
- `web/src/ShipLine.tsx`: `ShipLine`
- `web/src/ShipLine.tsx`: `ShipChip`
- `web/src/TerminalHeader.tsx`: `ChangesButton`
- `web/src/flow/MergeBrief.tsx`: `MergeBrief`
- `web/src/flow/GatePart.tsx`: `useGateLog`
