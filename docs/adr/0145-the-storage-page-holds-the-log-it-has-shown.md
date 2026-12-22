# 145. The Storage page holds the log it has shown, and orders it by row number

Status: accepted, 2026-12-23

## Context

`docs/specs/machine-storage.md`, "The UI", gives each machine a Storage page that reads its measurement and its cleanup log again every 30 seconds, while the older log rows already shown stay (#2113). The daemon's first answer holds every row that is not `done` and only the newest 100 `done` ones. This record settles what the spec leaves open for the page and the card.

## Decision

- **The page keeps `done` rows by row number and adds each answer to them.** The rows that are not `done` are replaced by each answer, because every one of them is in it.
- **A gap is read, not shown.** When 100 or more deletions end between two reads, the newest 100 no longer reach the rows already held. The page then asks with `before` until they do. A row that was open and has ended below the newest 100 is asked for by its number, and kept even when it is older than every `done` row shown. It is kept alone: **Show older** goes on from the lowest row with none missing above it, so it still brings the rows between.
- **Rows are ordered by row number.** Their time is shown and never sorted on (ST10). A row from another day shows its date too, as `14:20` alone would not say which day.
- **Older is told from the protocol, and only when the page holds one.** A machine whose protocol is not known yet is asked, and an error it answers shows as an error. Offline is checked first: an offline machine that also runs an older build reads as offline.
- **The newest open terminal is a running one first, then the one with the highest record version.** An open terminal can have exited, and a running one is the better place to land. Record versions order records, never a clock.
- **When Other is not known the sizes show and no bar is drawn.** The bar's length is the disk, and without Other it would be a false whole.
- **Each part but Free keeps one colour in both themes.** Free follows the theme's neutral, so it reads as empty in each. Every part is named with its size in text beside a swatch, so the bar is never the only way to read it.
- **The card and the page share one cached answer.** The page opens with what the card holds, then reads its own.

## Code

- `web/src/diskStorage.ts`: `readLog`, `absorb`, `logRows`, `cleanupTime`, `olderStorage`, `newestTerminal`, `diskParts`
- `web/src/MachineStorage.tsx`: `MachineStoragePage`
- `web/src/DiskBar.tsx`: `DiskBar`
- `web/src/Machines.tsx`: `CardStorage`
