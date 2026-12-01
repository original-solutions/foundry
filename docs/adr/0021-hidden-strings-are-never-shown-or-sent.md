# 21. A hidden string is never shown or sent back

Status: accepted, 2026-12-01

## Context

When the daemon cannot read its secret store, it replaces strings in its answers with a placeholder.

## Decision

The factory `Form` keeps a hidden model or effort as last read or sent, and never shows or sends the placeholder. `saveProjectFactory` replaces a hidden login in the answer with the login sent at that position.

## Code

- `web/src/SettingsFactory.tsx`: `Form`
- `web/src/projectApi.ts`: `saveProjectFactory`
