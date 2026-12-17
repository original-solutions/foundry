# 63. Search ranks views and actions before terminals

Status: accepted, 2026-12-01

## Context

There are few views and actions. A word that names one is meant for it more often than for a workspace whose name holds the word.

## Decision

Once something is typed, `search` puts matching views and actions before terminals. `useCommands` puts settings pages after the actions. A setting's own entry shows only once something is typed. One whose label holds every typed word comes right after the views and actions, for the same reason; one found only by its page, help or value comes after the terminals, so a machine's name still finds its sessions first. Those are headed "More settings", so "Settings" heads one block.

## Code

- `web/src/jump.ts`: `search`
- `web/src/commands.tsx`: `useCommands`
