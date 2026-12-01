# 52. A start's results belong to the start that sent them

Status: accepted, 2026-12-01

## Context

New workspaces arriving renumber the name and the split plan the box shows. A start's callbacks do not run once its box is gone. A dialog that was reset during a call must not be closed by that call.

## Decision

Once sent, `Composer` shows the name sent and, while a split start runs, the plan sent. A box that goes away mid-start forgets its draft if the draft still holds exactly what was sent, so the box that comes back does not send it again. `NewSession` passes success handling to each `mutate` call, not to the mutation.

## Code

- `web/src/Composer.tsx`: `Composer`
- `web/src/NewSession.tsx`: `NewSession`
