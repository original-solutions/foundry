# 76. The open settings category scrolls into view

Status: accepted, 2026-12-01

## Context

On a phone the settings categories are one row that scrolls sideways and cuts off the last entries. The open one could be out of sight.

## Decision

`SettingsPage` scrolls the nav's current entry into view whenever the category or machine changes.

## Code

- `web/src/SettingsPage.tsx`: `SettingsPage`
