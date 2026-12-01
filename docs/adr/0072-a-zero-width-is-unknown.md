# 72. A measured width of zero is unknown

Status: accepted, 2026-12-01

## Context

A hidden element measures 0 wide, which would otherwise read as the narrowest layout.

## Decision

`useWidth` reports a width of 0 as `undefined`.

## Code

- `web/src/media.ts`: `useWidth`
