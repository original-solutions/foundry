# 75. The Vite dev proxy keeps the browser's Host and Origin

Status: accepted, 2026-12-01

## Context

The daemon refuses a request whose Host is not its own, or whose Origin differs from its Host.

## Decision

The `/api` proxy in `vite.config.ts` sets `changeOrigin: false`.

## Code

- `web/vite.config.ts`: `api`
