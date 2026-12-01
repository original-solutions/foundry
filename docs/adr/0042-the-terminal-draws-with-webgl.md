# 42. The terminal draws with WebGL and falls back to the DOM

Status: accepted, 2026-12-01

## Context

Claude Code redraws constantly. Drawn with the DOM, that keeps the page busy enough to delay keystrokes. The e2e specs read screen text from DOM rows. xterm's decorations, which the find bar lights its hits with, are still a proposed API and take only `#RRGGBB` colours.

## Decision

`TerminalPane` loads the WebGL add-on and falls back to the DOM renderer where WebGL2 is missing or the browser takes the context away. It creates the terminal with `allowProposedApi: true`. `HIT` gives the find colours as `#RRGGBB`. The e2e browser runs Chrome with `--disable-webgl`, so xterm renders DOM rows the specs can read.

## Code

- `web/src/TerminalPane.tsx`: `TerminalPane`
- `web/src/FindBar.tsx`: `HIT`
- `web/playwright.config.ts`: `use.launchOptions`
