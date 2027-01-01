import { useEffect, useRef, useState } from "react";
import { focusRing, outlined } from "./AccountDialog";
import type { Shown } from "./factoryReadout";
import type { FleetState, MachineView } from "./fleet";
import { holds, targetsOf } from "./githubAccounts";
import { repoConfig, type RepoConfig } from "./githubRepos";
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

type Answer = Exclude<RepoConfig, { state: "unknown" }>;

const UNCHECKED = "The config could not be checked.";

function asksFor(logins: string[], { state, machines, here }: Fleet): Ask[] {
  const online = targetsOf(machines, state.capabilities, here).filter((target) => !target.lock);
  return logins.flatMap((login) => online.filter((target) => holds(state.held?.[target.id], { login, isDefault: false })).map((target) => ({ machine: target.id, login })));
}

async function answerOf({ machine, login }: Ask, repo: { owner: string; repo: string }, signal: AbortSignal): Promise<Answer | undefined> {
  try {
    const config = await repoConfig(machine, { login, owner: repo.owner, name: repo.repo }, signal);
    return config.state === "unknown" ? undefined : config;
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
  if (answer.state === "present") return "The repo has a config now. The factory reads it within a few minutes.";
  return answer.state === "empty" ? `${repo} has no commits yet.` : undefined;
}

const LOOK = {
  block: { label: "Create the config", box: "mt-2 flex flex-wrap items-center gap-x-3 gap-y-1.5 pl-3.5 text-[0.8125rem]", button: compactButton },
  row: {
    label: "Add config",
    box: "text-xs [&>p]:px-5 [&>p]:pb-3",
    button: `absolute top-[31px] right-(--add-right) h-[26px] rounded-md px-[9px] text-xs font-semibold whitespace-nowrap text-(--set-text) enabled:hover:bg-(--set-raised) disabled:opacity-50 ${outlined} ${focusRing}`,
  },
};

interface Check {
  asking: boolean;
  found?: Awaited<ReturnType<typeof check>>;
  failed?: string;
}

export interface ConfigChecks {
  of: (project: string) => Check | undefined;
  ask: (shown: Shown, fleet: Fleet) => Promise<void>;
}

export function useConfigChecks(page?: string): ConfigChecks {
  const actions = useTerminalActions();
  const [checks, setChecks] = useState<Record<string, Check | undefined>>({});
  const going = useRef(new Set<AbortController>());
  useEffect(() => {
    const all = going.current;
    return () => all.forEach((one) => one.abort());
  }, [page]);

  const ask = async ({ entry, factory }: Shown, fleet: Fleet) => {
    const put = (now: Check | undefined) => setChecks((was) => ({ ...was, [entry.id]: now }));
    const stop = new AbortController();
    going.current.add(stop);
    stop.signal.addEventListener("abort", () => put(undefined));
    put({ asking: true });
    try {
      const found = await check(factory.logins, fleet, entry.id, stop.signal);
      put({ asking: false, found });
      if (found.answer.state === "absent") actions?.onNewTask?.({ project: entry.id, task: found.answer.setup_task, name: "" });
    } catch (error) {
      if (!stop.signal.aborted) put({ asking: false, failed: error instanceof Error ? error.message : UNCHECKED });
    } finally {
      going.current.delete(stop);
    }
  };
  return { of: (project) => checks[project], ask };
}

export function CreateConfig({ shown, fleet }: { shown: Shown; fleet: Fleet }) {
  return <ConfigButton shown={shown} fleet={fleet} checks={useConfigChecks()} place="block" />;
}

export function ConfigButton({ shown, fleet, checks, place }: { shown: Shown; fleet: Fleet; checks: ConfigChecks; place: keyof typeof LOOK }) {
  const now = checks.of(shown.entry.id);
  const asking = now?.asking === true;
  const pressed = useRef<HTMLButtonElement>(null);
  const waited = useRef(asking);
  useEffect(() => {
    if (waited.current && !asking && lostFocus()) pressed.current?.focus();
    waited.current = asking;
  }, [asking]);

  const label = now?.failed === undefined ? LOOK[place].label : "Try again";
  const words = now?.found && said(now.found);
  return (
    <div className={LOOK[place].box}>
      <button ref={pressed} type="button" disabled={asking} className={LOOK[place].button} onClick={() => void checks.ask(shown, fleet)}>
        {asking ? "Checking…" : label}
      </button>
      {now?.failed !== undefined && (
        <p role="alert" className="text-(--set-err)">
          {now.failed}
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
