# 58. The lease holder is named only at the overview's own generation

Status: accepted, 2026-12-01

## Context

The overview's `writer` is the machine that holds the lease only when the overview's own status for the project holds at the same generation.

## Decision

`leaseHolder` returns the holder only then, and `projectLine` and the Status list's running rows name it through it.

## Code

- `web/src/factory.ts`: `leaseHolder`, `projectLine`
