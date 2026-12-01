# 87. A phone's share is kept a day on the machine it reached

Status: accepted, 2026-12-01

## Context

A phone's share sheet hands Foundry images, files, a link or text through `POST /share`: Android through the web app manifest's `share_target`, an iPhone through a Shortcut. The UI then opens New task at `/?share=<id>`. The guide gives what a person sees (`docs/guide/getting-started.md`, Start a task from a phone's share sheet). These choices sit behind it.

## Decision

- A share is kept in `<data_dir>/shares/<id>/` on the machine the phone reached, and is never carried to another machine: its routes are served beside the API router, outside the carry layer.
- A share is put together in a hidden `.<id>` folder and renamed into place once whole, so a read never sees part of one and a refusal leaves nothing.
- The record's name, `share.json`, is written first, empty, so a shared file of that name is kept beside it as `share-2.json` and never overwritten by the record.
- A share's age is its folder's last change, read on the wall clock, the one clock that runs across a restart. A share older than a day is gone to both reads, and is removed when the daemon starts and before each file sent to a terminal, a workspace or `POST /share` is measured against the budget for kept files ([ADR 89](0089-files-sent-to-a-machine-share-one-budget.md)). The sweep removes only entries named as a share or a staged share, and keeps anything else in the folder.
- A kept share that cannot be read answers `500`, not `404`. The UI says the share is gone only on a `404`. On any other failure it says the share could not be read and keeps `?share=<id>` in the address, so a reload tries again.
- A shared file is served with `X-Content-Type-Options: nosniff` and `Content-Security-Policy: sandbox`, so a shared page opened at its address runs as no site, never as this machine's UI.
- The share routes sit behind the same site check as every other route, with one addition. A `POST /share` that the browser started itself, as Android's share target does, may carry `Origin: null`, as no page started it. Such a post also sends `Sec-Fetch-Site: none`, which no page can set. With both, it is judged as a post with no `Origin`: by its `Host` alone. Any other `Origin: null`, a sandboxed frame's, is refused.

## Code

- `crates/foundryd/src/api/shares.rs`: `same_site`
- `crates/foundryd/src/api/shares.rs`: `sweep`
- `crates/foundryd/src/api/shares.rs`: `is_share`
- `crates/foundryd/src/api/shares.rs`: `RECORD`
- `crates/foundryd/src/api/shares.rs`: `KEPT_FOR`
- `crates/foundryd/src/api/shares.rs`: `unreadable`
- `crates/foundryd/src/daemon.rs`: `share_routes`
- `web/src/share.ts`: `readShare`
