# 117. The theme choice is one of three, and System resolves to one attribute

Status: accepted, 2026-12-18

## Context

The theme was dark or light, and a browser that had never chosen opened dark, even on a device set to light. A person who wants Foundry to match the rest of their device had no way to say so, and the attribute on `<html>` ([61](0061-the-theme-is-one-attribute.md)) is what every screen and every preview ([115](0115-a-theme-preview-draws-with-that-themes-own-tokens.md)) reads.

## Decision

- `foundry.theme` holds the choice: `dark`, `light` or `system`. A missing key, an unreadable store or any other value reads as `system`, so a browser that never chose follows its device.
- System resolves to `dark` or `light` from `(prefers-color-scheme: light)`, and to `dark` where the browser has no `matchMedia`. `data-theme` still holds only `dark` or `light`, so the stylesheet and the previews need nothing new.
- While the choice is System, a change of the device's colour scheme sets `data-theme` again and re-renders every user of `useTheme`. While it is Dark or Light, the device is not consulted.
- `useTheme` returns the theme shown and `useThemeChoice` the choice. Settings → This browser, its navigation summary and the jump palette's Theme entry read the choice. The top-bar button and the palette's command flip the theme shown and store it as an explicit `dark` or `light`, which ends System.
- The e2e browser runs with a dark colour scheme, so specs and reference images that expect dark with nothing stored are unchanged.

## Code

- `web/src/theme.ts`: `ThemeChoice`
- `web/src/theme.ts`: `useThemeChoice`
- `web/src/SettingsAppearance.tsx`: `SettingsAppearance`
- `web/playwright.config.ts`: `defineConfig`
