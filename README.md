# Foundry

A dark software factory that also runs manual sessions. One Rust daemon, `foundryd`, runs on every machine, and the machines find each other over Tailscale.

To use the web UI, start with the [user guide](docs/guide/README.md).

To install it, see [docs/install.md](docs/install.md). [Set up the factory](docs/install.md#set-up-the-factory) covers a machine's GitHub tokens and the `factory-build` skill, turning a project's factory on, moving a repo from the runner and back, and comparing the two with `retro`.

What is built, spec by spec, is in [`docs/specs/README.md`](docs/specs/README.md).
