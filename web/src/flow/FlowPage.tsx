import "./flow.css";
import { useNavigate, useSearch } from "@tanstack/react-router";
import { type MouseEvent, useCallback, useEffect, useEffectEvent, useState } from "react";
import type { FactoryOverview, FactoryStatus, MachineHeld, ManualWorkspace, PoolMode, SharedSettings } from "../api";
import { Composer, showsLaunchpad, useCreateWorkspace } from "../Composer";
import { useFactoryOverview } from "../factory";
import type { MachineView } from "../fleet";
import { useFleetView } from "../FleetView";
import { Launchpad } from "../Launchpad";
import { useShell } from "../pages";
import { BlockedRow, BlockedView } from "./BlockedView";
import { FlowCard, leadOf } from "./FlowCard";
import { FlowColumn } from "./FlowColumn";
import { FlowPeek } from "./FlowPeek";
import { type Column, COLUMNS, type FlowCard as Placed, headers } from "./place";
import { useNow } from "../StepsPanel";
import { MD, useMediaQuery } from "../media";
import { SlotsStrip } from "./SlotsStrip";
import { StageStrip } from "./StageStrip";
import { useFlowAttention } from "./attention";
import { useFlowBoard } from "./useFlowBoard";
import { typing } from "../shortcut";

const LOOK: Record<Column, { name: string; label: string; dot: string; tone?: string; shown?: number }> = {
  need: { name: "Need you", label: "NEED YOU", dot: "bg-(--flow-accent)", tone: "text-(--flow-accent)" },
  next: { name: "Up next", label: "UP NEXT", dot: "bg-(--flow-muted)", shown: 5 },
  building: { name: "Building", label: "BUILDING", dot: "bg-(--flow-accent)", shown: 6 },
  gate: { name: "Gate", label: "GATE", dot: "bg-(--flow-warn)" },
  merge: { name: "Ready for merge", label: "READY FOR MERGE", dot: "bg-(--flow-ok)", tone: "text-(--flow-ok)" },
};

const PHONE_ORDER: Column[] = ["need", "merge", "next", "building", "gate"];

export const COLUMN_NAMES = { need: LOOK.need.name, next: LOOK.next.name, building: LOOK.building.name, gate: LOOK.gate.name, merge: LOOK.merge.name } satisfies Record<Column, string>;

function poolMode(overview: FactoryOverview | undefined, settings: SharedSettings): PoolMode | undefined {
  const factory = overview?.settings ?? settings.factory;
  return factory && (factory.pool ?? "ignore");
}

const hasPeek = (card: Placed) => card.kind === "run" || card.kind === "manual";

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
  const phone = !useMediaQuery(MD, true);
  const [blockedOpen, setBlockedOpen] = useState(false);
  const blocked = board.columns.next.filter((c) => c.blocked);
  if (blockedOpen && (!phone || blocked.length === 0)) setBlockedOpen(false);
  const cut = (id: Column) => {
    const cards = board.columns[id];
    const shown = LOOK[id].shown;
    return shown === undefined || opened.has(id) ? cards : cards.slice(0, shown);
  };
  const order = launchpad ? [] : COLUMNS.flatMap(cut);
  const asked = useSearch({ from: "__root__", select: (s) => s.card });
  const [took, setTook] = useState<string>();
  if (asked !== took) {
    setTook(asked);
    const card = asked === undefined ? undefined : COLUMNS.flatMap((id) => board.columns[id]).find((c) => c.key === asked);
    if (card) {
      setChosen(card.key);
      setPeekOpen(hasPeek(card));
      setOpened((was) => new Set(was).add(card.column));
    }
  }
  useEffect(() => {
    if (asked !== undefined) void navigate({ to: ".", search: (s) => ({ ...s, card: undefined }), replace: true });
  }, [asked, navigate]);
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
  const onKey = useEffectEvent((event: KeyboardEvent) => {
    if (!boardKey(event)) return;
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
  });
  useEffect(() => {
    const listen = (event: KeyboardEvent) => onKey(event);
    window.addEventListener("keydown", listen);
    return () => window.removeEventListener("keydown", listen);
  }, []);
  const closePeek = useCallback(() => setPeekOpen(false), []);
  const noticeText = (id: Column) => (id === "next" && overview.isError && "Could not read the factory") || (id === "need" && attentionError !== null && "Could not read what needs you") || undefined;
  const phoneCards = (id: Column) => (id === "next" ? board.columns.next.filter((c) => !c.blocked) : board.columns[id]);
  const column = (id: Column, cards: Placed[] = board.columns[id]) => {
    const look = LOOK[id];
    return (
      <FlowColumn
        key={id}
        name={look.name}
        label={look.label}
        dot={look.dot}
        need={id === "need"}
        tone={look.tone}
        header={header[id]}
        shown={look.shown}
        more={look.shown === undefined ? undefined : moreText(id, cards.slice(look.shown))}
        open={opened.has(id)}
        onOpen={() => setOpened((was) => new Set(was).add(id))}
        notice={<Notice text={noticeText(id)} />}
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
          {blockedOpen ? (
            <BlockedView
              blocked={blocked}
              board={board}
              projects={settings.projects}
              names={COLUMN_NAMES}
              onBack={() => setBlockedOpen(false)}
              onOpen={(card) => {
                if (card.issueUrl) window.open(card.issueUrl, "_blank", "noopener,noreferrer");
              }}
            />
          ) : (
            <>
              <SlotsStrip factory={factory} machines={machines} held={held} settings={settings} max={overview.data?.settings.max_runs} paused={overview.data?.settings.paused ?? false} pool={poolMode(overview.data, settings)} />
              {phone && !launchpad && <StageStrip counts={{ need: header.need.count, next: header.next.count, building: header.building.count, gate: header.gate.count, merge: header.merge.count }} names={COLUMN_NAMES} />}
            </>
          )}
          <div className="px-6 pt-4.5 max-md:hidden">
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
          ) : blockedOpen ? null : phone ? (
            <div className="grid grid-cols-1 gap-[22px] px-4 pt-4 pb-7">
              {PHONE_ORDER.filter((id) => phoneCards(id).length > 0 || noticeText(id) !== undefined).map((id) => column(id, phoneCards(id)))}
              {blocked.length > 0 && <BlockedRow count={blocked.length} onOpen={() => setBlockedOpen(true)} />}
            </div>
          ) : (
            <div className="grid grid-cols-1 gap-3.5 px-6 pt-4.5 pb-6 md:grid-cols-5">
              {COLUMNS.map((id) => column(id))}
            </div>
          )}
        </div>
      </div>
      {peekOpen && selected && hasPeek(selected) && <FlowPeek key={selected.key} card={selected} projects={settings.projects} here={here} onClose={closePeek} />}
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
