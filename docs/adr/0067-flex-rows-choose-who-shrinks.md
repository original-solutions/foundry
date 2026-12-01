# 67. Flex rows choose which child shrinks

Status: accepted, 2026-12-01

## Context

CSS weights `flex-shrink` by width, so a shrinking state label lost its last letters ("Rea…") beside a name that was already cut. Without a zero base width, the longest unwrapped line sets a card's width, 900 px on a 390 px phone.

## Decision

The state label in `TabStrip` and in a timeline lane is `shrink-0` with a max width, and the name beside it takes all the shrinking. The attention `Line` button is `w-0 flex-1`.

## Code

- `web/src/TabStrip.tsx`: `TabStrip`
- `web/src/Timeline.tsx`: `Timeline`
- `web/src/Timeline.test.tsx`: `splits a turn waiting on your answer from the agent's work, and heads the lanes with how long you kept them waiting`
- `web/src/attention/AttentionList.tsx`: `Line`
