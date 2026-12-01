# 61. The theme is one attribute, set before React renders

Status: accepted, 2026-12-01

## Context

Every screen should follow the theme without light classes of its own. Programs in a terminal pick their own colours. A stored theme applied after the first paint flashes the page.

## Decision

`applyTheme` sets `data-theme` on `<html>`. `index.css` mirrors each colour scale for light and leaves black as it is, so overlays, shadows and the terminal well stay dark. `main.tsx` applies the stored theme before React renders.

## Code

- `web/src/theme.ts`: `applyTheme`
- `web/src/index.css`: `:root[data-theme="light"]`
- `web/src/main.tsx`: `applyTheme`
