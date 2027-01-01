import { useMutation } from "@tanstack/react-query";
import { useEffect, useRef } from "react";
import { post } from "./api";
import type { Shown } from "./factoryReadout";
import type { FleetState, MachineView } from "./fleet";
import { holds, targetsOf } from "./githubAccounts";
import { githubRepo } from "./integrations";
import { compactButton, lostFocus } from "./Modal";
import { useTerminalActions } from "./TerminalMenu";

export interface Fleet {
  state: FleetState;
  machines: MachineView[];
  here: string | undefined;
}

interface Ask {
  machine: string;
  login: string;
}

type Answer = { kind: "absent"; task: string } | { kind: "present" } | { kind: "empty" };

const UNCHECKED = "The config could not be checked.";

function asksFor(logins: string[], { state, machines, here }: Fleet): Ask[] {
  const online = targetsOf(machines, state.capabilities, here).filter((target) => !target.lock);
  return logins.flatMap((login) => online.filter((target) => holds(state.held?.[target.id], { login, isDefault: false })).map((target) => ({ machine: target.id, login })));
}

async function answerOf({ machine, login }: Ask, repo: { owner: string; repo: string }, signal: AbortSignal): Promise<Answer | undefined> {
  try {
    const { status, json } = await post(`/api/machines/${machine}/github/repo-config`, { login, owner: repo.owner, name: repo.repo }, { signal });
    if (status !== 200) return undefined;
    if (json.state === "absent" && typeof json.setup_task === "string") return { kind: "absent", task: json.setup_task };
    return json.state === "present" || json.state === "empty" ? { kind: json.state } : undefined;
  } catch {
    return undefined;
  }
}

async function check(logins: string[], fleet: Fleet, project: string, signal: AbortSignal): Promise<{ answer: Answer; repo: string }> {
  const repo = githubRepo(fleet.state.settings.projects.find(({ id }) => id === project)?.repo ?? "");
  if (!repo) throw new Error(`${UNCHECKED} The project has no GitHub repo.`);
  const asks = asksFor(logins, fleet);
  if (asks.length === 0) throw new Error(`${UNCHECKED} No online machine holds a token for one of the project's logins.`);
  for (const ask of asks) {
    const answer = await answerOf(ask, repo, signal);
    signal.throwIfAborted();
    if (answer) return { answer, repo: `${repo.owner}/${repo.repo}` };
  }
  throw new Error(UNCHECKED);
}

function said({ answer, repo }: { answer: Answer; repo: string }): string | undefined {
  if (answer.kind === "present") return "The repo has a config now. The factory reads it within a few minutes.";
  return answer.kind === "empty" ? `${repo} has no commits yet.` : undefined;
}

export function CreateConfig({ shown, fleet }: { shown: Shown; fleet: Fleet }) {
  const { entry, factory } = shown;
  const actions = useTerminalActions();
  const asking = useRef<AbortController>(undefined);
  useEffect(() => () => asking.current?.abort(), []);
  const look = useMutation({
    mutationFn: (signal: AbortSignal) => check(factory.logins, fleet, entry.id, signal),
    onSuccess: ({ answer }) => {
      if (answer.kind === "absent") actions?.onNewTask?.({ project: entry.id, task: answer.task, name: "" });
    },
  });
  const pressed = useRef<HTMLButtonElement>(null);
  const answered = look.isSuccess || look.isError;
  useEffect(() => {
    if (answered && lostFocus()) pressed.current?.focus();
  }, [answered]);

  const ask = () => {
    asking.current = new AbortController();
    look.mutate(asking.current.signal);
  };

  const label = look.isError ? "Try again" : "Create the config";
  const words = look.data && said(look.data);
  return (
    <div className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1.5 pl-3.5 text-[0.8125rem]">
      <button ref={pressed} type="button" disabled={look.isPending} className={compactButton} onClick={ask}>
        {look.isPending ? "Checking…" : label}
      </button>
      {look.isError && (
        <p role="alert" className="text-(--set-err)">
          {look.error.message}
        </p>
      )}
      {words && (
        <p role="status" className="text-(--set-muted)">
          {words}
        </p>
      )}
    </div>
  );
}
