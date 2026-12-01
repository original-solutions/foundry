# 24. A project's GitHub logins are an ordered list

Status: accepted, 2026-12-01

## Context

The daemon picks the login. The factory claims as the first login the coordinator holds a token for, and later ones stand in when it holds none for the earlier ones. Its own GitHub calls go through the repo owner's GitHub App where the App reaches the repo. A blank list takes the coordinator's default.

## Decision

`ProjectFactoryControls` shows the logins in that order in one field. The switch and the pause send the saved logins. Only Save logins sends what is typed.

## Code

- `web/src/FactorySettings.tsx`: `ProjectFactoryControls`
