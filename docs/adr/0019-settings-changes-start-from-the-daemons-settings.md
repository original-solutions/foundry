# 19. A settings change is built only from the daemon's own settings

Status: accepted, 2026-12-01

## Context

A change sends the whole setting. One built from a guessed value, or from the fleet the browser remembered, would overwrite a newer real one.

## Decision

`Layout` fills `FactoryContext` only from the daemon's live state, and leaves it empty until that state is synced. `Projects` and `SettingsProjects` show no factory control for a project until the shared settings arrive.

## Code

- `web/src/App.tsx`: `Layout`
- `web/src/factory.ts`: `FactoryContext`
- `web/src/Projects.tsx`: `Projects`
- `web/src/SettingsProjects.tsx`: `SettingsProjects`
