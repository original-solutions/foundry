import type { ReactNode } from "react";
import type { FactoryStatus, MachineHeld, SharedSettings } from "../api";
import { readyBlocked, upNext } from "../factory";
import { NO_RUN_SLOT } from "../generated/limits";
import type { MachineView } from "../fleet";
import type { PoolMode } from "../generated/wire";
import { claimsPaused, poolState, poolSuffix, poolWords } from "../SettingsFactoryStatus";
import { slotCounts } from "../slots";
import { toggleMachine, useFlowFilter } from "./filter";

const shortName = (name: string): string => name.split("-").filter((part) => part !== "foundry")[0] ?? name;

export const stripLabel = (name: string, fleet: string[]): string => {
  const short = shortName(name);
  return fleet.some((other) => other !== name && shortName(other) === short) ? name : short;
};

function readyParts(statuses: FactoryStatus[]): string[] {
  const ready = statuses.flatMap(upNext);
  const blocked = ready.filter(readyBlocked).length;
  const starting = ready.filter((entry) => !readyBlocked(entry) && entry.reason === NO_RUN_SLOT).length;
  const held = ready.length - blocked - starting;
  return [starting > 0 && `${starting} start as slots free`, held > 0 && `${held} held back`, blocked > 0 && `${blocked} wait on other issues`].filter((part): part is string => typeof part === "string");
}

function pauseParts(settings: SharedSettings, paused: boolean): string[] {
  if (paused) return ["claims paused"];
  const names = settings.projects.filter((project) => claimsPaused(settings, project.id, settings.project_factory?.[project.id])).map((project) => project.name);
  return names.length > 0 ? [`claims paused in ${names.join(", ")}`] : [];
}

function poolParts(statuses: FactoryStatus[], mode: PoolMode | undefined): string[] {
  const lines = statuses.flatMap((status) => (status.pool ? [status.pool] : []));
  const pool = lines.find((line) => poolState(line) === "spent") ?? lines.find((line) => poolState(line) === "no_accounts");
  if (!pool) return [];
  const state = poolState(pool);
  return [`model pool ${poolWords(state, pool)}${mode === undefined ? "" : poolSuffix(state, mode)}`];
}

function Bars({ n }: { n: number }) {
  return (
    <span className="flex gap-0.5">
      {Array.from({ length: n }, (_, i) => (
        <span key={i} data-slot-bar aria-hidden className="h-3 w-1.5 rounded-[1px] bg-(--flow-accent)" />
      ))}
    </span>
  );
}

function Meter({ taken, max }: { taken: number; max: number }) {
  return (
    <span data-slot-meter aria-hidden className="flex flex-1 items-center gap-0.5 md:hidden">
      {Array.from({ length: max }, (_, i) => (
        <span key={i} className={`h-2.5 flex-1 rounded-[1px] ${i < taken ? "bg-(--flow-accent)" : "bg-(--flow-raised)"}`} />
      ))}
    </span>
  );
}

const bars = (n: number) => (n > 0 ? <Bars n={n} /> : null);

export function SlotsStrip({
  factory,
  machines,
  held,
  settings,
  max,
  paused,
  pool,
  filter,
}: {
  factory: Record<string, FactoryStatus> | undefined;
  machines: MachineView[];
  held: Record<string, MachineHeld>;
  settings: SharedSettings;
  max: number | undefined;
  paused: boolean;
  pool: PoolMode | undefined;
  filter?: ReactNode;
}) {
  const statuses = Object.values(factory ?? {});
  const holding = statuses.flatMap((status) => status.runs).filter((run) => run.holds_slot);
  const taken = slotCounts(statuses).runs;
  const qualifier = [...readyParts(statuses), ...pauseParts(settings, paused), ...poolParts(statuses, pool)].join(" · ");
  const vims = Object.values(settings.project_host ?? {}).some((host) => host?.on === true);
  const chosen = useFlowFilter().machine;
  const names = machines.map((m) => m.name);
  return (
    <section aria-label="Slots" className="flex min-h-12 shrink-0 flex-wrap items-center justify-between gap-x-6 gap-y-2 border-b border-(--flow-border) px-6 py-[9.5px] font-flow leading-[normal] max-md:min-h-0 max-md:flex-nowrap max-md:px-4 max-md:py-[11px]">
      <div className="flex items-center gap-3 max-md:flex-1 max-md:gap-2.5">
        <span className={`font-flow-mono text-[10px] tracking-[1.5px] text-(--flow-muted)`}>SLOTS</span>
        <span className={`font-flow-mono text-xl leading-5 font-medium max-md:text-[15px] max-md:leading-[normal] ${max !== undefined && taken === max ? "text-(--flow-warn)" : "text-(--flow-text)"}`}>
          {max === undefined ? `${taken}` : `${taken}/${max}`}
        </span>
        {qualifier && <span className="text-xs leading-[normal] text-(--flow-dim) max-md:hidden">{qualifier}</span>}
        {max !== undefined && <Meter taken={taken} max={max} />}
      </div>
      <div className="flex flex-wrap items-center gap-x-3.5 gap-y-2 max-md:hidden">
        <ul aria-label="Machines" className="flex flex-wrap items-center gap-3.5 max-md:hidden">
          {machines.map((m) => {
            const off = m.status === "offline";
            const limited = m.limits?.max_sessions === 0;
            const stopped = !off && ((held[m.id]?.logins.length ?? 0) === 0 || limited);
            const why = off
              ? `${m.name} is offline`
              : !stopped
                ? m.name
                : limited
                  ? `${m.name} is paused: its session limit is 0.`
                  : `${m.name} is paused for the factory: it holds no GitHub login. Tasks you start still run here.`;
            return (
              <li key={m.id} className="flex items-center gap-1.25" title={why}>
                <button
                  type="button"
                  aria-label={`Filter by ${m.name}`}
                  aria-pressed={chosen === m.id}
                  onClick={() => toggleMachine(m.id)}
                  className="flex cursor-pointer items-center gap-1.25"
                >
                  <span className={`font-flow-mono text-[10px] ${chosen === m.id ? "text-(--flow-text)" : "text-(--flow-dim)"}`}>{stripLabel(m.name, names)}</span>
                  {bars(holding.filter((run) => run.machine === m.id && !run.host).length)}
                  {(off || stopped) && <span className={`font-flow-mono text-[10px] text-(--flow-dim)`}>{off ? "offline" : "paused"}</span>}
                </button>
              </li>
            );
          })}
          {vims && (
            <li className="flex items-center gap-1.25">
              <span className={`font-flow-mono text-[10px] text-(--flow-dim)`}>vims</span>
              <Bars n={holding.filter((run) => run.host).length} />
            </li>
          )}
        </ul>
        {filter}
      </div>
    </section>
  );
}
