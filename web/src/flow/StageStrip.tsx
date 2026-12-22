import { useColumnInView } from "./columnInView";
import { goToColumn } from "./PhoneColumns";
import type { Column } from "./place";

const STAGES: { id: Column; label: string; tone: string }[] = [
  { id: "need", label: "Need you", tone: "text-(--flow-accent-text)" },
  { id: "merge", label: "Merge", tone: "text-(--flow-ok)" },
  { id: "next", label: "Up next", tone: "text-(--flow-text)" },
  { id: "building", label: "Building", tone: "text-(--flow-text)" },
  { id: "gate", label: "Gate", tone: "text-(--flow-text)" },
];

export function StageStrip({ counts, shown, notices }: { counts: Record<Column, number>; shown: Column[]; notices: Partial<Record<Column, boolean>> }) {
  const { current } = useColumnInView(shown);
  return (
    <nav aria-label="Stages" className="sticky top-0 z-10 flex shrink-0 border-b border-(--flow-border) bg-(--flow-bg) px-4 font-flow leading-[normal] md:hidden">
      {STAGES.map(({ id, label, tone }) => {
        const count = counts[id];
        const unread = notices[id] === true;
        const none = count === 0 && !unread;
        const on = id === current;
        return (
          <button key={id} type="button" aria-label={unread ? `${label}, could not read` : `${label}, ${count}`} aria-current={on ? "true" : undefined} disabled={!shown.includes(id)} onClick={() => goToColumn(id)} className={`-mb-px flex flex-1 flex-col items-start gap-[5px] border-b-2 pt-3 pb-2.5 text-left ${on ? "border-(--flow-text)" : "border-transparent"}`}>
            <span className={`font-flow-mono text-[22px] leading-[22px] font-medium ${unread ? "text-(--flow-err)" : none ? "text-(--flow-dim)" : tone}`}>{unread ? "!" : count}</span>
            <span className={`font-flow-mono text-[9px] tracking-[0.8px] ${on ? "text-(--flow-text)" : none ? "text-(--flow-dim)" : "text-(--flow-muted)"}`}>{label.toUpperCase()}</span>
          </button>
        );
      })}
    </nav>
  );
}
