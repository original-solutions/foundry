# Foundry

A dark software factory that also runs manual sessions. One Rust daemon, `foundryd`, runs on every machine, and the machines find each other over Tailscale.

## A control plane, not a harness

A harness runs the inference loop. It sends a prompt to a model, runs the tool calls in the reply, sends the results back and repeats until the model stops. It defines the tools, trims the context when it grows too long and decides which tool calls may run.

A control plane manages agents instead of models. It starts an agent CLI as a separate process, gives it a workspace and watches its lifecycle events. A person can then see what each agent is doing and what it is waiting for. The loop, the tools, context compaction and permission prompts all stay inside the agent.

Foundry is a control plane. A session is Claude Code, Codex, Antigravity or Grok, running in a terminal on one of your machines, or Claude Code on a Vims host. Foundry creates the git worktree, starts `claude`, `codex`, `agy` or `grok` in it with the task and learns the session's state from that agent's own hooks, and for Antigravity from its status line command too. Factory builds run on Claude Code. It never defines a tool or edits a model's messages. What it keeps track of is machines, workspaces, sessions and factory runs, never message histories or token counts. A machine needs the CLI of each agent it runs: Foundry calls no model API itself, so with none of them it can do no work, even with an API key.

When nobody is watching, Foundry bounds what that work may do, stops a scheduled session at its time limit, and lists everything that needs a person in a morning digest ([docs/specs/unattended-work.md](docs/specs/unattended-work.md)).

To use the web UI, start with the [user guide](docs/guide/README.md).

To install it, see [docs/install.md](docs/install.md). [Set up the factory](docs/install.md#set-up-the-factory) covers a machine's GitHub tokens and App key, the `factory-build` skill, turning a project's factory on, moving a repo from the runner and back, comparing the two with `retro`, and starting and checking a repo's `.dw/config.yml` with `foundryd factory init` and `foundryd factory check`.

What is built, spec by spec, is in [`docs/specs/README.md`](docs/specs/README.md).
