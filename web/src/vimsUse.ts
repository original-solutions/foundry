import type { FactoryStatus, HostSession, IssueKey, ManualWorkspace, RunHost, SharedSettings } from "./api";
import { runParts } from "./factory";
import { newestHostSessions } from "./fleet";

type OnHost = NonNullable<RunHost["workspaces"]>[number];
export type Power = OnHost["power"];

interface Pooled {
  key: string;
  project: string;
  issue: IssueKey | undefined;
  on: OnHost;
}

interface Wait {
  key: string;
  what: string;
  why: string;
}

const counts = (power: Power) => power === "running" || power === "unknown";

export const vimsProjects = (settings: SharedSettings) =>
  Object.entries(settings.project_host ?? {})
    .filter(([, host]) => host?.on)
    .map(([id]) => id);

export const vimsRunProjects = (settings: SharedSettings) =>
  Object.entries(settings.project_host ?? {})
    .filter(([id, host]) => settings.projects.some((p) => p.id === id) && (host?.on || settings.project_factory?.[id]?.on))
    .map(([id]) => id);

export function uncounted(statuses: Record<string, FactoryStatus>, settings: SharedSettings, unsized: string[], projects = vimsProjects(settings)): string[] {
  const projectName = (id: string) => settings.projects.find((p) => p.id === id)?.name ?? id;
  const unheard = projects.filter((id) => !statuses[id]).map(projectName);
  const unheld = projects.filter((id) => statuses[id] && !statuses[id].holds).map(projectName);
  const unlisted = projects.filter((id) => statuses[id]?.holds && statuses[id].runs_unlisted).map(projectName);
  const its = (names: string[]) => (names.length === 1 ? "its" : "their");
  return [
    ...(unheard.length > 0 ? [`No status yet from ${unheard.join(", ")}, so ${its(unheard)} workspaces are not counted`] : []),
    ...(unheld.length > 0 ? [`No lease holder heard from for ${unheld.join(", ")}, so ${its(unheld)} workspaces are not counted`] : []),
    ...(unlisted.length > 0 ? [`Runs not listed yet for ${unlisted.join(", ")}, so some of ${its(unlisted)} workspaces may not be counted`] : []),
    ...(unsized.length > 0 ? [`No vCPU known for ${unsized.join(", ")}, so ${unsized.length === 1 ? "it is" : "they are"} not counted`] : []),
  ];
}

export function pooled(statuses: Record<string, FactoryStatus>, manual: ManualWorkspace[], hostSessions: HostSession[] = []) {
  const workspaces: Pooled[] = [];
  const waits: Wait[] = [];
  const seen = new Set<string>();
  let sessions = 0;
  let unreachable = false;
  const add = (project: string, on: OnHost, issue?: IssueKey) => {
    const key = `${project}:${on.name}`;
    if (seen.has(key)) return;
    seen.add(key);
    workspaces.push({ key, project, issue, on });
  };
  for (const status of Object.values(statuses)) {
    const project = status.project;
    for (const run of status.runs) {
      if (run.host?.kind !== "vims") continue;
      sessions += run.sessions.length;
      unreachable ||= run.host.unreachable;
      for (const on of run.host.workspaces ?? []) add(project, on, runParts(run)?.issue);
      if (run.host.waits_on) waits.push({ key: `${project}:run:${run.run}`, what: run.title, why: run.host.waits_on });
    }
    for (const item of status.to_remove ?? []) {
      if (item.kind !== "vims") continue;
      if (item.on_host) add(project, item.on_host, runParts(item)?.issue);
      if (item.waits_on) waits.push({ key: `${project}:remove:${item.run}:${item.name}`, what: item.name, why: item.waits_on });
    }
  }
  for (const s of newestHostSessions(hostSessions)) if (s.task.kind === "manual" && manual.some((made) => !made.removed && made.workspace === s.workspace)) sessions += 1;
  for (const made of manual) {
    if (made.removed) continue;
    add(made.project, { name: made.name, role: "manual", vcpu: made.vcpu, power: made.power, created: made.created });
  }
  const running = workspaces.filter((w) => counts(w.on.power));
  const inUse = running.reduce((sum, w) => sum + (w.on.vcpu ?? 0), 0);
  const unsized = running.filter((w) => w.on.vcpu === undefined).map((w) => w.on.name);
  return { workspaces, running, waits, sessions, inUse, unsized, unreachable };
}
