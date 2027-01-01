# 208. A port a test gives up is below every ephemeral range

Status: accepted, 2027-01-01.

## Context

Some `foundryd` tests need an address that nothing listens on, or stop a server and start it again on the same port. They bound port 0, read the port the system picked, and gave it up. The system picks from its ephemeral range, which starts at 32768 on Linux and 49152 on macOS, and gives the same range to every other `bind(0)` and outgoing connection. So another test, running at the same time, could take the port in between.

## Decision

- A unit test that gives up a port, or takes it again, gets it from `test_ports`, whose ports are all below 32768. The system never hands one of them out by itself.
- `test_ports` starts at a random port in each process and gives no port twice in one process. nextest runs each test in its own process, so a shared counter would not keep tests apart.
- `listen` returns the listener, still bound. A test that needs a server on the port has no gap between finding it and using it, and a port another process holds is skipped. `free_port` gives up the listener and returns the number.
- A bound socket that never listens does not replace `free_port`: a connection to one times out on macOS, where the tests need it refused.
- A test whose server keeps its listener to the end still binds port 0.

## Consequences

- Two processes can still give the same port at the same moment. Each picks its start from 12,000 ports, so this is rare.

## Code

- `crates/foundryd/src/test_ports.rs`: `listen`, `free_port`
