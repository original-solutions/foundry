# 130. On a phone, a row's actions show its preview above them

Status: accepted, 2026-12-19

## Context

The jump palette's preview sits beside the list and is shown only at 768 px and wider. A phone had none: to learn what a session that needs you asked, what Claude said or what its workspace changed, the person had to open the session's terminal, which on a phone is slow and small. The phone already had a way to look at one row on purpose, its `⋯` button, which listed the row's actions and nothing else, over half an empty screen. Round 9 had added one line above that list for an ended session (`Ended 5h ago. You can resume it until …`). The preview also quoted a session's title under `Asked` even when the title was the person's own rename, so a renamed session read as if the rename were its prompt.

## Decision

Below 768 px, while a row's actions are listed (its `⋯`, or `Tab`), the row's preview sits above the list: the same `Peek` region, `Preview of …`, at most 45 % of the screen's height and scrolling on its own. It is shown only on that deliberate pick, never for the highlight, so moving through the list on a phone still reads nothing (ADR 0049, 0124's rest and re-read rules apply unchanged once it shows). Above the actions it leaves out what `Enter` on the row would do and the `Tab lists` list, since the actions are right under it. Round 9's line for an ended session is replaced by its preview. A session whose title is its rename (`SessionView.named`) is headed by that name, with `<workspace> / <name>` under it, as a factory session is headed by its issue, and is not quoted under `Asked`; its last turn then shows its prompt.

## Code

- `web/src/Peek.tsx`: `Peek`, `Above`, `Beside`, `Head`, `TerminalPreview`, `SettledPreview`
- `web/src/JumpPalette.tsx`: `Panel`
- `web/src/fleet.ts`: `SessionView`
