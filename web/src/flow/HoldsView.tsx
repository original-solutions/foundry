import { Dialog } from "radix-ui";
import { type KeyboardEvent, type ReactNode, useRef, useState } from "react";
import type { FactoryStatus, Project } from "../api";
import type { MachineView } from "../fleet";
import { useReturnFocus } from "../Modal";
import { typing } from "../shortcut";
import { askWord } from "./asks";
import { activityText, liveOf, projectChip, titleOf } from "./FlowCard";
import { type Behind, type Hold, holdsOf, waitsFor, type Where } from "./holds";
import { LucideExternalLink, LucideX } from "./icons";
import { changeLabels, type LabelChange, useLabels } from "./labels";
import { pastUsual } from "./lanes";
import { look } from "./look";
import { TONE } from "./NeedYou";
import { ageText, COLUMN_NAMES, type FlowBoard, type FlowCard, minutesText, upNextGroups, waitedSince } from "./place";

const HEAD = "font-flow-mono text-[10px] leading-[normal] font-normal tracking-[1.5px] text-(--flow-muted)";
const LISTED = 8;

const SECTIONS: Record<Where, string> = { yours: "YOU CAN MOVE THESE", underway: "UNDER WAY", queue: "IN THE QUEUE", off: "NOT ON THE BOARD" };

export interface HoldsProps {
  waiting: FlowCard[];
  board: FlowBoard;
  factory: Record<string, FactoryStatus> | undefined;
  projects: Project[];
  machines: MachineView[];
  now: number;
  onGo: (key: string) => void;
  onIssue: (card: FlowCard) => void;
}

export function HoldsButton({ onOpen }: { onOpen: () => void }) {
  return (
    <button type="button" aria-label="What holds work back" title="What holds work back (W)" onClick={onOpen} className="absolute inset-x-0 top-0 h-[62px] cursor-pointer max-md:hidden">
      <span aria-hidden className="invisible absolute top-1.5 right-0 flex items-center gap-1.5 rounded-md bg-(--flow-raised) px-2 py-1 text-[11px] leading-[normal] font-semibold text-(--flow-text) group-focus-within/column:visible group-hover/column:visible pointer-coarse:visible">
        What's blocking
        <kbd className="font-flow-mono text-[10px] font-normal text-(--flow-muted) pointer-coarse:hidden">W</kbd>
      </span>
    </button>
  );
}

function stateOf({ card, place }: Hold, { factory, machines, now }: HoldsProps): ReactNode {
  if (card === undefined) return "No card on the board, so nothing here says when it lands";
  if (card.kind === "ready") {
    if (card.ready?.postponed) return <span className={TONE.warn}>Postponed, so the factory skips it</span>;
    if (card.blocked) return "Waits on another issue itself";
    return `${place === 1 ? "Next to start" : `Place ${place} in the queue`}${card.ready?.high_priority ? " · high priority" : ""}`;
  }
  if (card.column === "need") {
    const word = askWord(card);
    const since = waitedSince(card);
    return (
      <>
        <span className={word.tone && TONE[word.tone]}>{word.text}</span>
        {since !== undefined && ` for ${ageText(now - since)}`}
      </>
    );
  }
  if (card.dead) return <span className={TONE.err}>Its session died</span>;
  const live = liveOf(card);
  if (card.column === "merge") return live?.conflict === true ? <span className={TONE.err}>Ready for merge, but it conflicts</span> : <span className="text-(--flow-ok)">Ready for merge</span>;
  const past = live && pastUsual(live.minutes_used, card.project === undefined ? undefined : factory?.[card.project]?.typical_minutes);
  return (
    <>
      {(live && activityText(live, machines)) ?? COLUMN_NAMES[card.column]}
      {past !== undefined && <span className={TONE.warn}>{` · ${minutesText(past)} past usual`}</span>}
    </>
  );
}

function Named({ project, id, projects }: { project: string | undefined; id: string; projects: Project[] }) {
  const chip = projectChip(project, projects);
  return (
    <>
      {chip && <span className={chip.look}>{chip.letters}</span>}
      <span className="font-flow-mono text-[11px] text-(--flow-muted)">{id}</span>
    </>
  );
}

