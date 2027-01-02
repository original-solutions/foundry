import { type MouseEvent, type ReactNode, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { flushSync } from "react-dom";
import type { Project } from "../api";
import type { MachineView } from "../fleet";
import { useExperiment } from "../experiments";
import { issueShown } from "../factory";
import { readStored, store } from "../storage";
import { PointMenuTrigger } from "../TerminalMenu";
import { about, type Ahead } from "./ahead";
import { type Group, groupsOf } from "./BlockedView";
import { CardMenu, type LabelChoices, LabelMenuButton, useCardActs } from "./CardMenu";
import { ChangeFlag } from "./ChangeFlag";
import { Head, INNER, ReadyReason } from "./FlowCard";
import { changeLabels, type LabelAsk, type LabelChange, useLabels } from "./labels";
import { BUTTON, look } from "./look";
import { type FlowCard, topBlocker, unlocks, upNextGroups } from "./place";
import { titleOf } from "./cardText";
import { type Unlocked, unlockedBy } from "./mergeFacts";
import { createListeners } from "../listeners";

export type QueueGroup = "postponed" | "waiting";

const KEYS: Record<QueueGroup, string> = { postponed: "flow.upnext.postponed", waiting: "flow.upnext.waiting" };

const THEN_UNTIL = 15;
const PHONE_UNTIL = 5;

const unkept: Partial<Record<QueueGroup, boolean>> = {};
const { subscribe, tell } = createListeners();

const shownNow = (group: QueueGroup): boolean => unkept[group] ?? readStored(KEYS[group]) === "shown";

export function showGroup(group: QueueGroup, shown: boolean) {
  if (store(KEYS[group], shown ? "shown" : "hidden")) delete unkept[group];
  else unkept[group] = shown;
  tell();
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

function upNextQueue(cards: FlowCard[], opts: QueueOpts): Queue {
  const groups = upNextGroups(cards);
  const [next, ...rest] = groups.claimable;
  const until = (opts.phone ? PHONE_UNTIL : THEN_UNTIL) - 1;
  const more = opts.open ? 0 : Math.max(0, rest.length - until);
  return {
    next,
    then: more > 0 ? rest.slice(0, until) : rest,
    more,
    postponed: { cards: groups.postponed, rows: opts.shown.postponed ? groups.postponed : [] },
    waiting: opts.phone ? undefined : { cards: groups.waiting, groups: opts.shown.waiting ? groupsOf(groups.waiting) : [] },
  };
}

export function upNextOrder(cards: FlowCard[], opts: QueueOpts): FlowCard[] {
  const queue = upNextQueue(cards, opts);
  return [...(queue.next === undefined ? [] : [queue.next]), ...queue.then, ...queue.postponed.rows, ...(queue.waiting?.groups ?? []).flatMap((group) => group.cards)];
}

const namesUnder = ({ next, then }: Queue, cards: FlowCard[], projects: Project[]): Map<FlowCard, Unlocked[]> =>
  new Map([...(next === undefined ? [] : [next]), ...then].map((card) => [card, unlockedBy(card, cards, projects).filter((one) => one.card.project === card.project)]));

export function firstNamed(cards: FlowCard[], projects: Project[], opts: QueueOpts): FlowCard | undefined {
  return [...namesUnder(upNextQueue(cards, opts), cards, projects)].find(([, names]) => names.length > 0)?.[0];
}

function Unlocks({ count }: { count: number | undefined }) {
  if (count === undefined) return null;
  return <span className="shrink-0 rounded-[10px] px-[7px] py-px text-[11px] leading-[normal] font-medium text-(--flow-accent-text) outline-1 outline-offset-[-0.5px] outline-(--flow-accent-line) outline-solid">{`unlocks ${count}`}</span>;
}

const NAMED = 5;

function Names({ card, names }: { card: FlowCard; names: Unlocked[] }) {
  const [all, setAll] = useState(false);
  const list = useRef<HTMLUListElement>(null);
  const showAll = () => {
    flushSync(() => setAll(true));
    list.current?.children[NAMED]?.querySelector<HTMLElement>("[data-name]")?.focus();
  };
  return (
    <div data-unlocked className="flex cursor-auto flex-col items-start gap-1 text-xs leading-4">
      <ul ref={list} aria-label={`Unlocked by ${card.issue === undefined ? titleOf(card) : issueShown(card.issue)}`} className="flex w-full flex-col">
        {(all ? names : names.slice(0, NAMED)).map(({ card: one, also }) => (
          <li key={one.key} className="group/name relative flex gap-1.5 py-0.5 pl-5">
            <span aria-hidden className="absolute top-0 bottom-0 left-[3px] w-px bg-(--set-ok-text) group-last/name:bottom-auto group-last/name:h-2.5" />
            <span aria-hidden className="absolute top-2 left-[1px] size-[5px] rounded-full bg-(--set-ok-text)" />
            <span aria-hidden className="absolute top-2.5 left-[3px] h-px w-3 bg-(--set-ok-text)" />
            {one.issue === undefined ? null : one.issueUrl === undefined ? (
              <span data-name tabIndex={-1} className="shrink-0 self-start font-flow-mono text-[11px] text-(--set-ok-text)">
                {issueShown(one.issue)}
              </span>
            ) : (
              <a data-name href={one.issueUrl} target="_blank" rel="noreferrer" className="shrink-0 self-start font-flow-mono text-[11px] text-(--set-ok-text) hover:underline">
                {issueShown(one.issue)}
              </a>
            )}
            <span className="flex min-w-0 flex-1 flex-wrap gap-x-1.5">
              <span className="min-w-0 break-words text-(--flow-text)">{titleOf(one)}</span>
              {also.length > 0 && <span className="min-w-0 break-words text-(--flow-warn)">{`still after ${also.join(", ")}`}</span>}
            </span>
          </li>
        ))}
      </ul>
      {!all && names.length > NAMED && (
        <button type="button" onClick={showAll} className="ml-5 cursor-pointer font-medium text-(--flow-muted) hover:text-(--flow-text) pointer-coarse:min-h-8">
          {`${names.length - NAMED} more`}
        </button>
      )}
    </div>
  );
}

function Entry({
  card,
  projects,
  choices,
  selected,
  onPick,
  className,
  children,
}: {
  card: FlowCard;
  projects: Project[];
  choices: LabelChoices | undefined;
  selected: boolean;
  onPick: (card: FlowCard, event: MouseEvent) => void;
  className: (selected: boolean) => string;
  children: ReactNode;
}) {
  const [menuAt, setMenuAt] = useState<{ x: number; y: number }>();
  const box = useRef<HTMLElement>(null);
  const acts = useCardActs(card, projects, () => {});
  const menu = acts.length > 0 || choices !== undefined;
  const onClick = (event: MouseEvent) => {
    if (!(event.target instanceof Element) || event.target.closest(`${INNER}, [data-unlocked]`) || !box.current?.contains(event.target)) return;
    onPick(card, event);
  };
  return (
    <PointMenuTrigger open={menu ? setMenuAt : undefined}>
      <article ref={box} tabIndex={-1} data-card={card.key} aria-label={titleOf(card)} aria-current={selected ? "true" : undefined} onClick={onClick} className={`relative scroll-my-16 cursor-pointer leading-[normal] ${className(selected)}`}>
        {children}
        {menu && <CardMenu acts={acts} choices={choices} at={menuAt} onClose={() => setMenuAt(undefined)} onEscape={() => box.current?.focus()} />}
      </article>
    </PointMenuTrigger>
  );
}

function StartsIn({ left, words = false }: { left: number | undefined; words?: boolean }) {
  if (left === undefined) return null;
  return (
    <>
      <span className="sr-only">{`Likely to start in about ${about(left)}`}</span>
      <span aria-hidden data-starts title="Likely to start then, when a slot frees" className="hidden shrink-0 font-flow-mono text-[11px] text-(--flow-accent-text) group-focus-within/column:inline group-hover/column:inline max-md:inline pointer-coarse:inline">
        {`${words ? "starts in " : ""}~${about(left)}`}
      </span>
    </>
  );
}

type Shared = {
  projects: Project[];
  machines: MachineView[];
  selected: string | undefined;
  onPick: (card: FlowCard, event: MouseEvent) => void;
  counts: Map<string, number>;
  unlocked: Map<FlowCard, Unlocked[]> | undefined;
  starts: Ahead["starts"];
  choices: (card: FlowCard) => LabelChoices | undefined;
  picked: Set<string> | undefined;
  onCheck: (card: FlowCard) => void;
};

const countOf = (card: FlowCard, shared: Shared, names: Unlocked[] | undefined) => (names === undefined ? shared.counts.get(card.key) : names.length || undefined);

type Bulk = "High" | "Normal" | "Postpone" | "Release";

const BULK: Record<Bulk, { change: LabelChange; applies: (card: FlowCard) => boolean }> = {
  High: { change: { priority: "high" }, applies: (card) => card.ready?.high_priority !== true },
  Normal: { change: { priority: "normal" }, applies: (card) => card.ready?.high_priority === true },
  Postpone: { change: { postponed: true }, applies: (card) => card.ready?.postponed !== true },
  Release: { change: { postponed: false }, applies: (card) => card.ready?.postponed === true },
};

const askOf = (card: FlowCard, change: LabelChange): LabelAsk | undefined => (card.kind === "ready" && card.ready !== undefined && card.project !== undefined && card.issue !== undefined ? { project: card.project, issue: card.issue, change } : undefined);

function Check({ card, shared }: { card: FlowCard; shared: Shared }) {
  if (shared.picked === undefined) return null;
  return <input type="checkbox" aria-label={`Select ${titleOf(card)}`} checked={shared.picked.has(card.key)} onChange={() => shared.onCheck(card)} onKeyDown={(event) => event.key === "Escape" && event.preventDefault()} className="size-3.5 shrink-0 cursor-pointer accent-(--flow-accent)" />;
}

function SelectBar({ count, busy, onBulk, onDone }: { count: number; busy: boolean; onBulk: (bulk: Bulk) => void; onDone: () => void }) {
  return (
    <div className="flex flex-wrap items-center gap-1.5 rounded-lg bg-(--flow-card) px-2.5 py-2 leading-[normal] outline-1 outline-offset-[-0.5px] outline-(--flow-border) outline-solid">
      <span className="text-xs text-(--flow-muted)">{`${count} selected`}</span>
      <span className="flex-1" />
      {(Object.keys(BULK) as Bulk[]).map((bulk) => (
        <button key={bulk} type="button" disabled={busy} onClick={() => onBulk(bulk)} className={`${look(false)} cursor-pointer disabled:cursor-default disabled:opacity-50`}>
          {bulk}
        </button>
      ))}
      <button type="button" onClick={onDone} className={`${BUTTON} cursor-pointer text-(--flow-muted)`}>
        Done
      </button>
    </div>
  );
}

const GIVES_WAY = "pointer-fine:md:max-xl:group-focus-within/column:hidden pointer-fine:md:max-xl:group-hover/column:hidden";

function Row({ card, place, shared }: { card: FlowCard; place?: number; shared: Shared }) {
  const names = shared.unlocked?.get(card);
  const count = countOf(card, shared, names);
  const high = card.ready?.high_priority === true;
  const starts = shared.starts.get(card.key);
  return (
    <Entry
      card={card}
      projects={shared.projects}
      choices={shared.choices(card)}
      selected={card.key === shared.selected}
      onPick={shared.onPick}
      className={(on) => `flex flex-col gap-1 border-b border-(--flow-border) px-2.5 py-2 last:border-b-0 ${on ? "outline-[1.5px] outline-offset-[-1.5px] outline-(--flow-accent) outline-solid" : ""}`}
    >
      <div className={`flex items-center gap-1.5 ${starts === undefined ? "" : "pointer-coarse:flex-wrap"}`}>
        <Check card={card} shared={shared} />
        {place !== undefined && <span className={`font-flow-mono text-[11px] text-(--flow-dim) ${starts === undefined ? "" : GIVES_WAY}`}>{place}</span>}
        <Head card={card} projects={shared.projects} machines={shared.machines} />
        <ChangeFlag card={card} inline />
        <StartsIn left={starts} />
        {(count !== undefined || high) && <span className="flex-1" />}
        <Unlocks count={count} />
        {high && <span className={`text-[11px] text-(--flow-dim) ${starts === undefined ? "" : GIVES_WAY}`}>high</span>}
      </div>
      <h3 className="text-xs leading-4 font-normal break-words text-(--flow-text)">{titleOf(card)}</h3>
      {names && names.length > 0 && <Names card={card} names={names} />}
      {place !== undefined && <ReadyReason card={card} />}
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
  const choices = shared.choices(card);
  const names = shared.unlocked?.get(card);
  const meta = card.ready?.high_priority ? "high priority" : "normal";
  return (
    <Entry
      card={card}
      projects={shared.projects}
      choices={choices}
      selected={card.key === shared.selected}
      onPick={shared.onPick}
      className={(on) => `flex flex-col gap-2 rounded-lg bg-(--flow-card) p-3 outline-solid outline-(--flow-accent) ${on ? "outline-[1.5px] outline-offset-[-0.75px]" : "outline-1 outline-offset-[-0.5px]"}`}
    >
      <ChangeFlag card={card} />
      <div className="flex items-center gap-1.5">
        <Check card={card} shared={shared} />
        <span className="font-flow-mono text-[10px] font-semibold tracking-[1.5px] text-(--flow-accent-text)">NEXT</span>
        <span className="flex-1" />
        <Head card={card} projects={shared.projects} machines={shared.machines} />
        <Unlocks count={countOf(card, shared, names)} />
      </div>
      <h3 className="text-sm leading-[19px] font-semibold break-words text-(--flow-text)">{titleOf(card)}</h3>
      {names && names.length > 0 && <Names card={card} names={names} />}
      <ReadyReason card={card} />
      <div data-meta className="flex items-baseline gap-2 text-[11px] text-(--flow-dim)">
        {choices === undefined ? meta : <LabelMenuButton choices={choices}>{meta}</LabelMenuButton>}
        <StartsIn left={shared.starts.get(card.key)} words />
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
  projects,
  machines,
  phone,
  open,
  onOpen,
  selected,
  starts,
  onPick,
}: {
  cards: FlowCard[];
  projects: Project[];
  machines: MachineView[];
  phone: boolean;
  open: boolean;
  onOpen: () => void;
  selected: string | undefined;
  starts: Ahead["starts"];
  onPick: (card: FlowCard, event: MouseEvent) => void;
}) {
  const shown = useShownGroups();
  const { alert } = useLabels();
  const [picked, setPicked] = useState<Set<string>>();
  const [busy, setBusy] = useState(false);
  const naming = useExperiment("unlocks");
  const queue = upNextQueue(cards, { phone, open, shown });
  const { next, then, more, postponed, waiting } = queue;
  const selecting = picked !== undefined;
  useEffect(() => {
    if (!selecting) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      if (event.target instanceof Element && event.target.closest("[role=menu], [role=dialog]")) return;
      setPicked(undefined);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [selecting]);
  const choices = (card: FlowCard): LabelChoices | undefined => {
    const ask = askOf(card, {});
    if (ask === undefined) return undefined;
    return {
      high: card.ready?.high_priority === true,
      postponed: card.ready?.postponed === true,
      onChange: (change) => void changeLabels([{ ...ask, change }]),
      onSelect: () => setPicked((was) => new Set([...(was ?? []), card.key])),
    };
  };
  const onCheck = (card: FlowCard) =>
    setPicked((was) => {
      if (was === undefined) return was;
      const now = new Set(was);
      if (!now.delete(card.key)) now.add(card.key);
      return now;
    });
  const shared: Shared = { projects, machines, selected, onPick, counts: unlocks(cards, projects), unlocked: naming ? namesUnder(queue, cards, projects) : undefined, starts, choices, picked, onCheck };
  const top = waiting === undefined ? undefined : topBlocker(waiting.cards);
  const onBulk = (bulk: Bulk) => {
    if (picked === undefined) return;
    const { change, applies } = BULK[bulk];
    const listed = [...(next === undefined ? [] : [next]), ...then, ...postponed.rows, ...(waiting?.groups ?? []).flatMap((group) => group.cards)];
    const asks = listed.filter((card) => picked.has(card.key) && applies(card)).flatMap((card) => askOf(card, change) ?? []);
    if (asks.length === 0) {
      setPicked(undefined);
      return;
    }
    setBusy(true);
    void changeLabels(asks, true).finally(() => {
      setBusy(false);
      setPicked(undefined);
    });
  };
  return (
    <>
      {alert !== undefined && (
        <p role="alert" className="px-0.5 text-xs text-(--flow-err)">
          {alert}
        </p>
      )}
      {picked !== undefined && <SelectBar count={picked.size} busy={busy} onBulk={onBulk} onDone={() => setPicked(undefined)} />}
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
