# 37. Browser storage holds only synced records and settings

Status: accepted, 2026-12-01

## Context

Storage can be blocked or full, and the page must go on. Code and terminal output must not be persisted in the browser. Before the first full state, an empty list does not mean an empty fleet. A frozen fleet written to storage would be stamped with the current time and later shown as just seen.

## Decision

All storage access goes through `storage.ts`, which swallows blocked or full storage so no caller handles it. `keep` writes only a synced full state, and only its records and settings, never terminal bytes or briefs. `useMemory` never writes a frozen state. Viewed-file memory keeps short hashes of each change and its lines in `Seen`, never the code.

## Code

- `web/src/storage.ts`: `readStored`
- `web/src/storage.ts`: `store`
- `web/src/memory.ts`: `keep`
- `web/src/memory.ts`: `useMemory`
- `web/src/review.ts`: `Seen`
