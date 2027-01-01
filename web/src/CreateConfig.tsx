import { useEffect, useRef, useState } from "react";
import { post } from "./api";
import type { Shown } from "./factoryReadout";
import type { FleetState, MachineView } from "./fleet";
import { holds, targetsOf } from "./githubAccounts";
import { githubRepo } from "./integrations";
import { compactButton } from "./Modal";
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
type Outcome = { kind: "said" | "failed"; text: string };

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

async function firstAnswer(asks: Ask[], repo: { owner: string; repo: string }, signal: AbortSignal): Promise<Answer | undefined> {
  for (const ask of asks) {
    const answer = await answerOf(ask, repo, signal);
    if (answer || signal.aborted) return answer;
  }
  return undefined;
}

export function CreateConfig({ shown, fleet }: { shown: Shown; fleet: Fleet }) {
  const { entry, factory } = shown;
  const actions = useTerminalActions();
  const [asking, setAsking] = useState(false);
  const [outcome, setOutcome] = useState<Outcome>();
  const request = useRef<AbortController>(undefined);
  useEffect(() => () => request.current?.abort(), []);

  const ask = async () => {
    const repo = githubRepo(fleet.state.settings.projects.find((project) => project.id === entry.id)?.repo ?? "");
    const asks = asksFor(factory.logins, fleet);
    if (!repo) return setOutcome({ kind: "failed", text: `${UNCHECKED} The project has no GitHub repo.` });
    if (asks.length === 0) return setOutcome({ kind: "failed", text: `${UNCHECKED} No online machine holds a token for one of the project's logins.` });
    const { signal } = (request.current = new AbortController());
    setAsking(true);
    setOutcome(undefined);
    const answer = await firstAnswer(asks, repo, signal);
    if (signal.aborted) return;
    setAsking(false);
    if (!answer) return setOutcome({ kind: "failed", text: UNCHECKED });
    if (answer.kind === "absent") return actions?.onNewTask?.({ project: entry.id, task: answer.task, name: "" });
    setOutcome({ kind: "said", text: answer.kind === "present" ? "The repo has a config now. The factory reads it within a few minutes." : `${repo.owner}/${repo.repo} has no commits yet.` });
  };

  const label = outcome?.kind === "failed" ? "Try again" : "Create the config";
  return (
    <div className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1.5 pl-3.5 text-[0.8125rem]">
      <button type="button" disabled={asking} className={compactButton} onClick={() => void ask()}>
        {asking ? "Checking…" : label}
      </button>
      {outcome && (
        <p role={outcome.kind === "failed" ? "alert" : "status"} className={outcome.kind === "failed" ? "text-(--set-err)" : "text-(--set-muted)"}>
          {outcome.text}
        </p>
      )}
    </div>
  );
}
