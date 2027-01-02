#!/usr/bin/env python3
import json
import os
import sys

ALLOWED = {
    "run_command",
    "manage_task",
    "search_web",
    "update_steps",
    "define_subagent",
    "manage_subagents",
    "send_message",
}
READS = {"read_file"}
WRITES = {"write_file", "edit_file"}
REFUSED = {"run_workflow", "schedule", "ask_question"}
CLOSED = {".claude", ".codex", ".agents", ".git"}


def within(path, folder):
    return path == folder or path.startswith(folder.rstrip("/") + "/")


def closed(path, folder):
    first = os.path.relpath(path, folder).split("/")[0]
    return within(path, folder) and first.casefold() in CLOSED


def names_a_workspace(value):
    if isinstance(value, dict):
        return "Workspace" in value or any(map(names_a_workspace, value.values()))
    return isinstance(value, list) and any(map(names_a_workspace, value))


def refused_path(tool, path, worktree):
    if not isinstance(path, str) or not path.startswith("/"):
        return "give the full path of the file in `Path`"
    real, root = os.path.realpath(path), os.path.realpath(worktree)
    if not within(real, root):
        reason = "the path is outside the worktree"
        return reason + ("; use a command to read it" if tool in READS else "")
    if tool in WRITES:
        written = os.path.normpath(path)
        if closed(real, root) or closed(written, root) or closed(written, worktree):
            return "this path of the worktree is closed to a build"
    return None


def refusal(tool, args, worktree):
    if tool in ALLOWED:
        return None
    if tool in READS | WRITES:
        return refused_path(tool, args.get("Path"), worktree)
    if tool == "invoke_subagent":
        if names_a_workspace(args):
            return "leave `Workspace` out; a sub-agent works in this worktree"
        return None
    if tool in REFUSED:
        return f"a build does not use {tool}"
    return f"{tool} is not a tool a build may use"


def decision(event, worktree, forgotten):
    call = json.loads(event.decode("utf-8"))["toolCall"]
    tool, args = call["name"], call["args"]
    if not isinstance(tool, str) or not isinstance(args, dict):
        raise TypeError
    if tool == forgotten:
        why = f"{tool} is not a tool a build may use"
    else:
        why = refusal(tool, args, worktree)
    if why is None:
        return {"decision": "allow"}
    return {"decision": "deny", "reason": f"Foundry refuses {tool}: {why}"}


def main():
    try:
        forgotten = sys.argv[2] if len(sys.argv) > 2 else None
        said = decision(sys.stdin.buffer.read(), sys.argv[1], forgotten)
    except Exception:
        reason = "Foundry refuses this call: its hook could not read the event"
        said = {"decision": "deny", "reason": reason}
    print(json.dumps(said), flush=True)


main()
