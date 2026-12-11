import "./flow.css";
import type { FactoryStatus, MachineHeld, ManualWorkspace, SharedSettings } from "../api";
import { Composer, showsLaunchpad, useCreateWorkspace } from "../Composer";
import { useFactoryOverview } from "../factory";
import type { MachineView } from "../fleet";
import { useFleetView } from "../FleetView";
import { Launchpad } from "../Launchpad";
import { useShell } from "../pages";
import { FlowCard } from "./FlowCard";
import { FlowColumn } from "./FlowColumn";
import { type Column, COLUMNS, type FlowCard as Placed, headers } from "./place";
import { useNow } from "../StepsPanel";
import { SlotsStrip } from "./SlotsStrip";
import { useFlowAttention } from "./attention";
import { useFlowBoard } from "./useFlowBoard";

const LOOK: Record<Column, { name: string; label: string; dot: string; shown?: number }> = {
  need: { name: "Need you", label: "NEED YOU", dot: "bg-(--flow-accent)" },
  next: { name: "Up next", label: "UP NEXT", dot: "bg-(--flow-muted)", shown: 5 },
  building: { name: "Building", label: "BUILDING", dot: "bg-(--flow-accent)", shown: 6 },
  gate: { name: "Gate", label: "GATE", dot: "bg-(--flow-warn)" },
  merge: { name: "Ready for merge", label: "READY FOR MERGE", dot: "bg-(--flow-ok)" },
};

function moreText(column: Column, hidden: Placed[]): string | undefined {
  if (column === "building") return `${hidden.length} more building`;
  if (column !== "next") return undefined;
  const blocked = hidden.filter((c) => c.blocked).length;
  const ready = hidden.length - blocked;
  return [ready > 0 && `${ready} more ready`, blocked > 0 && `${blocked} blocked`].filter(Boolean).join(" · ");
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
  hostWorkspaces: ManualWorkspace[] | undefined;
  onCreated: (session: string, warning: string | null) => void;
  onMenu: () => void;
}) {
  const overview = useFactoryOverview(factory, settings.seq);
  const launch = useCreateWorkspace();
  const firstLaunch = useCreateWorkspace();
  const workspaces = machines.flatMap((m) => m.workspaces);
  const launchpad = showsLaunchpad({ workspaces, hostWorkspaces, factory }, firstLaunch, (s) => s.runs.length > 0 || s.held_up.length > 0 || s.ready.length > 0);
  const mine = here ? held[here] : undefined;
  const board = useFlowBoard();
  const attentionError = useFlowAttention().error;
  const now = useNow(30_000);
  const header = headers(board, now, overview.data?.settings.max_gates);
  const column = (id: Column) => {
    const look = LOOK[id];
    const cards = board.columns[id];
    return (
      <FlowColumn
        key={id}
        name={look.name}
        label={look.label}
        dot={look.dot}
        need={id === "need"}
        header={header[id]}
        shown={look.shown}
        more={look.shown === undefined ? undefined : moreText(id, cards.slice(look.shown))}
        notice={<Notice text={(id === "next" && overview.isError && "Could not read the factory") || (id === "need" && attentionError !== null && "Could not read what needs you") || undefined} />}
      >
        {cards.map((card) => (
          <FlowCard key={card.key} card={card} now={now} projects={settings.projects} machines={machines} typical={card.project === undefined ? undefined : factory?.[card.project]?.typical_minutes} />
        ))}
      </FlowColumn>
    );
  };
  return (
    <div className="absolute inset-0 overflow-y-auto bg-(--flow-bg) font-flow text-(--flow-text)">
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
            {COLUMNS.map(column)}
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
      hostWorkspaces={state.hostWorkspaces}
      onCreated={started}
      onMenu={openJump}
    />
  );
}

function Notice({ text }: { text: string | undefined }) {
  return text === undefined ? null : <p className="px-0.5 pt-3 text-xs text-(--flow-err)">{text}</p>;
}
