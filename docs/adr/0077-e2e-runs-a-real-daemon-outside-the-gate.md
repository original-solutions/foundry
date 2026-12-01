# 77. The e2e suite runs a real daemon, outside the gate

Status: accepted, 2026-12-01

## Context

The Playwright suite starts a real daemon, so it needs the cargo build and Chrome. The daemon's data directory holds Unix sockets, whose path length the platform limits. Terminal holders are separate processes that outlive the daemon.

## Decision

`npm run check` and the factory gate do not run the e2e suite. CI runs it as its own job, `npm --prefix web run e2e` in `check.yml`. `globalSetup` makes the data directory directly under `/tmp` with a short prefix. Teardown closes every live terminal through the API before it stops the daemon, which stops each holder cleanly.

`globalSetup` seeds the `demo` project by writing the settings row straight into `store.sqlite` while the daemon is down, so it breaks when the `settings` table in `crates/foundryd/src/store/mod.rs` changes. #695 moves the seed to `POST /api/projects`.

## Code

- `web/playwright.config.ts`: `defineConfig`
- `web/e2e/global-setup.ts`: `globalSetup`
