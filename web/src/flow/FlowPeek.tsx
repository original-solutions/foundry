import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { type ReactNode, useEffect, useRef, useState } from "react";
import type { LiveRun, Project } from "../api";
import { totals } from "../changes";
import { changesQuery, GLANCE_EVERY } from "../changesRead";
import { stepStage } from "../factory";
import { branchOf } from "../fleet";
import { useFleetView } from "../FleetView";
import { pollEvery } from "../poll";
import { typing } from "../shortcut";
import { useNow } from "../StepsPanel";
import { TerminalPane } from "../TerminalPane";
import { StopDialog } from "./CardMenu";
import { Head, leadOf, liveOf, rowLook, titleOf } from "./FlowCard";
import {
  LucideLoader,
  LucideMaximize2,
  LucideSquare,
  LucideSquareTerminal,
  LucideTerminal,
  LucideX,
} from "./icons";
import type { FlowCard as Placed, FlowTerminal } from "./place";
import type { MachineView } from "../fleet";

const onThis = (machine: MachineView | undefined, here: string | undefined) =>
  machine !== undefined && machine.id === here;

const relayed = (card: Placed, workspace: string) =>
  card.terminals.some(
    (t) =>
      t.kind === "session" && t.relay === true && t.workspace === workspace,
  );

const STAGES = ["Claimed", "Built", "Gate", "Merge"] as const;

type Stage = {
  name: (typeof STAGES)[number];
  state: "done" | "current" | "todo";
  time?: string;
};

const clock = (ms: number) => {
  const at = new Date(ms);
  return `${String(at.getHours()).padStart(2, "0")}:${String(at.getMinutes()).padStart(2, "0")}`;
};

function currentStage(card: Placed, live: LiveRun): number {
  if (live.gating === true || card.column === "gate") return 2;
  const stage = stepStage(live);
  if (stage === "review" || card.column === "merge") return 3;
  return stage === "triage" ? 0 : 1;
}

function stagesOf(card: Placed, live: LiveRun): Stage[] {
  const at = currentStage(card, live);
  const times = [live.claimed_at, live.built_at, live.gate_at, undefined];
  return STAGES.map((name, i) => {
    const state = i < at ? "done" : i === at ? "current" : "todo";
    if (state === "todo") return { name, state };
    if (name === "Gate" && state === "current")
      return { name, state, time: "now" };
    const ms = times[i];
    return { name, state, time: ms === undefined ? undefined : clock(ms) };
  });
}

function StageTrack({ stages }: { stages: Stage[] }) {
  return (
    <ol
      aria-label="Stages"
      className="flex items-center gap-2 font-flow-mono text-[11px]"
    >
      {stages.map((stage, i) => (
        <li
          key={stage.name}
          data-stage={stage.name}
          data-state={stage.state}
          className="flex min-w-0 flex-1 items-center gap-2 first:flex-none"
        >
          {i > 0 && (
            <span
              data-line
              aria-hidden
              className={`h-0 min-w-3 flex-1 border-t ${stage.state === "current" ? "border-dashed border-(--flow-warn)" : stage.state === "done" ? "border-(--flow-ok)" : "border-(--flow-border)"}`}
            />
          )}
          <span
            data-dot
            aria-hidden
            className={`size-2 shrink-0 rounded-full ${stage.state === "done" ? "bg-(--flow-ok)" : stage.state === "current" ? "bg-(--flow-warn)" : "border border-(--flow-dim)"}`}
          />
          <span
            className={
              stage.state === "todo"
                ? "text-(--flow-dim)"
                : "text-(--flow-text)"
            }
          >
            {stage.name}
          </span>
          {stage.time !== undefined && (
            <span data-time className="text-(--flow-dim)">
              {stage.time}
            </span>
          )}
        </li>
      ))}
    </ol>
  );
}

function RowIcon({ terminal }: { terminal: FlowTerminal }) {
  const look = "size-3.5";
  if (terminal.kind === "shell")
    return (
      <span data-icon="square-terminal" className="shrink-0">
        <LucideSquareTerminal className={look} />
      </span>
    );
  const busy = terminal.state === "working" || terminal.state === "starting";
  return (
    <span data-icon="loader" className="shrink-0">
      <LucideLoader className={busy ? `${look} animate-spin` : look} />
    </span>
  );
}

