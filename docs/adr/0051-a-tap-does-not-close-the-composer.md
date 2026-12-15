# 51. A tap inside the composer does not close its bar

Status: superseded, 2026-12-15

The bar it protected was removed with the Flow board's New task box.

## Context

iOS Safari does not focus a tapped label, radio or button. A tap blurs the task box to nothing before its click lands.

## Decision

`Composer` tracks presses inside the box. A blur to nothing during such a press does not close the bar. A press never outlives its listeners, so a press cut short by focus leaving cannot spare a later blur. The test helper `tap` blurs the box to nothing before the click, as iOS does.

## Code

- `web/src/Composer.tsx`: `Composer`
