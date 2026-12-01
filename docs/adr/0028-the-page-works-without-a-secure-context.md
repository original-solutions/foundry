# 28. The page works outside a secure context

Status: accepted, 2026-12-01

## Context

People open the page over a machine's plain-http Tailscale address. That is not a secure context, so the clipboard API and `crypto.randomUUID` are missing.

## Decision

`newId` builds UUIDs from `crypto.getRandomValues`. Copying the join command in `AddMachine` falls back to selecting it.

## Code

- `web/src/projectApi.ts`: `newId`
- `web/src/SettingsMachines.tsx`: `AddMachine`
