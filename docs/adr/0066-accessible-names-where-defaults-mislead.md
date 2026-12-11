# 66. Accessible names and current marks are set where the defaults mislead

Status: accepted, 2026-12-01

## Context

A screen reader must tell a run's gate card from its build card. The router marks the address's place as current, but under the Sessions page no place is.

## Decision

`WorkspaceCard` keeps the workspace name as a factory run card's accessible name, though it does not show it. `TabAnchor` computes its own `aria-current`.

## Code

- `web/src/WorkspaceCard.tsx`: `WorkspaceCard`
- `web/src/PhoneNav.tsx`: `TabAnchor`
