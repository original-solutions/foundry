import { type MouseEvent, type ReactNode, useRef, useState, useSyncExternalStore } from "react";
import type { Project } from "../api";
import type { MachineView } from "../fleet";
import { readStored, store } from "../storage";
import { PointMenuTrigger } from "../TerminalMenu";
import { type Group, groupsOf } from "./BlockedView";
import { CardMenu, useCardActs } from "./CardMenu";
import { Head, INNER, titleOf } from "./FlowCard";
import { type FlowBoard, type FlowCard, topBlocker, unlocks, upNextGroups } from "./place";

export type QueueGroup = "postponed" | "waiting";

const KEYS: Record<QueueGroup, string> = { postponed: "flow.upnext.postponed", waiting: "flow.upnext.waiting" };

const THEN_UNTIL = 15;
const PHONE_UNTIL = 5;

const unkept: Partial<Record<QueueGroup, boolean>> = {};
const listeners = new Set<() => void>();

const shownNow = (group: QueueGroup): boolean => unkept[group] ?? readStored(KEYS[group]) === "shown";

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function showGroup(group: QueueGroup, shown: boolean) {
  if (store(KEYS[group], shown ? "shown" : "hidden")) delete unkept[group];
  else unkept[group] = shown;
  for (const listener of listeners) listener();
}

export function useShownGroups(): Record<QueueGroup, boolean> {
  const postponed = useSyncExternalStore(subscribe, () => shownNow("postponed"));
  const waiting = useSyncExternalStore(subscribe, () => shownNow("waiting"));
  return { postponed, waiting };
}

type QueueOpts = { phone: boolean; open: boolean; shown: Record<QueueGroup, boolean> };

type Queue = {
  next: FlowCard | undefined;
  then: FlowCard[];
  more: number;
  postponed: { cards: FlowCard[]; rows: FlowCard[] };
  waiting: { cards: FlowCard[]; groups: Group[] } | undefined;
};

function upNextQueue(cards: FlowCard[], board: FlowBoard, opts: QueueOpts): Queue {
  const groups = upNextGroups(cards);
  const [next, ...rest] = groups.claimable;
  const until = (opts.phone ? PHONE_UNTIL : THEN_UNTIL) - 1;
  const more = opts.open ? 0 : Math.max(0, rest.length - until);
  return {
    next,
    then: more > 0 ? rest.slice(0, until) : rest,
    more,
    postponed: { cards: groups.postponed, rows: opts.shown.postponed ? groups.postponed : [] },
    waiting: opts.phone ? undefined : { cards: groups.waiting, groups: opts.shown.waiting ? groupsOf(groups.waiting, board) : [] },
  };
}

export function upNextOrder(cards: FlowCard[], board: FlowBoard, opts: QueueOpts): FlowCard[] {
  const queue = upNextQueue(cards, board, opts);
  return [...(queue.next === undefined ? [] : [queue.next]), ...queue.then, ...queue.postponed.rows, ...(queue.waiting?.groups ?? []).flatMap((group) => group.cards)];
}

function Unlocks({ count }: { count: number | undefined }) {
  if (count === undefined) return null;
  return <span className="shrink-0 rounded-[10px] px-[7px] py-px text-[11px] leading-[normal] font-medium text-(--flow-accent-text) outline-1 outline-offset-[-0.5px] outline-(--flow-accent-line) outline-solid">{`unlocks ${count}`}</span>;
}

function Entry({
  card,
  projects,
  selected,
  onPick,
  className,
  children,
}: {
  card: FlowCard;
  projects: Project[];
  selected: boolean;
  onPick: (card: FlowCard, event: MouseEvent) => void;
  className: (selected: boolean) => string;
  children: ReactNode;
}) {
  const [menuAt, setMenuAt] = useState<{ x: number; y: number }>();
  const box = useRef<HTMLElement>(null);
  const acts = useCardActs(card, projects, () => {});
  const onClick = (event: MouseEvent) => {
    if (!(event.target instanceof Element) || event.target.closest(INNER) || !box.current?.contains(event.target)) return;
    onPick(card, event);
  };
  return (
    <PointMenuTrigger open={acts.length > 0 ? setMenuAt : undefined}>
      <article ref={box} tabIndex={-1} data-card={card.key} aria-label={titleOf(card)} aria-current={selected ? "true" : undefined} onClick={onClick} className={`cursor-pointer leading-[normal] ${className(selected)}`}>
        {children}
        {acts.length > 0 && <CardMenu acts={acts} at={menuAt} onClose={() => setMenuAt(undefined)} onEscape={() => box.current?.focus()} />}
      </article>
    </PointMenuTrigger>
  );
}

type Shared = {
  projects: Project[];
  machines: MachineView[];
  selected: string | undefined;
  onPick: (card: FlowCard, event: MouseEvent) => void;
  counts: Map<string, number>;
};

function Row({ card, place, shared }: { card: FlowCard; place?: number; shared: Shared }) {
  const count = shared.counts.get(card.key);
  const high = card.ready?.high_priority === true;
  return (
    <Entry
      card={card}
      projects={shared.projects}
      selected={card.key === shared.selected}
      onPick={shared.onPick}
      className={(on) => `flex flex-col gap-1 border-b border-(--flow-border) px-2.5 py-2 last:border-b-0 ${on ? "outline-[1.5px] outline-offset-[-1.5px] outline-(--flow-accent) outline-solid" : ""}`}
    >
      <div className="flex items-center gap-1.5">
        {place !== undefined && <span className="font-flow-mono text-[11px] text-(--flow-dim)">{place}</span>}
        <Head card={card} projects={shared.projects} machines={shared.machines} />
        {(count !== undefined || high) && <span className="flex-1" />}
        <Unlocks count={count} />
        {high && <span className="text-[11px] text-(--flow-dim)">high</span>}
      </div>
      <h3 className="text-xs leading-4 font-normal break-words text-(--flow-text)">{titleOf(card)}</h3>
    </Entry>
  );
}

