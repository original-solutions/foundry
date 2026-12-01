# 46. Each piece of news reaches a person once

Status: accepted, 2026-12-01

## Context

News should interrupt once, not twice. A live region speaks only when its text changes. The page's visible status lines should stay its only status roles. Chrome on Android shows notifications only from a service worker and throws on the `Notification` constructor.

## Decision

`route` sends each piece of news to one channel. That is a desktop alert when the page is unfocused and alerts are allowed, else a card when the page is visible, else nothing, since the catch-up covers it. `useAlerts` alone decides which news becomes a card, and `Toasts` is not a live region. Screen readers hear news from `Announcer`, a bare `aria-live` region with no status role. Repeated identical news gets a trailing no-break space so it is spoken again. A failed `new Notification` is swallowed.

## Code

- `web/src/notify.ts`: `route`
- `web/src/AlertsBell.tsx`: `useAlerts`
- `web/src/AlertsBell.tsx`: `Announcer`
- `web/src/Toasts.tsx`: `Toasts`
