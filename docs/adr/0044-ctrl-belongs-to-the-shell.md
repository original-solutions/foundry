# 44. App shortcuts take Cmd anywhere and Ctrl only outside the terminal

Status: accepted, 2026-12-01

## Context

The shell in a terminal keeps Ctrl for itself. Chrome opens Downloads on Cmd+J when the page lets the key through.

## Decision

`isShortcut` accepts Cmd anywhere and Ctrl only outside the terminal. On Cmd+J with nothing that needs you, `Layout` shows a brief status instead of doing nothing.

## Code

- `web/src/shortcut.ts`: `isShortcut`
- `web/src/shortcut.ts`: `onMac`
- `web/src/App.tsx`: `Layout`
