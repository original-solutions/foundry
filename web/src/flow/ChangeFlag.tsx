import { useEffect, useState } from "react";
import { type Change, changesNow, type Outcome, useCardChange } from "./changes";
import type { FlowCard } from "./place";

const ALARM: Outcome[] = ["conflict", "dead"];

const announced = new Set<string>();

function Flag({ change, seen, inline }: { change: Change; seen: boolean; inline: boolean }) {
  const mark = `${changesNow().since} ${change.id} ${change.from} ${change.to}`;
  const [fresh] = useState(() => !announced.has(mark));
  useEffect(() => void announced.add(mark), [mark]);
  const tone = seen ? "text-(--flow-muted) outline-(--flow-border)" : ALARM.includes(change.to) ? "text-(--flow-err) outline-(--flow-err-line)" : "text-(--flow-accent-text) outline-(--flow-accent-line)";
  return (
    <span
      data-change
      className={`shrink-0 rounded-[10px] bg-(--flow-card) px-[7px] py-px text-[10px] leading-[14px] font-medium whitespace-nowrap outline-1 outline-offset-[-0.5px] outline-solid ${tone} ${inline ? "" : "absolute -top-2 right-2.5"} ${fresh && !seen ? "motion-safe:animate-flag-in" : ""}`}
    >
      {change.tag}
    </span>
  );
}

export function ChangeFlag({ card, inline = false }: { card: FlowCard; inline?: boolean }) {
  const found = useCardChange(card);
  return found === undefined ? null : <Flag key={`${found.change.from} ${found.change.to}`} {...found} inline={inline} />;
}
