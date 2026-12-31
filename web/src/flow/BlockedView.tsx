import { type ReactNode, type Ref, useLayoutEffect, useRef } from "react";
import { inRepo } from "../factory";
import { LucideChevronLeft, LucideChevronRight, LucideLock } from "./icons";
import type { FlowCard } from "./place";

export type Group = { key: string; id: string | undefined; cards: FlowCard[] };

export function groupsOf(blocked: FlowCard[]): Group[] {
  const groups = new Map<string, Group>();
  const other: FlowCard[] = [];
  for (const card of blocked) {
    const first = card.ready?.blocked_by?.[0];
    if (first === undefined) {
      other.push(card);
      continue;
    }
    const id = inRepo(first.repo, first.number);
    const key = first.repo ? id : `${card.project ?? ""} ${id}`;
    const group = groups.get(key);
    if (group) {
      group.cards.push(card);
      continue;
    }
    groups.set(key, { key, id, cards: [card] });
  }
  return [...groups.values(), ...(other.length > 0 ? [{ key: "other", id: undefined, cards: other }] : [])];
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

export function BlockedView({ count, onBack, children }: { count: number; onBack: () => void; children: ReactNode }) {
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
        <span className="font-flow-mono text-[13px] text-(--flow-muted)">{count}</span>
      </div>
      <div className="px-4 pt-4 pb-5">{children}</div>
    </div>
  );
}
