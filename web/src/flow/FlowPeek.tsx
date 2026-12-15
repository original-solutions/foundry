import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useRef, useState } from "react";
import type { LiveRun, Project } from "../api";
import { totals } from "../changes";
import { changesQuery, GLANCE_EVERY } from "../changesRead";
import { stepStage } from "../factory";
import { branchOf } from "../fleet";
import { plural } from "../labels";
import { useFleetView } from "../FleetView";
import { pollEvery } from "../poll";
import { useNow } from "../StepsPanel";
import { TerminalPane } from "../TerminalPane";
import { usePeekEscape } from "../usePeekEscape";
import { StopDialog } from "./CardMenu";
import { Head, leadOf, liveOf, MergeActions, rowLook, titleOf } from "./FlowCard";
import { LucideLoader, LucideMaximize2, LucideSquare, LucideSquareTerminal, LucideTerminal, LucideX } from "./icons";
import { NeedActions, needOf, TONE } from "./NeedYou";
import { type FlowCard as Placed, type FlowTerminal, stoppable } from "./place";
import type { MachineView } from "../fleet";

const onThis = (machine: MachineView | undefined, here: string | undefined) => machine !== undefined && machine.id === here;

const relayed = (card: Placed, workspace: string) => card.terminals.some((t) => t.kind === "session" && t.relay === true && t.workspace === workspace);

const STAGES = ["Claimed", "Built", "Gate", "Merge"] as const;

type Stage = { name: (typeof STAGES)[number]; state: "done" | "current" | "todo"; time?: string };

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
    if (name === "Gate" && state === "current") return { name, state, time: "now" };
    const ms = times[i];
    return { name, state, time: ms === undefined ? undefined : clock(ms) };
  });
}

