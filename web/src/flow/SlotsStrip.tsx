import type { FactoryStatus, MachineHeld, SharedSettings } from "../api";
import { runParts } from "../factory";
import type { MachineView } from "../fleet";
import { slotCounts } from "../slots";

export const stripLabel = (name: string): string => name.split("-").filter((part) => part !== "foundry")[0] ?? name;

export function countedReady(factory: Record<string, FactoryStatus> | undefined) {
  return Object.values(factory ?? {}).flatMap((status) => {
    const taken = new Set([...status.runs, ...status.held_up].map((run) => runParts(run)?.issue).filter((issue) => issue !== undefined));
    return status.ready.filter((entry) => !taken.has(entry.issue));
  });
}

const mono = "font-['JetBrains_Mono']";

function Bars({ n }: { n: number }) {
  return (
    <span className="flex gap-0.5">
      {Array.from({ length: n }, (_, i) => (
        <span key={i} data-slot-bar aria-hidden className="h-3 w-1.5 rounded-[1px] bg-(--flow-accent)" />
      ))}
    </span>
  );
}

export function SlotsStrip({
  factory,
  machines,
  held,
  settings,
  max,
  paused,
}: {
  factory: Record<string, FactoryStatus> | undefined;
  machines: MachineView[];
  held: Record<string, MachineHeld>;
  settings: SharedSettings;
  max: number | undefined;
  paused: boolean;
}) {
  const statuses = Object.values(factory ?? {});
  const holding = statuses.flatMap((status) => status.runs).filter((run) => run.holds_slot);
  const taken = slotCounts(statuses).runs;
  const ready = countedReady(factory);
  const free = ready.filter((entry) => (entry.blocked_by ?? []).length === 0).length;
  const qualifier = [free > 0 && `${free} start as slots free`, ready.length - free > 0 && `${ready.length - free} wait on other issues`, paused && "claims paused"].filter(Boolean).join(" · ");
  const vims = Object.values(settings.project_host ?? {}).some((host) => host?.on === true);
  return (
    <section aria-label="Slots" className="flex min-h-12 shrink-0 flex-wrap items-center justify-between gap-x-6 gap-y-2 border-b border-(--flow-border) px-6 py-3.5 font-[Inter]">
      <div className="flex items-baseline gap-3">
        <span className={`${mono} text-[10px] tracking-[1.5px] text-(--flow-muted)`}>SLOTS</span>
        <span className={`${mono} text-xl font-medium ${max !== undefined && taken === max ? "text-(--flow-warn)" : "text-(--flow-text)"}`}>
          {max === undefined ? `${taken}` : `${taken}/${max}`}
        </span>
        {qualifier && <span className="text-xs text-(--flow-dim)">{qualifier}</span>}
      </div>
      <ul aria-label="Machines" className="flex flex-wrap items-center gap-3.5">
        {machines.map((m) => {
          const off = m.status === "offline";
          const stopped = !off && ((held[m.id]?.logins.length ?? 0) === 0 || m.limits?.max_sessions === 0);
          return (
            <li key={m.id} className="flex items-center gap-1.25" title={m.name}>
              <span className={`${mono} text-[10px] text-(--flow-dim)`}>{stripLabel(m.name)}</span>
              <Bars n={holding.filter((run) => run.machine === m.id && !run.host).length} />
              {(off || stopped) && <span className={`${mono} text-[10px] text-(--flow-dim)`}>{off ? "offline" : "paused"}</span>}
            </li>
          );
        })}
        {vims && (
          <li className="flex items-center gap-1.25">
            <span className={`${mono} text-[10px] text-(--flow-dim)`}>vims</span>
            <Bars n={holding.filter((run) => run.host).length} />
          </li>
        )}
      </ul>
    </section>
  );
}
