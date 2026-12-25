# 28. The page works outside a secure context

Status: accepted, 2026-12-01

## Context

People open the page over a machine's plain-http Tailscale address. That is not a secure context, so the clipboard API and `crypto.randomUUID` are missing.

## Decision

`newId` builds UUIDs from `crypto.getRandomValues`. Copying a command, as in `AddMachine`, falls back to selecting it (`useCopyCommand`). A Flow card's copy-link button falls back to copying its URL through `document.execCommand("copy")` on an off-screen textarea, since the link shows `#1270`, not the URL, and so has nothing useful to select.

## Code

- `web/src/projectApi.ts`: `newId`
- `web/src/SettingsMachines.tsx`: `AddMachine`
- `web/src/useCopyCommand.ts`: `useCopyCommand`
- `web/src/flow/CopyLink.tsx`: `CopyLink`
