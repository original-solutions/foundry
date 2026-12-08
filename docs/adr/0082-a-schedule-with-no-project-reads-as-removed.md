# 82. A schedule whose project is not listed reads as removed

Status: accepted, 2026-12-01

## Context

Settings → Schedules marks a schedule whose project is gone: `project removed`, no next run, no Pause. The page finds the project in the fleet it already holds, so it cannot tell a removed project from a list that is still loading.

## Decision

A project missing from that list reads as removed. This holds because Settings mounts only once `state.synced` is set (`pages.tsx`), so the list is never an empty one still loading. Before the daemon's first state it is the fleet this browser remembers, shown greyed as stale, and a project made elsewhere since then reads as removed until the state arrives.

## Code

- `web/src/SettingsSchedules.tsx`: `orphan`
- `web/src/pages.tsx`: `synced`
