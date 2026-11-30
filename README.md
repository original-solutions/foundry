# Foundry

A dark software factory that also runs manual sessions. One Rust daemon, `foundryd`, runs on every machine, and the machines find each other over Tailscale.

To use the web UI, start with the [user guide](docs/guide/README.md).

**Status: P1 Core is built.** Joining a fleet, machine limits, removing a machine and installing an update from the UI are built. The acceptance run (plan task 19) is not yet recorded in `docs/acceptance/P1.md`. To install it, see [docs/install.md](docs/install.md). P1 is specified in [docs/specs/P1-core.md](docs/specs/P1-core.md).

**P2 Factory is built.** It puts the factory inside `foundryd`, so a repo can move off the Paradev runner, as [docs/specs/P2-factory.md](docs/specs/P2-factory.md) specifies. [Set up the factory](docs/install.md#set-up-the-factory) covers a machine's GitHub tokens and the `factory-build` skill, turning a project's factory on, moving a repo from the runner and back, and comparing the two with `retro`. A project can gate pull requests that leave CI alone on its GitHub Actions checks ([ci-gate](docs/specs/ci-gate.md)). Vims as a second host ([P2c](docs/specs/P2c-vims-host.md)) is filed as factory issues and not yet built. A coordinator snapshot of GitHub issues ([P2d](docs/specs/P2d-issue-cache.md)) is built.

**P3 Settings is built in part.** The Settings page holds the factory, notification, appearance and keyboard settings, and Settings → Machines has a page per machine. Settings → Projects is still a pointer to the Projects dialog, and storing a token or key from the UI is not built. P3 is specified in [docs/specs/P3-settings.md](docs/specs/P3-settings.md).

**P4 Scheduled tasks is built.** A task set to repeat with **Repeat** in the New task dialog starts a fresh workspace and session for its project at each due time, fired by the acting coordinator. Settings → Schedules lists the schedules, and pauses, resumes or removes one. See [docs/specs/P4-schedules.md](docs/specs/P4-schedules.md).
