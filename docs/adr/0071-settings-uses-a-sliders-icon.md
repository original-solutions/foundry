# 71. Settings uses a sliders icon, not a gear

Status: accepted, 2026-12-01

## Context

Beside the theme button's sun, a gear reads as a second sun. `docs/specs/P3-settings.md` still says a gear button.

## Decision

`SettingsIcon` draws three sliders, each at a different setting.

## Code

- `web/src/ThemeButton.tsx`: `SettingsIcon`
