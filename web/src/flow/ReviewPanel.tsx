import { type ReactNode, useEffect, useRef, useState } from "react";
import { useNow } from "../StepsPanel";
import { TONE } from "./needText";
import { LucideChevronDown, LucideChevronRight, LucideLoader } from "./icons";
import type { FlowSession } from "./place";
import type { FlowReview, ReviewRow } from "./review";
import { ReviewIcon } from "./ReviewIcon";
import { LucideCheck, LucideCircleAlert, LucideHourglass } from "./reviewIcons";
import { SessionHead } from "./SessionHead";

const ACTION = "shrink-0 text-xs leading-[normal] font-semibold text-(--flow-accent-text)";

const RESUME = `${ACTION} flex cursor-pointer items-center hover:underline disabled:opacity-60 disabled:hover:no-underline max-md:h-10`;

const ROW = "flex h-9 min-w-0 flex-1 items-center gap-2.5 px-3 text-left leading-[normal] max-md:h-10";

function StateIcon({ state }: { state: ReviewRow["state"] }) {
  const look = "size-3.5 shrink-0";
  if (state === "working") return <LucideLoader className={`${look} flow-activity-spin`} />;
  if (state === "done") return <LucideCheck className={`${look} flow-ok-icon`} />;
  if (state === "failed") return <LucideCircleAlert className={`${look} flow-warn-icon`} />;
  return <LucideHourglass className={`${look} flow-dim-icon`} />;
}

function PersonaRow({ row, now, expanded, onOpen }: { row: ReviewRow; now: number; expanded: boolean; onOpen: (terminal: string) => void }) {
  const { session } = row;
  const says = (
    <>
      <StateIcon state={row.state} />
      <span className="w-[150px] shrink-0 truncate text-[13px] font-semibold text-(--flow-text)">{row.name}</span>
      <span className={`min-w-0 flex-1 truncate font-flow-mono text-[11px] ${row.warn ? "text-(--flow-warn)" : "text-(--flow-muted)"}`}>{row.text}</span>
    </>
  );
  if (!session)
    return (
      <div className="flex">
        <div className={ROW}>{says}</div>
      </div>
    );
  return (
    <SessionHead session={session.session} terminal={session.terminal} now={now} look={RESUME}>
      <button type="button" aria-expanded={expanded} onClick={() => onOpen(session.terminal)} className={ROW}>
        {says}
        {!session.settled && !expanded && <span className={ACTION}>Open</span>}
      </button>
    </SessionHead>
  );
}

export function ReviewPanel({ review, open, asked, onOpen, screen }: { review: FlowReview; open: string | undefined; asked: object | undefined; onOpen: (terminal: string) => void; screen: (row: FlowSession, name: string) => ReactNode }) {
  const now = useNow(30_000);
  const box = useRef<HTMLElement>(null);
  const [shown, setShown] = useState(false);
  const [seen, setSeen] = useState<object>();
  if (asked !== seen) {
    setSeen(asked);
    if (asked) setShown(true);
  }
  useEffect(() => {
    if (asked) box.current?.scrollIntoView?.({ block: "nearest" });
  }, [asked]);
  const Chevron = shown ? LucideChevronDown : LucideChevronRight;
  return (
    <section
      ref={box}
      data-review-panel
      aria-label="Review"
      className={`flex w-full shrink-0 flex-col overflow-hidden rounded-lg bg-(--flow-card) outline-1 outline-offset-[-0.5px] outline-solid ${review.state === "running" ? "outline-(--flow-accent-line)" : "outline-(--flow-border)"}`}
    >
      <button type="button" aria-expanded={shown} onClick={() => setShown(!shown)} className="flex h-[46px] w-full shrink-0 cursor-pointer items-center gap-2.5 px-3 text-left leading-[normal]">
        <ReviewIcon review={review} className="size-3.5" />
        <span className="min-w-0 flex-1 truncate text-[13px] font-semibold text-(--flow-text)">{review.line}</span>
        {review.count && <span className="shrink-0 font-flow-mono text-[11px] text-(--flow-muted)">{review.count}</span>}
        <Chevron className="size-3.5 shrink-0" />
      </button>
      {review.why && <p className={`border-t border-(--flow-border) px-3 py-2.5 text-xs leading-[17px] break-words ${TONE.warn}`}>{review.why}</p>}
      {shown && (
        <ul aria-label="Review sessions" className="flex flex-col">
          {review.rows.map((row) => {
            const expanded = row.session !== undefined && row.session.terminal === open;
            return (
              <li key={row.persona} className="flex flex-col border-t border-(--flow-border)">
                <PersonaRow row={row} now={now} expanded={expanded} onOpen={onOpen} />
                {expanded && row.session && screen(row.session, row.name)}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
