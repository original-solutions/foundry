import { Link } from "@tanstack/react-router";
import type { ReactNode } from "react";
import type { Limits } from "./api";
import { issueShown, runParts } from "./factory";
import type { FleetState, MachineView } from "./fleet";
import { ProjectFace } from "./ProjectFace";
import { NO_MAX_SESSIONS } from "./generated/limits";

interface Work {
  key: string;
  project: string;
  what: string;
  title: string;
  terminal?: string;
  aside?: string;
  used?: number;
  held?: boolean;
}

export function workOn(state: FleetState, machine: MachineView): Work[] {
  const sessions = machine.workspaces.flatMap((w) => w.sessions.map((s) => ({ ...s, workspace: w })));
  const taken = new Set<string>();
  const terminalOf = (ids: readonly string[]) => sessions.find((s) => ids.includes(s.id))?.terminal;
  const claim = (workspaces: readonly string[]) => workspaces.forEach((w) => taken.add(w));
  const nameOf = (project: string) => state.settings.projects.find((p) => p.id === project)?.name ?? project;
  const issueOf = (item: Parameters<typeof runParts>[0]) => {
    const parts = runParts(item);
    return parts ? issueShown(parts.issue) : "";
  };
  const runs: Work[] = Object.entries(state.factory ?? {}).flatMap(([project, status]) => [
    ...status.runs
      .filter((r) => r.machine === machine.id && !r.host)
      .map((r) => {
        claim(r.workspaces);
        return { key: r.run, project: nameOf(project), what: issueOf(r), title: r.title, terminal: terminalOf(r.sessions), aside: `${r.minutes_used}m`, ...(r.limits_minutes ? { used: Math.min(1, r.minutes_used / r.limits_minutes) } : {}) };
      }),
    ...status.held_up
      .filter((h) => h.machine === machine.id)
      .map((h) => {
        claim(h.workspaces);
        return { key: h.run, project: nameOf(project), what: issueOf(h), title: h.title ?? h.reason, terminal: terminalOf(h.sessions), aside: h.kind === "stuck" ? "stuck" : "needs info", used: 1, held: true };
      }),
  ]);
  const others: Work[] = sessions.filter((s) => !taken.has(s.workspace.id)).map((s) => ({ key: s.id, project: s.workspace.project, what: s.workspace.name, title: s.title ?? s.name, terminal: s.terminal }));
  return [...runs, ...others];
}

function Title({ terminal, children }: { terminal?: string; children: ReactNode }) {
  const look = "mt-1.5 line-clamp-2 text-[13px] leading-[17px] text-(--set-text)";
  return terminal ? (
    <Link to="/terminals/$terminalId" params={{ terminalId: terminal }} className={`${look} hover:underline`}>
      {children}
    </Link>
  ) : (
    <p className={look}>{children}</p>
  );
}

export function MachineNow({ state, machine, limits, running }: { state: FleetState; machine: MachineView; limits: Limits | undefined; running: number | undefined }) {
  const work = workOn(state, machine);
  const most = limits && limits.max_sessions !== NO_MAX_SESSIONS ? limits.max_sessions : undefined;
  return (
    <section aria-labelledby="on-this-machine" className="self-start rounded-xl border border-(--set-border) bg-(--set-card) px-4 pt-4 pb-4">
      <header className="flex items-center justify-between gap-3 font-flow-mono text-[11px] text-(--set-muted)">
        <h3 id="on-this-machine" className="tracking-[0.14em] uppercase">
          On this machine
        </h3>
        <span className="text-[12px]">
          {running ?? "?"}
          {most !== undefined && ` / ${most}`}
          <span className="sr-only"> sessions</span>
        </span>
      </header>
      {work.length === 0 ? (
        <p className="border-b border-(--set-border) py-4 text-[13px] text-(--set-dim)">Nothing is running here.</p>
      ) : (
        <ul>
          {work.map((w) => (
            <li key={w.key} className="border-b border-(--set-border) py-3">
              <div className="flex items-center gap-2 font-flow-mono text-[12px] text-(--set-muted)">
                <ProjectFace project={w.project} className="h-4 w-[22px] text-[9px]" />
                <span className="min-w-0 truncate">{w.what}</span>
                {w.aside && <span className={`ml-auto shrink-0 ${w.held ? "text-(--set-err)" : ""}`}>{w.aside}</span>}
              </div>
              <Title terminal={w.terminal}>{w.title}</Title>
              {w.used !== undefined && (
                <span aria-hidden className="mt-2 block h-[3px] overflow-hidden rounded-full bg-(--set-raised)">
                  <span className={`block h-full rounded-full ${w.held ? "bg-(--set-err)" : "bg-(--set-accent)"}`} style={{ width: `${Math.round(w.used * 100)}%` }} />
                </span>
              )}
            </li>
          ))}
        </ul>
      )}
      <Link to="/machines" className="mt-3.5 inline-block text-[13px] text-(--set-muted) hover:text-(--set-text) hover:underline">
        Open in Machines view →
      </Link>
    </section>
  );
}
