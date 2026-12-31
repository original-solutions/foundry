import type { FactoryStatus, HostSession, ManualWorkspace, RunHost, SharedSettings } from "./api";
import { newestHostSessions } from "./fleet";
import { vimsSettings } from "./integrations";
import { plural } from "./labels";
import { heardAgo } from "./samples";

type OnHost = NonNullable<RunHost["workspaces"]>[number];
type Power = OnHost["power"];

interface Pooled {
  key: string;
  project: string;
  on: OnHost;
}

interface Wait {
  key: string;
  what: string;
  why: string;
}

const chip = "shrink-0 rounded-full px-2 py-px text-[11px] font-medium";

const powerTone: Record<Power, string> = {
  running: "bg-emerald-400/10 text-emerald-300",
  paused: "bg-neutral-800 text-neutral-300",
  asleep: "bg-sky-400/10 text-sky-300",
  stopped: "bg-red-400/10 text-red-300",
  unknown: "bg-neutral-800 text-neutral-400",
};

const counts = (power: Power) => power === "running" || power === "unknown";

const vimsProjects = (settings: SharedSettings) =>
  Object.entries(settings.project_host ?? {})
    .filter(([, host]) => host?.on)
    .map(([id]) => id);

export function uncounted(statuses: Record<string, FactoryStatus>, settings: SharedSettings) {
  const switchedOn = vimsProjects(settings);
  return {
    unheard: switchedOn.filter((id) => !statuses[id]),
    unheld: switchedOn.filter((id) => statuses[id] && !statuses[id].holds),
    unlisted: switchedOn.filter((id) => statuses[id]?.holds && statuses[id].runs_unlisted),
  };
}

