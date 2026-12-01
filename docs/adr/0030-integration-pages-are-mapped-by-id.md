# 30. Integration pages are mapped by id in one record

Status: accepted, 2026-12-01

## Context

Registering a page on its integration entry would make an import cycle.

## Decision

`SettingsIntegrations.tsx` maps each integration to its page in `pages`, typed `Record<IntegrationId, ...>`. A missing page is a compile error.

## Code

- `web/src/SettingsIntegrations.tsx`: `pages`
