# 77. The e2e suite runs a real daemon, outside the gate

Status: accepted, 2026-12-01

## Context

The Playwright suite starts a real daemon, so it needs the cargo build and Chrome. The daemon's data directory holds Unix sockets, whose path length the platform limits. Terminal holders are separate processes that outlive the daemon.

## Decision

`npm run check` and the factory gate do not run the e2e suite. CI runs it as its own job, `npm --prefix web run e2e` in `check.yml`. `globalSetup` makes the data directory directly under `/tmp` with a short prefix. Teardown closes every live terminal through the API before it stops the daemon, which stops each holder cleanly.

`globalSetup` builds the web UI before the daemon. The daemon embeds `web/dist`, so a UI build after it makes the binary stale and the next cargo command compiles `foundryd` again. `npm run e2e` with no arguments runs two configs, and sets `FOUNDRY_E2E_BUILT=1` for the second, which then uses what the first one built.

## Code

- `web/playwright.config.ts`: `defineConfig`
- `web/e2e/global-setup.ts`: `globalSetup`
