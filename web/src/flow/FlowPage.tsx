import "./flow.css";
import type { ReactNode } from "react";
import type { FactoryStatus, MachineHeld, SharedSettings } from "../api";
import { Composer, useCreateWorkspace } from "../Composer";
import { useFactoryOverview } from "../factory";
import type { MachineView } from "../fleet";
import { useFleetView } from "../FleetView";
import { Launchpad } from "../Launchpad";
import { useShell } from "../pages";
import { SlotsStrip } from "./SlotsStrip";

const mono = "font-['JetBrains_Mono']";

function Column({ label, dot, need = false, count, qualifier, children }: { label: string; dot: string; need?: boolean; count?: ReactNode; qualifier?: ReactNode; children?: ReactNode }) {
  return (
    <section aria-label={label} className={`flex min-w-0 flex-col ${need ? "rounded-[10px] border border-(--flow-accent-line) bg-(--flow-accent-wash) p-2.5" : ""}`}>
      <div className={`flex flex-col gap-2 ${need ? "px-0.5 pt-0.5 pb-2.5" : "border-b border-(--flow-border) px-0.5 pt-3 pb-2.5"}`}>
        <div className="flex items-center gap-1.75">
          <span aria-hidden className={`size-1.5 rounded-full ${dot}`} />
          <h2 className={`${mono} text-[10px] font-normal tracking-[1.5px] text-(--flow-muted)`}>{label}</h2>
        </div>
        <div className="flex min-h-9 items-end gap-2.5">
          <span className={`${mono} text-[30px] leading-none font-medium text-(--flow-text)`}>{count}</span>
          <span className="text-xs text-(--flow-dim)">{qualifier}</span>
        </div>
      </div>
      {children}
    </section>
  );
}

export function FlowPage({
  factory,
  machines,
  held,
  here,
  settings,
  hostWorkspaces,
  onCreated,
  onMenu,
}: {
  factory: Record<string, FactoryStatus> | undefined;
  machines: MachineView[];
  held: Record<string, MachineHeld>;
  here: string | undefined;
  settings: SharedSettings;
  hostWorkspaces: boolean;
  onCreated: (session: string, warning: string | null) => void;
  onMenu: () => void;
}) {
  const overview = useFactoryOverview(factory, settings.seq);
  const launch = useCreateWorkspace();
  const firstLaunch = useCreateWorkspace();
  const workspaces = machines.flatMap((m) => m.workspaces);
  const statuses = Object.values(factory ?? {});
  const empty = workspaces.length === 0 && !hostWorkspaces && !statuses.some((s) => s.runs.length > 0 || s.held_up.length > 0 || s.ready.length > 0);
  const launchpad = empty || firstLaunch.create.isPending || (firstLaunch.made && firstLaunch.create.isError);
  const mine = here ? held[here] : undefined;
  return (
    <div className="absolute inset-0 overflow-y-auto bg-(--flow-bg) font-[Inter] text-(--flow-text)">
      <div className="flex min-h-full flex-col">
        <SlotsStrip factory={factory} machines={machines} held={held} settings={settings} max={overview.data?.settings.max_runs} paused={overview.data?.settings.paused ?? false} />
        <div className="px-6 pt-4.5">
          <Composer
            mode="bar"
            look="flow"
            id="flow-task"
            projects={settings.projects}
            workspaces={workspaces}
            settings={settings}
            held={mine}
            launch={launch}
            onCreated={onCreated}
            doneLabel="Clear"
          />
        </div>
        {launchpad ? (
          <div className="relative min-h-80 flex-1">
            <Launchpad projects={settings.projects} workspaces={workspaces} launch={firstLaunch} onCreated={onCreated} onMenu={onMenu} settings={settings} held={mine} />
          </div>
        ) : (
          <div className="grid grid-cols-1 gap-3.5 px-6 pt-4.5 pb-6 md:grid-cols-5">
            <Column label="NEED YOU" dot="bg-(--flow-accent)" need />
            <Column label="UP NEXT" dot="bg-(--flow-muted)">
              {overview.isError && <p className="px-0.5 pt-3 text-xs text-(--flow-err)">Could not read the factory</p>}
            </Column>
            <Column label="BUILDING" dot="bg-(--flow-accent)" />
            <Column label="GATE" dot="bg-(--flow-warn)" />
            <Column label="READY FOR MERGE" dot="bg-(--flow-ok)" />
          </div>
        )}
      </div>
    </div>
  );
}

export function FlowRoute() {
  const { state, machines, here } = useFleetView();
  const { started, openJump } = useShell();
  if (!state.synced) return null;
  return (
    <FlowPage
      factory={state.factory}
      machines={machines}
      held={state.held}
      here={here}
      settings={state.settings}
      hostWorkspaces={(state.hostWorkspaces ?? []).some((w) => !w.removed)}
      onCreated={started}
      onMenu={openJump}
    />
  );
}
