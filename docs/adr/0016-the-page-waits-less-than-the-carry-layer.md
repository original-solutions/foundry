# 16. The page gives up on a carried call long before the carry layer does

Status: accepted, 2026-12-01

## Context

The carry layer holds a call open for up to 15 minutes, which is too long to leave a person waiting. An install only takes the updater's lock and writes two files. A usage read on a peer whose daemon stalls would hang until that limit.

## Decision

`installUpdate` waits `INSTALL_WAIT_MS`, one minute, then fails as a dropped connection does, and the page says the install may still have run. A usage read gives up after `USAGE_WAIT_MS`, 30 seconds. `Utilisation` passes React Query's abort signal and shows no error for an aborted read, since React Query aborts on a range change or an unmount.

## Code

- `web/src/api.ts`: `INSTALL_WAIT_MS`
- `web/src/api.ts`: `installUpdate`
- `web/src/usage.ts`: `USAGE_WAIT_MS`
- `web/src/Utilisation.tsx`: `Utilisation`
