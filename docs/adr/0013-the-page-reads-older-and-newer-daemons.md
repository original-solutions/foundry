# 13. The page works against older and newer daemons

Status: accepted, 2026-12-01

## Context

A fleet updates one machine at a time, so the page meets daemons that omit fields it knows and send kinds it does not. `docs/specs/P3-settings-plan.md` makes every new wire field optional. These are the page's cases beyond that rule.

## Decision

`apply` ignores a message type it does not know. `AttentionKind` accepts a kind this build does not know, and the Need you column shows its item in the error tone. `saveProjectFactory` sends an empty logins list as no `logins` field, since a coordinator on the previous release refuses a field it does not know.

## Code

- `web/src/fleet.ts`: `apply`
- `web/src/attention/attention.ts`: `AttentionKind`
- `web/src/projectApi.ts`: `saveProjectFactory`