function Rows({ behind, all, label, id, projects, onIssue }: { behind: Behind[]; all: boolean; label: string; id: string | undefined; projects: Project[]; onIssue: (card: FlowCard) => void }) {
  const [open, setOpen] = useState(false);
  const shown = all || open || behind.length <= LISTED ? behind : behind.slice(0, LISTED - 1);
  return (
    <div role="group" aria-label={label} className="flex min-w-0 flex-col">
      <span className="flex items-center gap-1.5 pt-1 pb-1.5 md:hidden">
        <span className={HEAD}>{id === undefined ? label.toUpperCase() : "AFTER"}</span>
        {id !== undefined && <span className="font-flow-mono text-xs font-semibold text-(--flow-text)">{id}</span>}
      </span>
      {shown.map(({ card, depth, also }) => (
        <button
          key={card.key}
          type="button"
          onClick={() => onIssue(card)}
          style={{ marginLeft: `${Math.min(depth - 1, 4) * 20}px` }}
          className="group/row flex cursor-pointer items-baseline gap-2 border-l border-(--flow-border) py-1 pr-1 pl-3 text-left leading-[normal] hover:border-(--flow-accent) max-md:py-2.5"
        >
          <span className="flex shrink-0 items-center gap-1.5">
            <Named project={card.project} id={`#${card.issue}`} projects={projects} />
          </span>
          {depth > 1 && <span className="sr-only">{`step ${depth}`}</span>}
          <span className="min-w-0 flex-1 text-xs leading-4 break-words text-(--flow-text) group-hover/row:underline max-md:text-sm max-md:leading-[19px]">
            {titleOf(card)}
            {also.length > 0 && (
              <>
                {" "}
                <span className="text-(--flow-warn)">{`${id === undefined ? "after" : "also after"} ${also.join(", ")}`}</span>
              </>
            )}
          </span>
        </button>
      ))}
      {shown.length < behind.length && (
        <button type="button" onClick={() => setOpen(true)} className="cursor-pointer border-l border-(--flow-border) py-1 pl-3 text-left text-xs text-(--flow-muted) hover:text-(--flow-text)">
          {`${behind.length - shown.length} more`}
        </button>
      )}
    </div>
  );
}

function Act({ hold }: { hold: Hold }) {
  const { card, project } = hold;
  if (card === undefined)
    return hold.url === undefined ? null : (
      <a href={hold.url} target="_blank" rel="noreferrer" className={`${look(false)} gap-1.5 max-md:flex-none`}>
        {`Open ${hold.id}`}
        <LucideExternalLink className="size-3" />
      </a>
    );
  if (card.kind !== "ready" || project === undefined) return null;
  const postponed = card.ready?.postponed === true;
  if (!postponed && (card.ready?.high_priority === true || card.blocked || hold.place === 1)) return null;
  const change: LabelChange = postponed ? { postponed: false } : { priority: "high" };
  return (
    <button type="button" aria-label={`${postponed ? "Release" : "High priority for"} ${hold.id}`} onClick={() => void changeLabels([{ project, issue: hold.number, change }])} className={`${look(false)} cursor-pointer max-md:flex-none`}>
      {postponed ? "Release" : "High priority"}
    </button>
  );
}

