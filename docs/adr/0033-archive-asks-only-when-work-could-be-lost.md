# 33. Archive asks first only when work could be lost

Status: accepted, 2026-12-01

## Context

An archive is never forced. The owning daemon keeps any workspace with uncommitted or unpushed work, and branches stay. A live run's workspace can be empty between sessions while the factory still builds in it. A held-up run's next attempt starts from `origin` through `resume_from`, and its stuck reason lives on in the issue comment and the run events (PR #433). A stale fleet may show a running workspace as ended.

## Decision

The sweep in `Tidy` archives with one click and no confirm. `factoryLetsGo` lets a held-up run's workspace go without asking once its session has ended. It never lets a live run's build workspace go, nor any workspace whose project status has not arrived. `closable` closes a failed setup's terminal from its attention item without asking, since the terminal has already exited. When the fleet shown is remembered or the link is lost, `Actions.stale` is set, `archivesAtOnce` is false, and Archive always asks.

## Code

- `web/src/Board.tsx`: `Tidy`
- `web/src/fleet.ts`: `factoryLetsGo`
- `web/src/attention/attention.ts`: `closable`
- `web/src/TerminalMenu.tsx`: `Actions`
- `web/src/ends.ts`: `archivesAtOnce`
