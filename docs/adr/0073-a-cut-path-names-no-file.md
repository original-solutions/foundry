# 73. A trail path cut short names no file

Status: accepted, 2026-12-01

## Context

The daemon cuts long trail lines short, and a cut path does not name a real file.

## Decision

`pathOf` returns no path for a step whose path ends in an ellipsis.

## Code

- `web/src/touched.ts`: `pathOf`
