# 23. A save that turns Vims off sends the Vims setting first

Status: accepted, 2026-12-01

## Context

This order first served `docs/specs/P2c-vims-host.md`, which refuses turning Vims on while a fleet run has not ended. `docs/specs/P2f-overflow.md` no longer makes that refusal at `OVERFLOW_SINCE`: a fleet run finishes on its machine. The order still matters for a new reason. One save can turn Overflow to Vims off and change `factory:<project>.logins`, and the daemon refuses the logins edit while Overflow to Vims is still on. Such a save only works if the Vims edit lands first.

## Decision

`saveOne` sends the Vims setting before the factory setting when the save turns Vims off. Otherwise the factory setting goes first.

## Code

- `web/src/SettingsProjects.tsx`: `saveOne`
