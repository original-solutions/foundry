# 61. The theme is one attribute, set before React renders

Status: accepted, 2026-12-01

## Context

Every screen should follow the theme without light classes of its own. Programs in a terminal pick their own colours. A stored theme applied after the first paint flashes the page.

## Decision

`applyTheme` sets `data-theme` on `<html>`. `index.css` mirrors each colour scale for light and leaves black as it is, so overlays, shadows and the terminal well stay dark. The Flow board's `--flow-*` tokens in `flow.css` switch with the same attribute, except the terminal well's `--flow-term`, `--flow-term-text`, `--flow-term-dim` and `--flow-term-ok`, which keep one dark value.

The attribute is first set by the inline script in `web/index.html`: a classic script at the start of `<head>`, before any stylesheet or module script, that gives the same answer as `storedTheme()`. A module script runs only after the stylesheet can already have painted `:root` dark, so a page on the light theme would open dark for a moment. `main.tsx` still applies the stored theme before React renders, and from then on `theme.ts` owns the attribute.

## Code

- `web/index.html`: `data-theme`
- `web/src/theme.ts`: `applyTheme`
- `web/src/index.css`: `:root[data-theme="light"]`
- `web/src/flow/flow.css`: `:root[data-theme="light"]`
- `web/src/main.tsx`: `applyTheme`
