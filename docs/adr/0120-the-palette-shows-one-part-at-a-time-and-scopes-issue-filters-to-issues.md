# 120. The palette shows one part at a time, and its issue filters belong to Issues

Status: accepted, 2026-12-18

## Context

On a real fleet the jump palette holds about 45 live terminals, 30 ended sessions, 26 actions and 40 `New shell in …` rows. A person after an ended session or a setting scrolled past every live terminal to reach it, and could not tell from the first screen whether what they typed matched anything further down. Once something was typed, a `Project` select and an `Any / Open / Closed / Merged` group sat under the box over the whole list, though they narrowed only the Flow cards and the GitHub rows, so they read as filters on everything.

## Decision

A `Show` group under the box offers `All`, `Sessions` (live terminals), `Ended` (settled sessions), `Issues` (Flow cards and GitHub rows) and `Actions` (views, actions, settings, new shells and archives). Each part but `All` shows how many rows of it match what is typed, and picking one, by pointer or `Alt` and its number (`Alt` alone: with `Ctrl`, `⌘` or `AltGr` held the key types its character, as `AltGr+3` types `#` on a French keyboard), lists only that part. The `New task “…”` row stays in every part. `Issues` with nothing typed lists every numbered Flow card. The `Project` and `State` filters show only under `Issues` and apply only there, so the GitHub search under any other part is sent unfiltered. The palette opens on `All`, so ADR 0063 and 0118 still order what it lists.

## Code

- `web/src/jumpScope.ts`: `Scope`, `SCOPES`, `inScope`, `scopeCounts`
- `web/src/ScopeRow.tsx`: `ScopeRow`, `scopeAt`
- `web/src/jump.ts`: `boardCards`
- `web/src/JumpPalette.tsx`: `Panel`
