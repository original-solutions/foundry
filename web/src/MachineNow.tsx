import { Link } from "@tanstack/react-router";
import { useContext, type CSSProperties, type ReactNode } from "react";
import { usePhone } from "./AccountDialog";
import type { Limits } from "./api";
import { issueShown, runParts } from "./factory";
import type { FleetState, MachineView } from "./fleet";
import { phoneButton, phoneCard, PhoneHeading, phoneLabel, phoneOverlay, phoneRow, phoneSub, phoneValue } from "./MachinePhone";
import { machineCard } from "./MachinesHead";
import { faceOf, Faces } from "./face";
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
        return { key: h.run, project: nameOf(project), what: issueOf(h), title: h.title ?? h.reason, terminal: terminalOf(h.sessions), aside: h.kind === "stuck" ? "failed" : "needs info", used: 1, held: true };
      }),
  ]);
  const others: Work[] = sessions.filter((s) => !taken.has(s.workspace.id)).map((s) => ({ key: s.id, project: s.workspace.project, what: s.workspace.name, title: s.title ?? s.name, terminal: s.terminal }));
  return [...runs, ...others];
}

function Chip({ project }: { project: string }) {
  const face = faceOf(project, useContext(Faces));
  return (
    <span aria-hidden="true" title={project} style={{ "--hue": face.hue } as CSSProperties} className="project-chip shrink-0 rounded-[4px] px-[5px] py-0.5 text-[10px] leading-[13px] font-semibold">
      {face.letters}
    </span>
  );
}

function Title({ terminal, children }: { terminal?: string; children: ReactNode }) {
  const look = "mt-1.5 line-clamp-2 text-[12px] leading-[15px] text-(--set-text)";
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
  const phone = usePhone();
  if (phone)
    return (
      <section aria-labelledby="on-this-machine">
        <PhoneHeading id="on-this-machine">On this machine</PhoneHeading>
        <ul className={phoneCard}>
          {work.length === 0 && <li className={`${phoneRow} min-h-[54px] ${phoneSub}`}>Nothing is running here.</li>}
          {work.map((w) => (
            <li key={w.key} className={`${phoneRow} min-h-[69px] items-start! py-3`}>
              <span className="min-w-0 flex-1">
                <span className="flex items-center gap-2">
                  <span className={`min-w-0 truncate ${phoneLabel}`}>{w.what}</span>
                  <Chip project={w.project} />
                </span>
                {w.terminal ? (
                  <Link to="/terminals/$terminalId" params={{ terminalId: w.terminal }} className={`mt-[7px] line-clamp-2 ${phoneSub} ${phoneOverlay}`}>
                    {w.title}
                  </Link>
                ) : (
                  <span className={`mt-[7px] line-clamp-2 ${phoneSub}`}>{w.title}</span>
                )}
              </span>
              {w.aside && <span className={`mt-px ${phoneValue} ${w.held ? "text-(--set-err)!" : ""}`}>{w.held ? `${w.aside[0]?.toUpperCase()}${w.aside.slice(1)}` : w.aside.replace(/m$/, " min")}</span>}
            </li>
          ))}
        </ul>
        <Link to="/machines" className={phoneButton}>
          Open Machines view
        </Link>
      </section>
    );
  return (
    <section aria-labelledby="on-this-machine" className={`self-start p-4 ${machineCard}`}>
      <header className="flex items-center justify-between gap-3 font-flow-mono text-[11px] leading-[14px] text-(--set-muted)">
        <h3 id="on-this-machine" className="text-[10px] tracking-[1.5px] uppercase">
          On this machine
        </h3>
        <span>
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
            <li key={w.key} className="border-b border-(--set-border) pt-[11px] pb-2.5 first:pt-3">
              <div className="flex items-center gap-1.5 font-flow-mono text-[11px] leading-[15px] text-(--set-muted)">
                <Chip project={w.project} />
                <span className="min-w-0 truncate pt-px">{w.what}</span>
                {w.aside && <span className={`ml-auto shrink-0 pt-px ${w.held ? "text-(--set-err)" : ""}`}>{w.aside}</span>}
              </div>
              <Title terminal={w.terminal}>{w.title}</Title>
              {w.used !== undefined && (
                <span aria-hidden data-testid={w.held ? "held-run-time" : undefined} className="mt-1.5 block h-[3px] overflow-hidden rounded-[2px] bg-(--set-raised)">
                  <span className={`block h-full rounded-[2px] ${w.held ? "bg-(--set-err)" : "bg-(--set-accent)"}`} style={{ width: `${w.used * 100}%` }} />
                </span>
              )}
            </li>
          ))}
        </ul>
      )}
      <Link to="/machines" className="mt-[11px] block w-fit text-[12px] leading-[15px] text-(--set-muted) hover:text-(--set-text) hover:underline">
        Open in Machines view →
      </Link>
    </section>
  );
}
