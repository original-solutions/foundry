# 81. One setup file fills the unit tests' gaps

Status: accepted, 2026-12-01

## Context

Testing Library's auto-cleanup needs runner globals, which vitest has off. Composer drafts live in a module store that outlives a test. jsdom does not implement scrolling, and the router calls `window.scrollTo` after each navigation. The guide test runs under node with no window. `theme.test.tsx` reads `src/index.css` and Tailwind's `theme.css` as text.

## Decision

`test-setup.ts` registers Testing Library's `cleanup` and resets composer drafts after each test. It stubs `window.scrollTo` when a window exists. `vite.config.ts` has Vitest process `src/index.css` and Tailwind's `theme.css`.

## Code

- `web/src/test-setup.ts`: `cleanup`
- `web/src/test-setup.ts`: `scrollTo`
- `web/vite.config.ts`: `test.css.include`
