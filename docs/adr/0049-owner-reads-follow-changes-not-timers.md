# 49. Owner reads run on a change, and on a timer only while work moves

Status: accepted, 2026-12-01

## Context

A changes read runs git several times, and a fleet has dozens of workspaces. A shipping read runs git and asks GitHub on the owning machine. A waiting or stuck session changes only when a hook arrives, and a hook is a state change. A turn that ends may have pushed or opened a pull request.

## Decision

`BOARD_BUSY_EVERY` polls a workspace's changes only while an agent in it works. Otherwise the board reads on show and on a terminal state change. `addsSteps` reads steps on a timer only for starting and working sessions. `useRereadOnChange` re-reads a trail when its glyph changes, not its label, which can change with the run's stage without new steps.

A shipping read stays fresh for `SHIPPING_STALE`, 30 s. `useReadOnChange` reads a shipping entry once per glyph change. It notes the pending read in a layout effect, before passive effects run, and waits a tick, because a board card marks the same entry stale on the same change. A read that was already out before the change does not count, since it may have asked before a push. Once it lands the entry is read again, unless another read has started.

`ChangesButton` reads nothing until the changes have been opened once. `FactoryView` re-reads the overview when the socket's statuses or the settings' `seq` change, so a failed read heals on the next change without a timer.

## Code

- `web/src/poll.ts`: `BOARD_BUSY_EVERY`
- `web/src/labels.ts`: `addsSteps`
- `web/src/StepsPanel.tsx`: `StepsPanel`
- `web/src/Timeline.tsx`: `useRereadOnChange`
- `web/src/Shipping.tsx`: `SHIPPING_STALE`
- `web/src/Shipping.tsx`: `useReadOnChange`
- `web/src/TerminalHeader.tsx`: `ChangesButton`
- `web/src/FactoryView.tsx`: `FactoryView`
