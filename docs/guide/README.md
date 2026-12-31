# Foundry user guide

Foundry runs Claude Code, Codex, Antigravity and Grok sessions on the machines of your fleet, and you watch and steer them from one web page. Every machine runs `foundryd`, which serves the same UI. Open it on any machine and you see the whole fleet.

To install `foundryd` on a machine, add a machine to the fleet, or set up GitHub tokens for the factory, see [Installing foundryd](../install.md).

## Pages

- [Getting started](getting-started.md): open the UI, give Claude its first task, and start more tasks after that, from the UI or a phone's share sheet.
- [The Flow board](board.md): the home page, the jump palette, notifications, and how Foundry tells you a session needs you.
- [Working in a terminal](sessions.md): one workspace's sessions and shells, their changes, their steps, and the keys that drive them.
- [Machines](machines.md): every machine in the fleet, its load, utilisation and limits. Adding, limiting, pausing and removing one is in Settings.
- [The factory](factory.md): the factory's queue, its runs, the Director, and turning it on for a project.
- [Build workflows](build-workflows.md): building a project with a skill of your own in place of `factory-build`, and what that skill has to do.
- [Settings](settings.md): the fleet's settings for the factory, the Director, projects, schedules, skills, machines, AI accounts, plugins and Vims, and this browser's notifications, theme and keys.
- [Connecting a tracker](trackers.md): for a tracker's team, the calls it serves, what it promises, and `foundryd tracker check`.

## Words this guide uses

- **Workspace**: a folder with a branch of its own, made from a project for one task.
- **Session**: Claude Code, Codex, Antigravity or Grok running in a workspace. A workspace can hold several.
- **Shell**: a plain command line in a workspace, next to its sessions.
- **Terminal**: a session or a shell.
- **The Director**: a read-only session that drafts answers for factory runs that stopped for you, and rules on disputed review findings. **Director** in the top bar, or in the jump palette on a phone, opens its page: its drafts, rulings and replies, oldest first, and a box to write to it. See [The Director](factory.md#the-director) and [its settings](settings.md#director).
- **This machine**: the machine whose address you opened the UI at. Some things work only for its workspaces and terminals, and the guide says where.
- **Working**, **Needs you**, **Ready**: the session states you see most. [Session states](sessions.md#session-states) says what each one means, and lists the rarer ones.
