# 43. On a phone the terminal leaves the on-screen keyboard down

Status: accepted, 2026-12-01

## Context

Focusing the terminal raises the on-screen keyboard over what you came to read. A key press that moves focus makes the keyboard rise or drop on every key.

## Decision

On a touch screen `TerminalPane` does not take focus when shown. `KeyBar` carries the keys a phone lacks, and its keys keep focus where it was.

## Code

- `web/src/TerminalPane.tsx`: `TerminalPane`
- `web/src/KeyBar.tsx`: `KeyBar`