function Rows({ cards, from, shared, label }: { cards: FlowCard[]; from?: number; shared: Shared; label?: string }) {
  return (
    <div role="group" aria-label={label} className="flex flex-col overflow-hidden rounded-lg bg-(--flow-card) outline-1 outline-offset-[-0.5px] outline-(--flow-border) outline-solid">
      {cards.map((card, at) => (
        <Row key={card.key} card={card} place={from === undefined ? undefined : from + at} shared={shared} />
      ))}
    </div>
  );
}

function Next({ card, shared }: { card: FlowCard; shared: Shared }) {
  return (
    <Entry
      card={card}
      projects={shared.projects}
      selected={card.key === shared.selected}
      onPick={shared.onPick}
      className={(on) => `flex flex-col gap-2 rounded-lg bg-(--flow-card) p-3 outline-solid outline-(--flow-accent) ${on ? "outline-[1.5px] outline-offset-[-0.75px]" : "outline-1 outline-offset-[-0.5px]"}`}
    >
      <div className="flex items-center gap-1.5">
        <span className="font-flow-mono text-[10px] font-semibold tracking-[1.5px] text-(--flow-accent-text)">NEXT</span>
        <span className="flex-1" />
        <Head card={card} projects={shared.projects} machines={shared.machines} />
        <Unlocks count={shared.counts.get(card.key)} />
      </div>
      <h3 className="text-sm leading-[19px] font-semibold break-words text-(--flow-text)">{titleOf(card)}</h3>
      <div data-meta className="text-[11px] text-(--flow-dim)">
        {card.ready?.high_priority ? "high priority" : "normal"}
      </div>
    </Entry>
  );
}

function GroupRow({ name, count, line, shown, onToggle }: { name: string; count: number; line: string; shown: boolean; onToggle: () => void }) {
  return (
    <div role="group" aria-label={name} className="relative flex flex-col gap-0.5 rounded-lg px-3 py-2 leading-[normal] outline-1 outline-offset-[-0.5px] outline-(--flow-border) outline-dashed">
      <div className="flex items-center gap-1.5">
        <span className="text-[12px] text-(--flow-muted)">{name}</span>
        <span className="font-flow-mono text-[11px] text-(--flow-dim)">{count}</span>
        <span className="flex-1" />
        <button type="button" aria-expanded={shown} onClick={onToggle} className="cursor-pointer text-[12px] font-medium text-(--flow-muted) after:absolute after:inset-0 after:content-['']">
          {shown ? "Hide" : "Show"}
        </button>
      </div>
      <span className="text-[11px] text-(--flow-dim)">{line}</span>
    </div>
  );
}

export function UpNext({
  cards,
  board,
  projects,
  machines,
  phone,
  open,
  onOpen,
  selected,
  onPick,
}: {
  cards: FlowCard[];
  board: FlowBoard;
  projects: Project[];
  machines: MachineView[];
  phone: boolean;
  open: boolean;
  onOpen: () => void;
  selected: string | undefined;
  onPick: (card: FlowCard, event: MouseEvent) => void;
}) {
  const shown = useShownGroups();
  const { next, then, more, postponed, waiting } = upNextQueue(cards, board, { phone, open, shown });
  const shared: Shared = { projects, machines, selected, onPick, counts: unlocks(cards, projects) };
  const top = waiting === undefined ? undefined : topBlocker(waiting.cards);
  return (
    <>
      {next !== undefined && <Next card={next} shared={shared} />}
      {then.length > 0 && (
        <>
          <span className="px-0.5 pt-1 font-flow-mono text-[10px] leading-[normal] tracking-[1.5px] text-(--flow-muted)">THEN</span>
          <Rows cards={then} from={2} shared={shared} label="Then" />
        </>
      )}
      {more > 0 && (
        <button type="button" onClick={onOpen} className="flex rounded-lg px-3 py-2 text-left text-xs leading-[normal] text-(--flow-muted) outline-1 outline-offset-[-0.5px] outline-(--flow-border) outline-dashed">
          {more} more ready
        </button>
      )}
      {postponed.cards.length > 0 && (
        <>
          <GroupRow name="Postponed" count={postponed.cards.length} line="Labelled postponed, so the factory skips them" shown={shown.postponed} onToggle={() => showGroup("postponed", !shown.postponed)} />
          {postponed.rows.length > 0 && <Rows cards={postponed.rows} shared={shared} label="Postponed entries" />}
        </>
      )}
      {waiting !== undefined && top !== undefined && (
        <>
          <GroupRow name="Waiting on another issue" count={waiting.cards.length} line={`${top.blocker} holds back ${top.count}`} shown={shown.waiting} onToggle={() => showGroup("waiting", !shown.waiting)} />
          {waiting.groups.map((group) => (
            <div key={group.key} className="flex flex-col gap-2">
              <span className="flex items-center gap-1.5 px-0.5 pt-1 leading-[normal]">
                <span className="font-flow-mono text-[10px] tracking-[1.5px] text-(--flow-dim)">{group.id === undefined ? "OTHER" : "AFTER"}</span>
                {group.id !== undefined && <span className="font-flow-mono text-xs font-semibold text-(--flow-text)">{group.id}</span>}
              </span>
              <Rows cards={group.cards} shared={shared} label={group.id === undefined ? "Other" : `After ${group.id}`} />
            </div>
          ))}
        </>
      )}
    </>
  );
}
