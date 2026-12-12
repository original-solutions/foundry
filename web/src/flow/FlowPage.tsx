import "./flow.css";
import { useNavigate } from "@tanstack/react-router";
import { type MouseEvent, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { FactoryStatus, MachineHeld, ManualWorkspace, SharedSettings } from "../api";
import { Composer, showsLaunchpad, useCreateWorkspace } from "../Composer";
import { useFactoryOverview } from "../factory";
import type { MachineView } from "../fleet";
import { useFleetView } from "../FleetView";
import { Launchpad } from "../Launchpad";
import { useShell } from "../pages";
import { FlowCard } from "./FlowCard";
import { FlowColumn } from "./FlowColumn";
import { FlowPeek } from "./FlowPeek";
import { type Column, COLUMNS, type FlowCard as Placed, headers } from "./place";
import { useNow } from "../StepsPanel";
import { SlotsStrip } from "./SlotsStrip";
import { useFlowAttention } from "./attention";
import { useFlowBoard } from "./useFlowBoard";
import { typing } from "../shortcut";

const LOOK: Record<Column, { name: string; label: string; dot: string; shown?: number }> = {
  need: { name: "Need you", label: "NEED YOU", dot: "bg-(--flow-accent)" },
  next: { name: "Up next", label: "UP NEXT", dot: "bg-(--flow-muted)", shown: 5 },
  building: { name: "Building", label: "BUILDING", dot: "bg-(--flow-accent)", shown: 6 },
  gate: { name: "Gate", label: "GATE", dot: "bg-(--flow-warn)" },
  merge: { name: "Ready for merge", label: "READY FOR MERGE", dot: "bg-(--flow-ok)" },
};

const hasPeek = (card: Placed) => card.kind === "run" || card.kind === "manual";

const leadOf = (card: Placed) => card.lead?.terminal ?? card.terminals[0]?.terminal;

function boardKey(event: KeyboardEvent): boolean {
  if (event.metaKey || event.ctrlKey || event.altKey || typing(event.target)) return false;
  const target = event.target instanceof Element ? event.target : null;
  if (target?.closest("[role=dialog]")) return false;
  if ((event.key === " " || event.key === "Enter") && target?.closest("a, button, summary, [role=button], [role=menuitem], [role=link]")) return false;
  return true;
}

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
  const navigate = useNavigate();
  const [opened, setOpened] = useState<ReadonlySet<Column>>(new Set());
  const [chosen, setChosen] = useState<string>();
  const [peekOpen, setPeekOpen] = useState(false);
  const cut = (id: Column) => {
    const cards = board.columns[id];
    const shown = LOOK[id].shown;
    return shown === undefined || opened.has(id) ? cards : cards.slice(0, shown);
  };
  const order = launchpad ? [] : COLUMNS.flatMap(cut);
  const selected = chosen === undefined ? undefined : COLUMNS.flatMap((id) => board.columns[id]).find((c) => c.key === chosen);
  if (chosen !== undefined && selected === undefined) {
    setChosen(undefined);
    setPeekOpen(false);
  }
  const openLead = useCallback(
    (card: Placed) => {
      const lead = leadOf(card);
      if (lead !== undefined) void navigate({ to: "/terminals/$terminalId", params: { terminalId: lead } });
    },
    [navigate],
  );
  const pick = (card: Placed, event: MouseEvent) => {
    if (event.metaKey || event.ctrlKey) {
      openLead(card);
      return;
    }
    if (card.kind === "ready") {
      if (card.issueUrl) window.open(card.issueUrl, "_blank", "noopener,noreferrer");
      return;
    }
    if (!hasPeek(card)) return;
    setChosen(card.key);
    setPeekOpen(true);
  };
  const latest = useLatest({ order, selected, openLead });
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (!boardKey(event)) return;
      const { order, selected, openLead } = latest.current;
      if (event.key === " ") {
        if (selected === undefined) return;
        event.preventDefault();
        if (hasPeek(selected)) setPeekOpen((open) => !open);
        return;
      }
      if (event.key === "Enter") {
        if (selected === undefined) return;
        event.preventDefault();
        openLead(selected);
        return;
      }
      const step = event.key === "j" || event.key === "J" ? 1 : event.key === "k" || event.key === "K" ? -1 : 0;
      if (step === 0 || order.length === 0) return;
      event.preventDefault();
      const at = selected === undefined ? -1 : order.findIndex((c) => c.key === selected.key);
      const next = at < 0 ? order[0] : order[Math.min(Math.max(at + step, 0), order.length - 1)];
      setChosen(next.key);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [latest]);
  const closePeek = useCallback(() => setPeekOpen(false), []);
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
        open={opened.has(id)}
        onOpen={() => setOpened((was) => new Set(was).add(id))}
        notice={<Notice text={(id === "next" && overview.isError && "Could not read the factory") || (id === "need" && attentionError !== null && "Could not read what needs you") || undefined} />}
      >
        {cards.map((card) => (
          <FlowCard
            key={card.key}
            card={card}
            now={now}
            projects={settings.projects}
            machines={machines}
            typical={card.project === undefined ? undefined : factory?.[card.project]?.typical_minutes}
            selected={card.key === selected?.key}
            onPick={(event) => pick(card, event)}
          />
        ))}
      </FlowColumn>
    );
  };
  return (
    <div className="absolute inset-0 bg-(--flow-bg) font-flow text-(--flow-text)">
      <div className="absolute inset-0 overflow-y-auto">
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
      {peekOpen && selected && hasPeek(selected) && <FlowPeek key={selected.key} card={selected} projects={settings.projects} machines={machines} here={here} onClose={closePeek} />}
    </div>
  );
}

function useLatest<T>(value: T) {
  const ref = useRef(value);
  useLayoutEffect(() => {
    ref.current = value;
  });
  return ref;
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
