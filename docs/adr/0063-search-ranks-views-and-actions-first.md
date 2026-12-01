# 63. Search ranks views and actions before terminals

Status: accepted, 2026-12-01

## Context

There are few views and actions. A word that names one is meant for it more often than for a workspace whose name holds the word.

## Decision

Once something is typed, `search` puts matching views and actions before terminals. `useCommands` puts settings pages after the actions.

## Code

- `web/src/jump.ts`: `search`
- `web/src/commands.tsx`: `useCommands`
