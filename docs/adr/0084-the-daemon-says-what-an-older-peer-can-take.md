# 84. The daemon says what each machine can take, and the web reads older daemons only as a fallback

Status: accepted, 2026-12-01

## Context

The web used to compare protocol numbers and match the daemon's sentences to tell what a machine could take and why a call failed. The daemon now sends fields for each of these (#690), but a fleet runs mixed releases for a while, so a page can still be answered by a daemon that predates a field.

## Decision

The daemon works out what each machine takes from the protocol its link speaks and sends it to the UI as `Capabilities`, by machine id. The web asks nothing of a protocol number. On the page, the serving machine is always editable; another machine with no capabilities entry is offline; one whose link does not take machine settings is older. A host's token row is also older where the link lacks the host's capability, or where the machine's held record does not report the host's token flag.

Where an answer carries the new field, the web reads only that field. Only when it is absent does the web fall back to what older daemons sent:

- an unreadable secret store: the text such a daemon put in place of each string (`HIDDEN_BEFORE_FLAG`);
- a call carried to an owner that does not know the route: no fallback. The web reads only the `not_carried` reason (`isOlder`), and since #1817 the daemon's sentence for it is `the other machine does not take this request`, so an owner too old to send the reason is not shown as older;
- a refused factory setting that names no field (an older coordinator, or a 503): the logins row when logins were edited, else the first field edited. A refused host setting that names no field is shown at the top of its project.

## Code

- `crates/foundry-proto/src/messages.rs`: `Capabilities`
- `web/src/machineAccess.ts`: `machineAccess`
- `web/src/machineAccess.ts`: `hostTokenAccess`
- `web/src/api.ts`: `HIDDEN_BEFORE_FLAG`
- `web/src/api.ts`: `unreadable`
- `web/src/usage.ts`: `isOlder`
- `web/src/projectApi.ts`: `factoryRefusalField`
- `web/src/projectApi.ts`: `hostRefusalField`
