# 57. A run's open pull request stays on the board

Status: accepted, 2026-12-01

## Context

Once a run's gate passes, the daemon archives its build workspace. The status does not list gate workspaces, so a gate workspace left behind looks like any other workspace.

## Decision

`openPrs` puts a `pr-open` run with no workspace left on the board into the review lane on its own. A gate workspace left behind carries its run's mark by its name, so it shows as the run's card, not as an open PR.

## Code

- `web/src/lanes.ts`: `openPrs`
- `web/src/lanes.ts`: `OpenPr`
