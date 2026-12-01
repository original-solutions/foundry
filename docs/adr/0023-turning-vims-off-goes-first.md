# 23. A save that turns Vims off sends the Vims setting first

Status: accepted, 2026-12-01

## Context

The daemon checks each host switch against the other host's state. `docs/specs/P2c-vims-host.md` refuses turning Vims on while a fleet run has not ended. A save that moves a project from one host to the other only works if the host being turned off lands first.

## Decision

`saveOne` sends the Vims setting before the factory setting when the save turns Vims off. Otherwise the factory setting goes first.

## Code

- `web/src/SettingsProjects.tsx`: `saveOne`
