import type { MouseEvent } from "react";
import type { FactoryStatus } from "../api";
import { issueShown } from "../factory";
import { titleOf } from "./cardText";
import { idOf } from "./changes";
import { LucideX } from "./icons";
import { STAGE_DOT } from "./look";
import { type Column, COLUMN_NAMES, type FlowBoard, type FlowCard } from "./place";
import { clearRecent, dismissRecent, promoteRecent, type RecentEnd, resolveRecent, useRecent } from "./recent";

const ENDED: Record<RecentEnd, string> = { merged: "Merged", closed: "Closed", gone: "Gone" };
const PILL = "flex h-7 items-center gap-1.5 rounded-full border px-2.5 text-xs leading-[normal] whitespace-nowrap max-md:h-11 max-md:px-3.5 max-md:text-sm";
const SHORT = "max-w-[180px] truncate";

export function Stage({ column, from, moved = "from", tone = "text-(--flow-muted)" }: { column: Column; from?: Column; moved?: string; tone?: string }) {
  return (
    <>
      <span className={`shrink-0 ${tone}`}>{COLUMN_NAMES[column]}</span>
      {from !== undefined && from !== column && <span className="shrink-0 text-(--flow-accent-text)"> {moved} {COLUMN_NAMES[from]}</span>}
    </>
  );
}

export function StageDot({ column }: { column: Column }) {
  return <span data-stage-dot aria-hidden className={`size-1.5 shrink-0 rounded-full ${STAGE_DOT[column]}`} />;
}

function Name({ name, title }: { name: string | undefined; title: string }) {
  return (
    <>
      {name !== undefined && <span className="shrink-0 font-flow-mono text-[11px] max-md:text-xs">{name}</span>}{" "}
      {name !== title && <span className={SHORT}>{title}</span>}{" "}
    </>
  );
}

const nameOf = (card: FlowCard) => (card.issue !== undefined ? issueShown(card.issue) : card.workspaces[0]?.workspace.name);

export function RecentStrip({
  board,
  statuses,
  settled,
  current,
  onOpen,
  onLead,
  onLost,
}: {
  board: FlowBoard;
  statuses: Record<string, FactoryStatus> | undefined;
  settled: boolean;
  current: string | undefined;
  onOpen: (card: FlowCard) => void;
  onLead: (card: FlowCard) => void;
  onLost: () => void;
}) {
  const shown = resolveRecent(useRecent(), board, statuses).filter((recent) => "card" in recent || settled);
  const [first, second] = shown;
  if (!first) return null;
  if (!second && "card" in first && idOf(first.card) === current) return null;
  const click = (card: FlowCard, id: string, event: MouseEvent) => {
    if (event.metaKey || event.ctrlKey) {
      promoteRecent(id);
      onLead(card);
    } else onOpen(card);
  };
  return (
    <section aria-label="Recently viewed" className="flex shrink-0 items-center gap-3 px-6 pt-3.5 font-flow max-md:px-4">
      <span className="shrink-0 font-flow-mono text-[10px] tracking-[1.5px] text-(--flow-muted)">RECENT</span>
      <ul className="flex min-w-0 flex-1 items-center gap-1.5 overflow-x-auto overscroll-x-contain p-0.5 [scrollbar-width:none]">
        {shown.map((recent) => {
          const { entry } = recent;
          if ("card" in recent) {
            const { card, movedFrom } = recent;
            const title = titleOf(card);
            const open = current === idOf(card);
            return (
              <li key={entry.id} className="shrink-0">
                <button
                  type="button"
                  title={title}
                  aria-current={open || undefined}
                  onClick={(event) => click(card, entry.id, event)}
                  className={`${PILL} cursor-pointer bg-(--flow-card) text-(--flow-text) hover:bg-(--flow-raised) ${open ? "border-(--flow-accent)" : "border-(--flow-border)"}`}
                >
                  <StageDot column={card.column} />
                  <Name name={nameOf(card)} title={title} />
                  <Stage column={card.column} from={movedFrom} />
                </button>
              </li>
            );
          }
          return (
            <li key={entry.id} data-ended title={entry.title} className={`${PILL} shrink-0 border-(--flow-border) pr-1 text-(--flow-dim) max-md:pr-0`}>
              <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-(--flow-dim)" />
              <Name name={entry.issue === undefined ? undefined : issueShown(entry.issue)} title={entry.title} />
              <span className="shrink-0">{ENDED[recent.ended]}</span>
              <button
                type="button"
                aria-label={`Dismiss ${entry.title} from recently viewed`}
                onClick={() => {
                  dismissRecent(entry.id);
                  onLost();
                }}
                className="flex size-5 cursor-pointer items-center justify-center rounded-full hover:bg-(--flow-raised) max-md:size-11"
              >
                <LucideX className="flow-muted-icon size-3" />
              </button>
            </li>
          );
        })}
      </ul>
      <button
        type="button"
        aria-label="Clear recently viewed"
        onClick={() => {
          clearRecent();
          onLost();
        }}
        className="h-7 shrink-0 cursor-pointer px-1 text-xs leading-[normal] whitespace-nowrap text-(--flow-muted) hover:underline max-md:h-11 max-md:text-base"
      >
        Clear
      </button>
    </section>
  );
}