function TerminalRows({
  card,
  here,
  gating,
}: {
  card: Placed;
  here: string | undefined;
  gating: boolean;
}) {
  const now = useNow(30_000);
  const [open, setOpen] = useState(leadOf(card));
  return (
    <ul aria-label="Terminals" className="flex flex-col gap-1.5">
      {card.terminals.map((terminal) => {
        const look = rowLook(terminal, card, now);
        const expanded = terminal.terminal === open;
        const local = terminal.kind !== "session" || terminal.relay !== true;
        return (
          <li
            key={terminal.terminal}
            className={`overflow-hidden rounded-lg border ${expanded ? "border-(--flow-muted)" : "border-(--flow-border)"} bg-(--flow-card)`}
          >
            <button
              type="button"
              aria-expanded={expanded}
              onClick={() => setOpen(terminal.terminal)}
              className="flex w-full min-w-0 items-center gap-2.5 px-3 py-2 text-left text-[13px]"
            >
              <RowIcon terminal={terminal} />
              <span className={look.nameLook ?? "text-(--flow-text)"}>
                {look.name}
              </span>
              {look.model && (
                <span className="font-flow-mono text-[11px] text-(--flow-dim)">
                  {look.model}
                </span>
              )}
              <span className="ml-auto flex shrink-0 items-center gap-2">
                <span
                  data-dot
                  aria-hidden
                  className={`size-1.5 rounded-full ${look.dot}`}
                />
                <span className={look.labelLook}>{look.label}</span>
                {look.age && (
                  <span className="font-flow-mono text-[11px] text-(--flow-dim)">
                    {look.age}
                  </span>
                )}
              </span>
            </button>
            {expanded && (
              <div className="border-t border-(--flow-border)">
                <TerminalPane
                  id={terminal.terminal}
                  running={
                    terminal.kind === "shell"
                      ? terminal.state === "running"
                      : undefined
                  }
                  name={look.name}
                  command={terminal.kind === "shell"}
                  here={local && onThis(terminal.machine, here)}
                  workspace={
                    local && terminal.kind === "session"
                      ? terminal.workspace
                      : undefined
                  }
                  changesOf={local ? terminal.workspace : undefined}
                  look="flow"
                  readOnly={gating}
                />
                <div className="flex items-center gap-3 border-t border-(--flow-border) px-3 py-2 text-xs">
                  {gating && (
                    <span className="text-(--flow-warn)">
                      read-only while the gate runs
                    </span>
                  )}
                  <Link
                    to="/terminals/$terminalId"
                    params={{ terminalId: terminal.terminal }}
                    className="ml-auto flex items-center gap-1.5 rounded-md border border-(--flow-border) px-2.5 py-1 text-(--flow-text) hover:border-(--flow-muted)"
                  >
                    <span data-icon="terminal" aria-hidden>
                      <LucideTerminal className="size-3.5" />
                    </span>
                    Attach
                  </Link>
                </div>
              </div>
            )}
          </li>
        );
      })}
    </ul>
  );
}

function Changes({ workspace }: { workspace: string }) {
  const { data } = useQuery({
    ...changesQuery(workspace),
    refetchInterval: pollEvery(GLANCE_EVERY, true),
    retry: false,
  });
  if (!data) return null;
  const sum = totals(data);
  return (
    <section className="flex flex-col gap-1.5">
      <h3 className="font-flow-mono text-[10px] tracking-[1.5px] text-(--flow-muted)">
        CHANGES
      </h3>
      <p className="font-flow-mono text-xs text-(--flow-text)">
        {`+${sum.added} −${sum.removed} · ${sum.files} files`}
      </p>
    </section>
  );
}

function Section({ children }: { children: ReactNode }) {
  return (
    <div className="flex flex-col gap-3 border-b border-(--flow-border) px-5 py-4">
      {children}
    </div>
  );
}