function StageTrack({ stages }: { stages: Stage[] }) {
  return (
    <ol aria-label="Stages" className="flex items-center gap-1.5 text-[12px] leading-[normal]">
      {stages.map((stage, i) => (
        <li key={stage.name} data-stage={stage.name} data-state={stage.state} className="contents">
          {i > 0 && <span data-line aria-hidden className={`min-w-3 flex-1 ${stages[i - 1].state === "current" ? "h-0.5 border-t-2 border-dashed border-(--flow-warn)" : "h-px bg-(--flow-border)"}`} />}
          <span data-dot aria-hidden className={`size-2 shrink-0 rounded-full ${stage.state === "done" ? "bg-(--flow-ok)" : stage.state === "current" ? "bg-(--flow-warn)" : "outline-1 outline-offset-[-0.5px] outline-(--flow-dim) outline-solid"}`} />
          <span className={stage.state === "todo" ? "text-(--flow-dim)" : stage.state === "current" ? "font-semibold text-(--flow-text)" : "text-(--flow-text)"}>{stage.name}</span>
          {stage.time !== undefined && (
            <span data-time className="font-flow-mono text-[10px] text-(--flow-dim)">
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
  return (
    <span data-icon="loader" className="shrink-0">
      <LucideLoader className={look} />
    </span>
  );
}

function TerminalRows({ card, here, gating }: { card: Placed; here: string | undefined; gating: boolean }) {
  const now = useNow(30_000);
  const [chosen, setOpen] = useState<string>();
  const open = card.terminals.some((t) => t.terminal === chosen) ? chosen : leadOf(card);
  return (
    <ul aria-label="Terminals" className="flex w-full flex-col gap-2.5">
      {card.terminals.map((terminal) => {
        const look = rowLook(terminal, card, now);
        const expanded = terminal.terminal === open;
        const local = terminal.kind !== "session" || terminal.relay !== true;
        return (
          <li key={terminal.terminal} className="flex flex-col overflow-hidden rounded-lg bg-(--flow-card) outline-1 outline-offset-[-0.5px] outline-(--flow-accent-line) outline-solid">
            <button type="button" aria-expanded={expanded} onClick={() => setOpen(terminal.terminal)} className="flex w-full min-w-0 items-center gap-2.5 px-3 py-2.5 text-left leading-[normal]">
              <RowIcon terminal={terminal} />
              <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                <span className="flex items-center gap-2">
                  <span className="text-[13px] font-semibold text-(--flow-text)">{look.name}</span>
                  {look.model && <span className="font-flow-mono text-[10px] text-(--flow-dim)">{look.model}</span>}
                </span>
                <span className={`font-flow-mono text-[11px] ${look.labelLook}`}>{look.label}</span>
              </span>
              {look.age && <span className="shrink-0 font-flow-mono text-[11px] text-(--flow-muted)">{look.age}</span>}
            </button>
            {expanded && (
              <>
                <TerminalPane
                  id={terminal.terminal}
                  running={terminal.kind === "shell" ? terminal.state === "running" : undefined}
                  name={look.name}
                  command={terminal.kind === "shell"}
                  here={local && onThis(terminal.machine, here)}
                  workspace={local && terminal.kind === "session" ? terminal.workspace : undefined}
                  changesOf={local ? terminal.workspace : undefined}
                  look="flow"
                  readOnly={gating}
                />
                <div className="flex items-center gap-2 px-3 py-2 leading-[normal]">
                  <Link
                    to="/terminals/$terminalId"
                    params={{ terminalId: terminal.terminal }}
                    className="flex h-[30px] items-center gap-1.5 rounded-md px-2.5 text-[12px] font-semibold text-(--flow-text) outline-1 outline-offset-[-0.5px] outline-(--flow-border) outline-solid hover:outline-(--flow-muted)"
                  >
                    <span data-icon="terminal" aria-hidden>
                      <LucideTerminal className="size-[13px]" />
                    </span>
                    Attach
                  </Link>
                  {gating && <span className="ml-auto text-[11px] text-(--flow-dim)">read-only while the gate runs</span>}
                </div>
              </>
            )}
          </li>
        );
      })}
    </ul>
  );
}

function Changes({ workspace }: { workspace: string }) {
  const { data } = useQuery({ ...changesQuery(workspace), refetchInterval: pollEvery(GLANCE_EVERY, true), retry: false });
  if (!data) return null;
  const sum = totals(data);
  return (
    <dl className="flex w-full flex-col pt-1.5 leading-[normal]">
      <div className="flex items-start gap-3 border-b border-(--flow-border) px-0.5 py-[9px]">
        <dt className="w-24 shrink-0 text-[12px] text-(--flow-muted)">Changes</dt>
        <dd className="font-flow-mono text-[11px] text-(--flow-text)">{`+${sum.added} −${sum.removed} · ${plural(sum.files, "file")}`}</dd>
      </div>
    </dl>
  );
}

function NeedPart({ card }: { card: Placed }) {
  const need = needOf(card);
  return (
    <div data-need className="flex flex-col gap-1.5">
      {need && (
        <p data-reason className={`text-xs leading-[17px] break-words ${TONE[need.tone]}`}>
          {need.reason}
        </p>
      )}
      <NeedActions card={card} />
    </div>
  );
}

const BUTTON = "flex h-[30px] shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md px-2.5 text-[12px] font-semibold";

export function FlowPeek({ card, projects, here, onClose }: { card: Placed; projects: Project[]; here: string | undefined; onClose: (held: boolean) => void }) {
  const panel = useRef<HTMLElement>(null);
  const close = () => onClose(panel.current?.contains(document.activeElement) ?? false);
  const { connected } = useFleetView();
  const [stopping, setStopping] = useState(false);
  const live = liveOf(card);
  const first = card.workspaces[0];
  const lead = leadOf(card);

  usePeekEscape(panel, close);

  const title = titleOf(card);
  return (
    <aside
      ref={panel}
      aria-label={`Peek at ${title}`}
      className="absolute top-px bottom-0 right-0 z-30 flex w-[540px] max-w-full flex-col overflow-y-auto border-l border-(--flow-border) bg-(--flow-bg) font-flow text-(--flow-text) shadow-[-12px_0_40px_var(--flow-shadow)]"
    >
      <div className="flex flex-col gap-2.5 border-b border-(--flow-border) px-5 pt-[18px] pb-4">
        <div className="flex items-center gap-2 leading-[normal]">
          <Head card={card} projects={projects} peek />
          <span className="ml-auto font-flow-mono text-[10px] text-(--flow-dim)">esc</span>
          <button type="button" aria-label="Close peek" title="Close (Esc)" onClick={close} className="grid size-4 place-items-center rounded-sm text-(--flow-muted) hover:text-(--flow-text)">
            <LucideX className="size-4" />
          </button>
        </div>
        <h2 className="font-flow text-[20px] leading-[26px] font-semibold text-(--flow-text)">{title}</h2>
        {card.kind === "run" && live && <StageTrack stages={stagesOf(card, live)} />}
      </div>
      <div className="flex flex-1 flex-col gap-2.5 px-5 py-4">
        {card.column === "need" && <NeedPart card={card} />}
        <MergeActions card={card} />
        <div className="flex items-center justify-between gap-2 leading-[normal]">
          <div className="flex min-w-0 items-center gap-2">
            <h3 className="text-[14px] font-semibold text-(--flow-text)">Workspace</h3>
            {first && (
              <span className="min-w-0 truncate font-flow-mono text-[11px] text-(--flow-dim)">
                {[plural(card.terminals.length, "session"), first.machine?.name, branchOf(first.workspace)].filter(Boolean).join(" · ")}
              </span>
            )}
          </div>
          {connected && (
            <span className="flex shrink-0 items-center gap-1 font-flow-mono text-[10px] text-(--flow-ok)">
              <span aria-hidden className="grid size-3.5 place-items-center">
                <span data-dot className="size-1.5 rounded-full bg-(--flow-ok)" />
              </span>
              live
            </span>
          )}
        </div>
        {!first ? (
          <p className="text-xs text-(--flow-dim)">No workspace on this fleet</p>
        ) : card.terminals.length === 0 ? (
          <p className="text-xs text-(--flow-dim)">No terminals in this workspace</p>
        ) : (
          <TerminalRows card={card} here={here} gating={live?.gating === true} />
        )}
        {first && onThis(first.machine, here) && !relayed(card, first.workspace.id) && <Changes workspace={first.workspace.id} />}
      </div>
      <div className="flex items-center gap-2 border-t border-(--flow-border) px-5 py-3.5 leading-[normal]">
        {lead !== undefined && (
          <Link to="/terminals/$terminalId" params={{ terminalId: lead }} className={`${BUTTON} bg-(--flow-accent) text-(--flow-on-accent)`}>
            <LucideMaximize2 className="size-[13px]" />
            Open workspace
          </Link>
        )}
        {stoppable(card) && (
          <button type="button" onClick={() => setStopping(true)} className={`${BUTTON} text-(--flow-text) outline-1 outline-offset-[-0.5px] outline-(--flow-border) outline-solid hover:outline-(--flow-muted)`}>
            <LucideSquare className="size-[13px]" />
            Stop
          </button>
        )}
        <span className="ml-auto font-flow-hint text-[10px] text-(--flow-dim) max-md:hidden">space peek · ↵ open · J/K next card</span>
      </div>
      {stoppable(card) && <StopDialog card={card} open={stopping} onOpenChange={setStopping} />}
    </aside>
  );
}
