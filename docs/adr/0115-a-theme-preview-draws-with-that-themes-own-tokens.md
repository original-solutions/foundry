# 115. A theme preview draws with that theme's own tokens

Status: accepted, 2026-12-16

## Context

Settings → This browser shows each theme as a small picture of Foundry, so a person sees the choice before making it. Both pictures are on screen at once, so one of them is always in the theme that is not in use. The theme is one attribute on `<html>` ([61](0061-the-theme-is-one-attribute.md)), and the settings colours are the `--set-*` tokens it switches. A picture with colours of its own would drift from the real theme the first time a token changed.

## Decision

- The `--set-*` blocks in `index.css` and the `--flow-*` blocks in `flow.css` also match `[data-look="dark"]` and `[data-look="light"]`. A preview sets `data-look` on its own root and draws only with `--set-*` tokens, so each picture, its top bar included, is in its theme's real colours whichever theme the page is in. The `--flow-*` blocks match too because most `--set-*` tokens are set from a `--flow-*` one: without them a preview would read the page's value.
- **System** follows the device, so its card shows both: a light half beside a dark half, each drawn as above.
- The preview selector goes first in each block, so the `:root` and `:root[data-theme="light"]` blocks still start where the tests that read them look.
- Picking a theme opens it out from the picked card with the same reveal as the theme button, `revealTheme`, which switches at once when the browser asks for reduced motion. Picking the theme in use does nothing.

## Code

- `web/src/index.css`: `[data-look="dark"]`, `[data-look="light"]`
- `web/src/flow/flow.css`: `[data-look="dark"]`, `[data-look="light"]`
- `web/src/ThemePreview.tsx`: `ThemePreview`, `BothThemesPreview`
- `web/src/theme.ts`: `revealTheme`
- `web/src/SettingsAppearance.tsx`: `SettingsAppearance`
