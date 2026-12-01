# 48. Each thing that needs you shows in one place

Status: accepted, 2026-12-01

## Context

The page already leads to a session's question, stall or failure from session state, through the strip, the needs-you lane and the sidebar. A claim by another factory is raised as an attention item.

## Decision

`aboutASession` leaves session questions, stalls and failures out of the attention list. `FactoryView` does not list claims by another factory.

## Code

- `web/src/attention/attention.ts`: `aboutASession`
- `web/src/FactoryView.tsx`: `FactoryView`
