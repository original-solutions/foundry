# 66. Accessible names and current marks are set where the defaults mislead

Status: accepted, 2026-12-01

## Context

The router marks the address's place as current, but the app, not the address alone, decides which tab is current.

## Decision

`TabAnchor` computes its own `aria-current`.

## Code

- `web/src/PhoneNav.tsx`: `TabAnchor`
