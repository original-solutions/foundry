# 85. A task's files go with the task, not the draft

Status: accepted, 2026-12-01

## Context

New task takes files by the paperclip, by paste and by a drop. The guide gives the limits a person sees (`docs/guide/getting-started.md`, Attach images and files). These choices sit behind them.

## Decision

- The files attached are never part of the composer's draft, so a box that comes back after a trip elsewhere has none.
- Files are sent to the new workspace before its session starts, and their paths go after the prompt: a blank line, then the paths one space apart. A create that waits for a machine sends none.
- A file is dropped anywhere on the page, and the page takes it, so the browser never opens a file in place of the app.
- The file picker's value is cleared after each pick, so the same file can be picked again.
- An image chip makes its preview URL on mount and releases it when the chip goes, and each file keeps its own key, so removing one chip keeps the others' previews.

## Code

- `web/src/Attachments.tsx`: `AttachButton`
- `web/src/Attachments.tsx`: `FileChips`
- `web/src/Attachments.tsx`: `addFiles`
- `web/src/launch.ts`: `withPaths`
- `web/src/Composer.tsx`: `addEventListener("drop"`