function Holder({ hold, all, props }: { hold: Hold; all: boolean; props: HoldsProps }) {
  const { card, behind, atOnce, id } = hold;
  const count = behind.length;
  const inside = (
    <>
      <span aria-hidden className={`w-8 shrink-0 text-right font-flow-mono text-[22px] leading-6 font-medium ${hold.where === "yours" ? "text-(--flow-accent-text)" : "text-(--flow-text)"}`}>
        {count}
      </span>
      <span className="flex min-w-0 flex-1 flex-col gap-1">
        <span className="flex min-h-6 items-baseline gap-2 pt-0.5">
          <span className="flex shrink-0 items-center gap-1.5">
            <Named project={hold.project} id={id} projects={props.projects} />
          </span>
          {card && <span className="min-w-0 text-[13px] leading-[18px] font-semibold break-words text-(--flow-text)">{titleOf(card)}</span>}
        </span>
        <span className="text-xs leading-4 text-(--flow-muted)">{stateOf(hold, props)}</span>
        <span className="sr-only">{`holds back ${count}`}</span>
        {atOnce < count && <span className="text-xs leading-4 text-(--flow-muted)">{atOnce === 0 ? "None can start on this alone" : `${atOnce} can start as soon as it lands`}</span>}
      </span>
    </>
  );
  const box = "flex w-full gap-3 rounded-md p-1.5 text-left leading-[normal]";
  return (
    <li data-holder={hold.key} className="grid grid-cols-1 gap-x-6 gap-y-2 border-t border-(--flow-border) py-2 md:grid-cols-[minmax(0,5fr)_minmax(0,7fr)]">
      <div className="flex min-w-0 flex-col items-start gap-1.5">
        {card ? (
          <button type="button" data-hold onClick={() => props.onGo(card.key)} className={`${box} cursor-pointer hover:bg-(--flow-raised)`}>
            {inside}
          </button>
        ) : (
          <div className={box}>{inside}</div>
        )}
        <div className="flex pl-[50px] empty:hidden">
          <Act hold={hold} />
        </div>
      </div>
      <Rows behind={behind} all={all} label={`After ${id}`} id={id} projects={props.projects} onIssue={props.onIssue} />
    </li>
  );
}

export function HoldsList({ all = false, ...props }: HoldsProps & { all?: boolean }) {
  const { holds, loop, other } = holdsOf(props.waiting, props.board, props.projects);
  const { alert } = useLabels();
  const rest = [
    { label: "Wait on each other", rows: loop, why: "Each waits for another one here, so none can start until a link between them is removed." },
    { label: "Other", rows: other, why: undefined },
  ];
  return (
    <div className="flex flex-col gap-5">
      {alert !== undefined && (
        <p role="alert" className="text-xs text-(--flow-err)">
          {alert}
        </p>
      )}
      {(Object.keys(SECTIONS) as Where[]).map((where) => {
        const mine = holds.filter((hold) => hold.where === where);
        if (mine.length === 0) return null;
        return (
          <section key={where} aria-label={SECTIONS[where]}>
            <h3 className={`${HEAD} pb-2`}>{SECTIONS[where]}</h3>
            <ul>
              {mine.map((hold) => (
                <Holder key={hold.key} hold={hold} all={all} props={props} />
              ))}
            </ul>
          </section>
        );
      })}
      {rest.map(
        ({ label, rows, why }) =>
          rows.length > 0 && (
            <section key={label} aria-label={label.toUpperCase()}>
              <h3 className={`${HEAD} pb-2 max-md:hidden`}>{label.toUpperCase()}</h3>
              {why !== undefined && <p className={`pb-2 text-xs ${TONE.err}`}>{why}</p>}
              <Rows behind={rows} all={all} label={label} id={undefined} projects={props.projects} onIssue={props.onIssue} />
            </section>
          ),
      )}
    </div>
  );
}