export function pooled(statuses: Record<string, FactoryStatus>, manual: ManualWorkspace[], hostSessions: HostSession[]) {
  const workspaces: Pooled[] = [];
  const waits: Wait[] = [];
  const seen = new Set<string>();
  let sessions = 0;
  let unreachable = false;
  const add = (project: string, on: OnHost) => {
    const key = `${project}:${on.name}`;
    if (seen.has(key)) return;
    seen.add(key);
    workspaces.push({ key, project, on });
  };
  for (const status of Object.values(statuses)) {
    const project = status.project;
    for (const run of status.runs) {
      if (run.host?.kind !== "vims") continue;
      sessions += run.sessions.length;
      unreachable ||= run.host.unreachable;
      for (const on of run.host.workspaces ?? []) add(project, on);
      if (run.host.waits_on) waits.push({ key: `${project}:run:${run.run}`, what: run.title, why: run.host.waits_on });
    }
    for (const item of status.to_remove ?? []) {
      if (item.kind !== "vims") continue;
      if (item.on_host) add(project, item.on_host);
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
  return { workspaces, waits, sessions, inUse, unsized, unreachable };
}

export function VimsPool({
  statuses,
  settings,
  now,
  manual = [],
  sessions: hostSessions = [],
}: {
  statuses: Record<string, FactoryStatus> | undefined;
  settings: SharedSettings;
  now: number;
  manual?: ManualWorkspace[];
  sessions?: HostSession[];
}) {
  const switchedOn = vimsProjects(settings);
  const kept = manual.filter((made) => !made.removed);
  if (kept.length === 0 && (!statuses || switchedOn.length === 0)) return null;
  const heard = statuses ?? {};
  const limit = vimsSettings(settings.host).vcpu_limit;
  const { workspaces, waits, sessions, inUse, unsized, unreachable } = pooled(heard, kept, hostSessions);
  const full = inUse >= limit;
  const projectName = (id: string) => settings.projects.find((p) => p.id === id)?.name ?? id;
  const missing = statuses ? uncounted(statuses, settings) : { unheard: [], unheld: [], unlisted: [] };
  const unheard = missing.unheard.map(projectName);
  const unheld = missing.unheld.map(projectName);
  const unlisted = missing.unlisted.map(projectName);
  const partial = unheard.length > 0 || unheld.length > 0 || unlisted.length > 0 || unsized.length > 0 || unreachable;
  return (
    <article aria-label="Vims" className="relative flex flex-col overflow-hidden rounded-xl border border-neutral-800 bg-neutral-900/60">
      <header className="flex flex-wrap items-center gap-x-2 gap-y-1 px-4 pt-3.5">
        <h3 className="text-[15px] font-semibold text-neutral-100">Vims</h3>
        <span className="rounded-full bg-neutral-800 px-2 py-px text-[11px] font-medium text-neutral-300">Pool</span>
      </header>
      <div className="flex flex-wrap items-center gap-1.5 px-4 pt-2 text-xs">
        {full ? (
          <span className={`${chip} bg-amber-400/10 text-amber-300`}>Vims full</span>
        ) : (
          !partial && <span className={`${chip} bg-neutral-800 text-neutral-300`}>Vims has room</span>
        )}
        {unheard.length > 0 && (
          <span className="text-neutral-400">{`No status yet from ${unheard.join(", ")}, so ${unheard.length === 1 ? "its" : "their"} workspaces are not counted`}</span>
        )}
        {unheld.length > 0 && (
          <span className="text-neutral-400">{`No lease holder heard from for ${unheld.join(", ")}, so ${unheld.length === 1 ? "its" : "their"} workspaces are not counted`}</span>
        )}
        {unlisted.length > 0 && (
          <span className="text-neutral-400">{`Runs not listed yet for ${unlisted.join(", ")}, so some of ${unlisted.length === 1 ? "its" : "their"} workspaces may not be counted`}</span>
        )}
        {unsized.length > 0 && (
          <span className="text-neutral-400">{`No vCPU known for ${unsized.join(", ")}, so ${unsized.length === 1 ? "it is" : "they are"} not counted`}</span>
        )}
        {unreachable && <span className="text-neutral-400">Vims cannot be reached, so these counts may be out of date</span>}
      </div>
      <div className="flex flex-col gap-1.5 px-4 pt-4">
        <p className={`text-sm font-medium tabular-nums ${full ? "text-amber-300" : "text-neutral-200"}`}>{`${inUse} of ${limit} vCPU in use`}</p>
        <div
          role="meter"
          aria-label="vCPU in use"
          aria-valuenow={inUse}
          aria-valuemin={0}
          aria-valuemax={limit}
          className="h-1.5 overflow-hidden rounded-full bg-neutral-800"
        >
          <span className={`block h-full ${full ? "bg-amber-400" : "bg-emerald-400"}`} style={{ width: `${Math.min(100, limit > 0 ? (inUse / limit) * 100 : 100)}%` }} />
        </div>
      </div>
      {waits.length > 0 && (
        <ul aria-label="Waiting on Vims" className="mx-4 mt-3 flex flex-col gap-0.5 rounded-lg bg-amber-400/10 px-3 py-2 text-xs text-amber-300">
          {waits.map((wait) => (
            <li key={wait.key} className="truncate" title={`${wait.what}: ${wait.why}`}>
              {`${wait.what}: ${wait.why}`}
            </li>
          ))}
        </ul>
      )}
      {workspaces.length === 0 ? (
        <p className="mx-4 mt-4 mb-1 rounded-lg border border-dashed border-neutral-800 px-3 py-4 text-center text-xs text-neutral-500">No workspaces on Vims</p>
      ) : (
        <ul aria-label="Vims workspaces" className="mt-3 flex flex-col border-y border-neutral-800 text-xs">
          {workspaces.map(({ key, project, on }) => {
            const made = on.created ? heardAgo(Date.parse(on.created), now) : undefined;
            return (
              <li key={key} className="flex flex-wrap items-center gap-x-2 gap-y-0.5 border-t border-neutral-800 px-4 py-2 first:border-t-0">
                <span className="min-w-0 truncate font-mono text-neutral-200" title={on.name}>
                  {on.name}
                </span>
                <span className={`${chip} ml-auto ${powerTone[on.power]}`}>{on.power}</span>
                <span className="flex basis-full flex-wrap gap-x-1.5 text-neutral-500">
                  <span className="text-neutral-300">{projectName(project)}</span>
                  <span aria-hidden="true">·</span>
                  <span>{on.role}</span>
                  {on.vcpu !== undefined && (
                    <>
                      <span aria-hidden="true">·</span>
                      <span>{`${on.vcpu} vCPU`}</span>
                    </>
                  )}
                  {made && (
                    <>
                      <span aria-hidden="true">·</span>
                      <span>{`made ${made}`}</span>
                    </>
                  )}
                </span>
              </li>
            );
          })}
        </ul>
      )}
      <p className="mx-4 mt-2 mb-3 text-xs text-neutral-400">{`${plural(workspaces.length, "workspace")} · ${plural(sessions, "session")}`}</p>
    </article>
  );
}
