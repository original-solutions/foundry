import type { Column } from "./place";

const STAGES: { id: Column; label: string; tone: string }[] = [
  { id: "need", label: "Need you", tone: "text-(--flow-accent-text)" },
  { id: "merge", label: "Merge", tone: "text-(--flow-ok)" },
  { id: "next", label: "Up next", tone: "text-(--flow-text)" },
  { id: "building", label: "Building", tone: "text-(--flow-text)" },
  { id: "gate", label: "Gate", tone: "text-(--flow-text)" },
];

const jump = (name: string) => document.querySelector(`section[aria-label="${name}"]`)?.scrollIntoView({ behavior: "smooth", block: "start" });

export function StageStrip({ counts, names, notices }: { counts: Record<Column, number>; names: Record<Column, string>; notices: Partial<Record<Column, boolean>> }) {
  return (
    <nav aria-label="Stages" className="flex shrink-0 border-b border-(--flow-border) px-4 font-flow leading-[normal] md:hidden">
      {STAGES.map(({ id, label, tone }) => {
        const count = counts[id];
        const unread = notices[id] === true;
        const none = count === 0 && !unread;
        return (
          <button key={id} type="button" aria-label={unread ? `${label}, could not read` : `${label}, ${count}`} disabled={none} onClick={() => jump(names[id])} className="flex flex-1 flex-col items-start gap-[5px] pt-3 pb-[11px] text-left">
            <span className={`font-flow-mono text-[22px] leading-[22px] font-medium ${unread ? "text-(--flow-err)" : none ? "text-(--flow-dim)" : tone}`}>{unread ? "!" : count}</span>
            <span className={`font-flow-mono text-[9px] tracking-[0.8px] ${none ? "text-(--flow-dim)" : "text-(--flow-muted)"}`}>{label.toUpperCase()}</span>
          </button>
        );
      })}
    </nav>
  );
}
