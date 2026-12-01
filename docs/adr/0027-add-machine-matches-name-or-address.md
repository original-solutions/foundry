# 27. Add machine reports a join by typed name or resolved address

Status: accepted, 2026-12-01

## Context

A machine lists itself under its own Tailscale name, which can differ from the full name or address someone typed.

## Decision

`AddMachine` reports a join when a listed machine matches the typed name or the address it resolved to.

## Code

- `web/src/SettingsMachines.tsx`: `AddMachine`
