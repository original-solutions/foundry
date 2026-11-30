# 79. Test fakes behave as the real source does

Status: accepted, 2026-12-01

## Context

jsdom cannot run xterm.js, so the pane is tested against a fake that must act like xterm wherever the pane depends on it. The events stream hides a repo URL's password before it reaches the browser. Guide links point at anchors as GitHub renders them.

## Decision

`screenOps` and the xterm mocks in `TerminalPane.test.tsx` mirror xterm. An add-on activates on load, and its error is the load's. A paste is typed data, wrapped in bracketed-paste markers when asked. The WebGL add-on throws without WebGL2 and hands drawing back to the DOM on dispose. The test's mount helper takes an options object, not a defaulted `running` parameter, because a default turns an explicit `undefined`, meaning not known yet, into `true`.

The `projects` fixture in `SettingsProjects.test.tsx` holds repos as `/api/events` sends them, with any password already hidden. `slug` in `guide.test.ts` reproduces GitHub's heading-anchor rule.

## Code

- `web/src/TerminalPane.test.tsx`: `screenOps`
- `web/src/SettingsProjects.test.tsx`: `projects`
- `web/guide.test.ts`: `slug`
