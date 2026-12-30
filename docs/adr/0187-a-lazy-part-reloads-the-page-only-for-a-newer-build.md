# 187. A lazy part reloads the page only for a newer build

Status: accepted, 2026-12-31

## Context

Settings, Machines, machine storage and Director are separate files, so the board and the terminals open without them. A file loaded later can fail to load for two reasons:

- The daemon was updated while the page was open. The old file is gone, and only a reload helps.
- The daemon does not answer. A reload would replace the page with the browser's own error page.

The import fails the same way in both cases.

## Decision

`lazyPart` loads a part when it is first drawn, and draws nothing until it has it. When the import fails it asks `reloadIfStale`, which compares the entry script this page runs with the one the daemon serves now. The entry script names every part's file, so its name changes whenever one of theirs does.

- They differ: the page reloads. The router has already changed the address, so it lands on the page being opened. After the reload the two are equal, so it cannot loop.
- They are equal, or the daemon does not answer within 5 seconds: the import's error goes to the nearest error boundary. A failed import is not kept, so **Try again** loads the part again. The question ends with the 5 seconds, so a late answer to it does not reload the page. The page can still reload while the error shows: when the events socket reconnects, `useFleet` asks `reloadIfStale` again, without a limit, and a newer build reloads the page.

`preloadPages` loads the four pages in the background after the app opens, so that opening one later is immediate. A failed preload shows nothing and does not reload. Opening that page tries again.

TanStack Router's `lazyRouteComponent` is not used, because it reloads the window on a failed import also when the daemon is only unreachable. `React.lazy` is not used, because it keeps a rejected import for good, so **Try again** could not work.

Some browsers remember a failed import until the page is reloaded. There **Try again** shows the same error, and the person reloads the page. That is accepted.

## Code

- `web/src/lazyPart.tsx`: `lazyPart`
- `web/src/fresh.ts`: `reloadIfStale`
- `web/src/useFleet.ts`: `useFleet`
- `web/src/pages.tsx`: `preloadPages`