function Summary({ onFind, ...props }: HoldsProps & { onFind: (hold: Hold) => void }) {
  const { holds } = holdsOf(props.waiting, props.board, props.projects);
  const { waiting, board } = props;
  const movable = new Set(holds.filter((hold) => hold.where === "yours").flatMap((hold) => hold.behind.map(({ card }) => card.key))).size;
  const most = holds.reduce<Hold | undefined>((best, hold) => (hold.behind.length > (best?.behind.length ?? 1) ? hold : best), undefined);
  const reasons = waitsFor(board.columns.next);
  const claimable = upNextGroups(board.columns.next).claimable.length;
  return (
    <div className="flex flex-col gap-1.5 pb-5">
      <p className="text-[20px] leading-[26px] font-semibold">{waiting.length === 0 ? "Nothing waits on another issue" : `${waiting.length} ${waiting.length === 1 ? "issue waits" : "issues wait"} on ${holds.length === 1 ? "one other" : `${holds.length} others`}`}</p>
      {most && holds.length > 1 && (
        <button type="button" onClick={() => onFind(most)} className="cursor-pointer self-start text-left text-sm leading-5 underline decoration-(--flow-dim) underline-offset-2 hover:decoration-current">
          {`${most.id} holds back the most: ${most.behind.length}`}
        </button>
      )}
      {movable > 0 && <p className="text-sm leading-5 text-(--flow-accent-text)">{`${movable} of them ${movable === 1 ? "is" : "are"} behind something you can move`}</p>}
      {claimable > 0 && (
        <p className="text-sm leading-5 text-(--flow-muted)">
          {`${claimable} more ${claimable === 1 ? "waits" : "wait"} on nothing but the factory: ${reasons.map(({ reason, count }) => (reasons.length === 1 ? reason : `${count} ${reason}`)).join(" · ")}`}
        </p>
      )}
    </div>
  );
}

export function HoldsView({ onClose, ...props }: HoldsProps & { onClose: () => void }) {
  const panel = useRef<HTMLDivElement>(null);
  const focus = useReturnFocus();
  const find = (hold: Hold) => {
    const row = [...(panel.current?.querySelectorAll<HTMLElement>("[data-holder]") ?? [])].find((one) => one.dataset.holder === hold.key);
    row?.scrollIntoView?.({ block: "center" });
    row?.querySelector<HTMLElement>("[data-hold], a, button")?.focus({ preventScroll: true });
  };
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.metaKey || event.ctrlKey || event.altKey || typing(event.target)) return;
    const key = event.key.toLowerCase();
    if (key === "w") {
      event.preventDefault();
      onClose();
      return;
    }
    const by = key === "j" ? 1 : key === "k" ? -1 : 0;
    const rows = [...(panel.current?.querySelectorAll<HTMLElement>("[data-hold]") ?? [])];
    if (by === 0 || rows.length === 0) return;
    event.preventDefault();
    const at = rows.findIndex((row) => row.closest("li")?.contains(document.activeElement));
    rows[at < 0 ? 0 : Math.min(Math.max(at + by, 0), rows.length - 1)].focus();
  };
  return (
    <Dialog.Root open onOpenChange={(open) => !open && onClose()}>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-30 bg-black/60" />
        <Dialog.Content
          ref={panel}
          tabIndex={-1}
          aria-describedby={undefined}
          onKeyDown={onKeyDown}
          onOpenAutoFocus={(event) => {
            event.preventDefault();
            panel.current?.focus();
          }}
          {...focus}
          onEscapeKeyDown={(event) => event.stopPropagation()}
          className="motion-safe:animate-dock-in fixed inset-0 z-30 m-auto flex h-[min(820px,calc(100dvh-48px))] w-[min(1080px,calc(100vw-48px))] flex-col overflow-hidden rounded-xl bg-(--flow-bg) font-flow leading-[normal] text-(--flow-text) shadow-[0_16px_60px_var(--flow-shadow)] outline-1 outline-(--flow-border) outline-solid"
        >
          <div className="flex shrink-0 items-center gap-3 border-b border-(--flow-border) px-5 py-3">
            <Dialog.Title className={`flex items-center gap-1.75 ${HEAD}`}>
              <span aria-hidden className="size-1.5 rounded-full bg-(--flow-muted)" />
              WHAT HOLDS WORK BACK
            </Dialog.Title>
            <span className="ml-auto text-[11px] text-(--flow-muted)">J next · K previous · Enter goes to it · Esc back to the board</span>
            <Dialog.Close aria-label="Back to the board" title="Back to the board (Esc)" className="-m-1 grid size-6 cursor-pointer place-items-center rounded-sm text-(--flow-muted) hover:text-(--flow-text)">
              <LucideX className="size-4" />
            </Dialog.Close>
          </div>
          <div className="relative min-h-0 flex-1 overflow-y-auto px-6 py-5">
            <Summary {...props} onFind={find} />
            <HoldsList {...props} />
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
