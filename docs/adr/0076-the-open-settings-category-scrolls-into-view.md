# 76. The open settings category scrolls into view

Status: accepted, 2026-12-01

## Context

The settings menu scrolls on its own when the window is shorter than it. The open entry could be out of sight. Below 720px the menu is hidden, and the list the back link opens focuses the open entry ([0116](0116-every-settings-page-shares-one-frame.md)).

## Decision

`SettingsPage` scrolls the nav's current entry into view whenever the category or machine changes.

## Code

- `web/src/SettingsPage.tsx`: `SettingsPage`
