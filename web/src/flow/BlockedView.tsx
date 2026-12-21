import { type Ref, useLayoutEffect, useRef } from "react";
import type { Project } from "../api";
import { letters } from "../face";
import { LucideChevronLeft, LucideChevronRight, LucideLock } from "./icons";
import { type Column, COLUMNS, type FlowBoard, type FlowCard } from "./place";

const CHIPS = [
  "text-(--flow-chip-1) bg-(--flow-chip-1-fill)",
  "text-(--flow-chip-2) bg-(--flow-chip-2-fill)",
  "text-(--flow-chip-3) bg-(--flow-chip-3-fill)",
  "text-(--flow-chip-4) bg-(--flow-chip-4-fill)",
  "text-(--flow-chip-5) bg-(--flow-chip-5-fill)",
];

export type Group = { key: string; id: string | undefined; column: Column | undefined; cards: FlowCard[] };

export function groupsOf(blocked: FlowCard[], board: FlowBoard): Group[] {
  const groups = new Map<string, Group>();
  const other: FlowCard[] = [];
  for (const card of blocked) {
    const first = card.ready?.blocked_by?.[0];
    if (first === undefined) {
      other.push(card);
      continue;
    }
    const id = first.repo ? `${first.repo}#${first.number}` : `#${first.number}`;
    const key = first.repo ? id : `${card.project ?? ""} ${id}`;
    const group = groups.get(key);
    if (group) {
      group.cards.push(card);
      continue;
    }
    const run = first.repo ? undefined : COLUMNS.flatMap((c) => board.columns[c]).find((c) => c.kind === "run" && c.project === card.project && c.issue === first.number);
    groups.set(key, { key, id, column: run?.column, cards: [card] });
  }
  return [...groups.values(), ...(other.length > 0 ? [{ key: "other", id: undefined, column: undefined, cards: other }] : [])];
}

function Chip({ card, projects }: { card: FlowCard; projects: Project[] }) {
  const at = projects.findIndex((p) => p.id === card.project);
  if (at < 0) return null;
  return <span className={`rounded px-[5px] py-0.5 font-flow-mono text-[10px] leading-[normal] font-semibold ${CHIPS[at % CHIPS.length]}`}>{letters(projects[at].name)}</span>;
}

export function BlockedRow({ count, onOpen, ref }: { count: number; onOpen: () => void; ref?: Ref<HTMLButtonElement> }) {
  return (
    <button
      ref={ref}
      type="button"
      aria-label={`${count} blocked, waiting on other issues`}
      onClick={onOpen}
      className="flex items-center gap-2.5 rounded-[10px] px-3.5 py-[13px] text-left leading-[normal] outline-1 outline-offset-[-0.5px] outline-(--flow-border) outline-dashed md:hidden"
    >
      <LucideLock className="size-3.5 shrink-0" />
      <span className="text-[13px] text-(--flow-muted)">{count} blocked</span>
      <span className="flex-1 text-xs text-(--flow-dim)">waiting on other issues</span>
      <LucideChevronRight className="size-4 shrink-0" />
    </button>
  );
}

export function BlockedView({
  blocked,
  board,
  projects,
  names,
  onBack,
  onOpen,
}: {
  blocked: FlowCard[];
  board: FlowBoard;
  projects: Project[];
  names: Record<Column, string>;
  onBack: () => void;
  onOpen: (card: FlowCard) => void;
}) {
  const top = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const element = top.current;
    if (element && typeof element.scrollIntoView === "function") element.scrollIntoView({ block: "start" });
  }, []);
  return (
    <div ref={top} className="flex flex-col font-flow leading-[normal]">
      <div className="flex h-[51.5px] shrink-0 items-center gap-1.5 border-b border-(--flow-border) px-3">
        <button type="button" aria-label="Back" onClick={onBack} className="flex items-center text-(--flow-muted)">
          <LucideChevronLeft className="size-5.5" />
        </button>
        <h2 className="text-base font-semibold text-(--flow-text)">Blocked</h2>
        <span className="font-flow-mono text-[13px] text-(--flow-muted)">{blocked.length}</span>
      </div>
      <div className="flex flex-col px-4 pt-1 pb-5">
        {groupsOf(blocked, board).map((group) => (
          <div key={group.key} role="group" aria-label={group.id === undefined ? "Other" : `After ${group.id}`} className="flex flex-col">
            <div className="flex items-center justify-between px-0.5 pt-4 pb-2">
              <span className="flex items-center gap-1.5">
                <span className="font-flow-mono text-[10px] tracking-[1.5px] text-(--flow-dim)">{group.id === undefined ? "OTHER" : "AFTER"}</span>
                {group.id !== undefined && <span className="font-flow-mono text-xs font-semibold text-(--flow-text)">{group.id}</span>}
              </span>
              {group.column !== undefined && <span className="text-[11px] text-(--flow-accent-text)">{names[group.column].toLowerCase()}</span>}
            </div>
            {group.cards.map((card) => (
              <button key={card.key} type="button" onClick={() => onOpen(card)} className="-mt-px flex items-start gap-2.5 border-t border-(--flow-border) px-0.5 py-[11px] text-left">
                <span className="flex w-[66px] shrink-0 items-center gap-1.5 pt-0.5">
                  <Chip card={card} projects={projects} />
                  {card.issue !== undefined && <span className="font-flow-mono text-[11px] text-(--flow-muted)">#{card.issue}</span>}
                </span>
                <span className="flex-1 text-sm leading-[19px] text-(--flow-muted)">{card.title}</span>
              </button>
            ))}
          </div>
        ))}
      </div>
    </div>
  );
}