export function FlowPeek({
  card,
  projects,
  here,
  onClose,
}: {
  card: Placed;
  projects: Project[];
  here: string | undefined;
  onClose: () => void;
}) {
  const panel = useRef<HTMLElement>(null);
  const { connected } = useFleetView();
  const [stopping, setStopping] = useState(false);
  const live = liveOf(card);
  const first = card.workspaces[0];
  const lead = leadOf(card);
  const stoppable =
    card.kind === "run" && live !== undefined && card.issue !== undefined;

  useEffect(() => {
    const inDialog = (target: EventTarget | null) =>
      target instanceof Element && target.closest("[role=dialog]") !== null;
    const onKey = (event: KeyboardEvent) => {
      if (
        event.key !== "Escape" ||
        event.defaultPrevented ||
        typing(event.target) ||
        inDialog(event.target) ||
        document.querySelector("[role=dialog]")
      )
        return;
      onClose();
    };
    const onKeyInside = (event: KeyboardEvent) => {
      if (
        event.key !== "Escape" ||
        !(event.target instanceof Node) ||
        !panel.current?.contains(event.target)
      )
        return;
      event.preventDefault();
      event.stopPropagation();
      onClose();
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("keydown", onKeyInside, true);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("keydown", onKeyInside, true);
    };
  }, [onClose]);

  const title = titleOf(card);
  return (
    <aside
      ref={panel}
      aria-label={`Peek at ${title}`}
      className="absolute inset-y-0 right-0 z-30 flex w-[540px] max-w-full flex-col overflow-y-auto border-l border-(--flow-border) bg-(--flow-bg) font-flow text-(--flow-text) shadow-2xl shadow-(color:--flow-shadow)"
    >
      <Section>
        <div className="flex items-center gap-2">
          <Head card={card} projects={projects} />
          <span className="ml-auto font-flow-mono text-[10px] text-(--flow-dim)">
            esc
          </span>
          <button
            type="button"
            aria-label="Close peek"
            title="Close (Esc)"
            onClick={onClose}
            className="grid size-6 place-items-center rounded-md hover:bg-(--flow-raised)"
          >
            <LucideX className="size-3.5" />
          </button>
        </div>
        <h2 className="font-flow text-[20px] leading-7 font-semibold text-(--flow-text)">
          {title}
        </h2>
        {card.kind === "run" && live && (
          <StageTrack stages={stagesOf(card, live)} />
        )}
      </Section>
      <Section>
        <div className="flex items-center gap-2 text-xs">
          <h3 className="font-flow-mono text-[10px] tracking-[1.5px] text-(--flow-muted)">
            Workspace
          </h3>
          {first && (
            <span className="min-w-0 truncate text-(--flow-dim)">
              {[
                `${card.terminals.length} sessions`,
                first.machine?.name,
                branchOf(first.workspace),
              ]
                .filter(Boolean)
                .join(" · ")}
            </span>
          )}
          {connected && (
            <span className="ml-auto flex items-center gap-1.5 text-(--flow-ok)">
              <span
                data-dot
                aria-hidden
                className="size-1.5 rounded-full bg-(--flow-ok)"
              />
              live
            </span>
          )}
        </div>
        {first ? (
          <TerminalRows
            card={card}
            here={here}
            gating={live?.gating === true}
          />
        ) : (
          <p className="text-xs text-(--flow-dim)">
            No workspace on this fleet
          </p>
        )}
      </Section>
      {first &&
        onThis(first.machine, here) &&
        !relayed(card, first.workspace.id) && (
          <div className="border-b border-(--flow-border) px-5 py-4">
            <Changes workspace={first.workspace.id} />
          </div>
        )}
      <div className="mt-auto flex items-center gap-2 px-5 py-4">
        {lead !== undefined && (
          <Link
            to="/terminals/$terminalId"
            params={{ terminalId: lead }}
            className="flex items-center gap-1.5 rounded-md bg-(--flow-accent) px-3 py-1.5 text-xs font-medium text-(--flow-on-accent)"
          >
            <LucideMaximize2 className="size-3.5" />
            Open workspace
          </Link>
        )}
        {stoppable && (
          <button
            type="button"
            onClick={() => setStopping(true)}
            className="flex items-center gap-1.5 rounded-md border border-(--flow-border) px-3 py-1.5 text-xs text-(--flow-text) hover:border-(--flow-muted)"
          >
            <LucideSquare className="size-3.5" />
            Stop
          </button>
        )}
        <span className="ml-auto font-flow-mono text-[10px] text-(--flow-dim)">
          space peek · ↵ open · J/K next card
        </span>
      </div>
      {stoppable && (
        <StopDialog card={card} open={stopping} onOpenChange={setStopping} />
      )}
    </aside>
  );
}
