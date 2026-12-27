# CLI: join

A user joins a new machine to a fleet by running `foundryd join <address> <code>` on it with the one-time code from the Add machine dialog of a machine already in the fleet.

Source: crates/foundryd/src/join.rs

## Sub-features

- **Join**: posts the code, this machine's id and public key, and the name and address it lists itself under to the machine at `<address>`, keeps that machine's key, and prints `joined the fleet as machine <id>; if foundryd is already running here, restart it to link with the machine that admitted this one`. Unreachable here.
- **Wrong code**: a code that is wrong, used, expired or made for another machine is refused: `the code is wrong, used or expired, or made for another machine; ask for a new one`.
- **Not a Tailscale address**: an address that is not in 100.64.0.0/10, fd7a:115c:a1e0::/48 or loopback is refused before anything is sent.
- **Unreachable address**: no machine answers; the message names the URL and why.
- **Bad port variable**: a `FOUNDRY_PORT` that is not a number is refused.

## How to get to it (user POV)

- `foundryd join <address> <code>` on the new machine, as the dialog shows it (for example `foundryd join 100.101.102.103 K7QX3M9PRT`), in a shell with the same `FOUNDRY_HOME` and `FOUNDRY_PORT` given to `install`.
- The dialog is reached from Settings → Machines, button `Add machine`, on a machine already in the fleet (see the settings-machines area).

## Driving it

Preconditions:

- The app from the README's `Run the app`, launched. `RUN` is the run dir given to `launch.sh` and `ROOT` the checkout.
- Every command runs through `fd`, defined in the README's `Run the app`. Here its `FOUNDRY_HOME` is the data directory whose secret store holds this machine's identity and key table, `FOUNDRY_PORT` is the port a bare address is joined on, and `FOUNDRY_TAILSCALE` is the stub the join reads this machine's name and address from.
- `API_PORT=abc fd join …` overrides the port for one call.
- The key table in `$DATA/secrets.json` is unchanged by every step here. No second machine exists, so a successful join is not driven.

- **Not a Tailscale address.** `fd join 8.8.8.8 ABCDEFGHJK; echo "exit=$?"` prints `foundryd join: 8.8.8.8 is not a Tailscale address and resolves to none; join over Tailscale (100.64.0.0/10 or fd7a:115c:a1e0::/48), since a join code travels unencrypted` and `exit=1`. Nothing is sent.
- **Wrong code.** `fd join 127.0.0.1 ABCDEFGHJK; echo "exit=$?"` posts to this stack's own daemon on `$API_PORT`. It prints `foundryd join: the code is wrong, used or expired, or made for another machine; ask for a new one` and `exit=1`.
- **Unreachable address.** `fd join 127.0.0.1:1 ABCDEFGHJK; echo "exit=$?"` prints `foundryd join: http://127.0.0.1:1/api/join could not be reached: io: Connection refused (os error 61)` and `exit=1` (the reason is the OS error, so its wording differs by platform).
- **Bad port variable.** `API_PORT=abc fd join 127.0.0.1 ABCDEFGHJK; echo "exit=$?"` prints `foundryd join: FOUNDRY_PORT is not a port number: abc` and `exit=1`.
- **Persistence.** `curl -s http://127.0.0.1:$API_PORT/api/machines` still lists only `fm-machine` after every step above.
- **Cleanup.** Nothing to restore: no step changed state.

## Gotchas

- The dialog step is unreachable here: on this stack Tailscale resolves no names, so `Add machine` is always refused and the dialog never shows a `foundryd join <address> <code>` command. The command is driven directly instead.
- The successful join is unreachable: it needs a second machine on the tailnet running a daemon that shows a live code in its Add machine dialog. The code works once, within 10 minutes, and only from the machine named when it was made. It takes up to 90 seconds when the fleet is slow.
- With no code made in the Add machine dialog, `Wrong code` is the refusal the isolated daemon gives for any made-up code. Making a real one needs a machine added by name in the dialog, which this stack cannot make join.
- The code is trimmed and upper-cased before it is compared, so `abcdefghjk` is the same wrong code.
- When the daemon would refuse the name or address this machine sends, the command prints `… will not list this machine under the name and address it sent: <reason>` (HTTP 422). When the fleet cannot list the machine it prints `… could not add this machine to the machine list: <reason>; run the same command again…` (HTTP 503). The reason is `<name> runs an older Foundry. Update it, then add it again.` when this machine's build is below `AGENT_PROVIDERS_SINCE` and the fleet has had a Codex account or an API key or endpoint. Neither shows here, because the code is checked before the entry is listed.
- If the machine cannot ask Tailscale for its own name, the command prints a first line `foundryd join: <why>; the machine that admits this one lists it under the name typed there…` and goes on. The stub makes that line absent here.
- `join` writes this machine's identity into the secret store if there is none. The isolated data dir already has one, so no step changes it.
- Tailscale-only is enforced in the command: a host name that resolves to no Tailscale or loopback address gives the `not a Tailscale address` message, and one that does not resolve gives the `could not be reached` message with the resolver's reason.
