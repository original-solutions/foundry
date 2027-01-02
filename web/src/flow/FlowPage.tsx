import "./flow.css";
import { Link, useNavigate, useRouter, useSearch } from "@tanstack/react-router";
import { type MouseEvent, useCallback, useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { FactoryOverview, FactoryStatus, MachineHeld, ManualWorkspace, PoolMode, SharedSettings } from "../api";
import { showsLaunchpad, useCreateWorkspace } from "../Composer";
import { Dismissed, type DismissedRow } from "../Dismissal";
import { useExperiment } from "../experiments";
import { useFactoryOverview } from "../factory";
import { IN_CONTACT } from "../contact";
import type { MachineView } from "../fleet";
import { useFleetView } from "../FleetView";
import { FlaskConicalIcon } from "../icons";
import { Launchpad } from "../Launchpad";
import { lookAtColumn } from "./columnInView";
import { MD, useMediaQuery } from "../media";
import { lostFocus, useFocusBack } from "../Modal";
import { holdBoardFocus, releaseBoardFocus } from "../panes";
import { useShell } from "../pages";
import { FlowCard, focusCard } from "./FlowCard";
import { aheadOf } from "./ahead";
import { FlowBody } from "./FlowBody";
import { waitsFor } from "./holds";
import { HoldsButton, HoldsList, HoldsView } from "./HoldsView";
import { clearFlowFilter, filterBoard, filterOn, type FlowFilter, matches, setFlowFilter, useFlowFilter } from "./filter";
import { LucideChevronDown } from "./icons";
import { factoryWatched } from "../factoryReadout";
import { QueueLines } from "./QueueLines";
import { queueLines } from "./queueLine";
import { followed, idOf, lookAt, useChanges } from "./changes";
import { FlowColumn } from "./FlowColumn";
import { FlowPeek } from "./FlowPeek";
import { bringCard, pageInView } from "./PhoneColumns";
import { NeedView, WalkButton } from "./NeedView";
import { needOf, needTitle } from "./needText";
import { STAGE_DOT } from "./look";
import { BUILDING_SHOWN, type Column, COLUMN_NAMES, COLUMNS, type FlowBoard, type FlowCard as Placed, headers, upNextGroups } from "./place";
import { type QueueGroup, showGroup, UpNext, upNextOrder, useShownGroups } from "./UpNext";
import { useNow } from "../StepsPanel";
import { NO_RUN_SLOT } from "../generated/limits";
import { slow } from "./lanes";
import { reachIn, strandedOn } from "./reach";
import { factoryUsed, slotsQualifier, SlotsStrip } from "./SlotsStrip";
import { SLOTS_VIEW, SlotsView, useSlotsView } from "./SlotsView";
import { useFlowAttention } from "./attention";
import { useBoard, useShowCard } from "./useFlowBoard";
import { typing } from "../shortcut";
import { leadOf, titleOf } from "./cardText";
import { recordViewed } from "./recent";
import { RecentStrip } from "./RecentStrip";

declare module "@tanstack/history" {
  interface HistoryState {
    blockedPushed?: true;
    browsing?: true;
    focusCard?: true;
    peekClosed?: true;
  }
}

const LOOK: Record<Column, { label: string; dot: string; tone?: string; shown?: number }> = {
  need: { label: "NEED YOU", dot: STAGE_DOT.need, tone: "text-(--flow-accent-text)" },
  next: { label: "UP NEXT", dot: STAGE_DOT.next },
  building: { label: "BUILDING", dot: STAGE_DOT.building, shown: BUILDING_SHOWN },
  gate: { label: "GATE", dot: STAGE_DOT.gate },
  merge: { label: "READY FOR MERGE", dot: STAGE_DOT.merge, tone: "text-(--flow-ok)" },
};

export const factoryIn = (settings: SharedSettings, factory: Record<string, FactoryStatus> | undefined) => settings.projects.every((p) => !factoryWatched(settings, p.id) || factory?.[p.id] !== undefined);

function poolMode(overview: FactoryOverview | undefined, settings: SharedSettings): PoolMode | undefined {
  const factory = overview?.settings ?? settings.factory;
  return factory && (factory.pool ?? "ignore");
}

const ASIDE = "cursor-pointer whitespace-nowrap text-(--flow-warn) hover:underline";

const view = (card: Placed) => recordViewed(card, titleOf(card));

const hasPeek = (card: Placed) => card.kind === "run" || card.kind === "manual";

const leftOf = (card: Placed): Placed => ({
  ...card,
  title: titleOf(card),
  workspaces: [],
  terminals: [],
  shadows: undefined,
  lead: undefined,
  run: undefined,
  ended: undefined,
  ready: undefined,
  reasons: undefined,
  items: [],
});

export function boardKey(event: KeyboardEvent): boolean {
  if (event.metaKey || event.ctrlKey || event.altKey || typing(event.target)) return false;
  const target = event.target instanceof Element ? event.target : null;
  if (target?.closest("[role=dialog], [role=menu]")) return false;
  if ((event.key === " " || event.key === "Enter") && target?.closest("a, button, input, summary, [role=button], [role=menuitem], [role=link]")) return false;
  return true;
}

const SELECT =
  "h-7 w-full cursor-pointer appearance-none overflow-hidden rounded-md bg-(--flow-card) pr-7 pl-2.5 font-flow text-xs leading-[normal] text-ellipsis whitespace-nowrap outline-1 outline-offset-[-0.5px] not-focus-visible:outline-(--flow-border) outline-solid max-md:h-11 max-md:rounded-lg max-md:pr-9 max-md:pl-3.5 max-md:text-base";

function FilterSelect({ label, all, value, options, onPick }: { label: string; all: string; value: string | undefined; options: { id: string; name: string }[]; onPick: (id: string | undefined) => void }) {
  const chosen = value !== undefined && options.some((option) => option.id === value);
  return (
    <div className="relative shrink-0 md:w-40 max-md:min-w-0 max-md:flex-1">
      <select
        aria-label={label}
        value={chosen ? value : ""}
        onChange={(event) => onPick(event.target.value === "" ? undefined : event.target.value)}
        className={`${SELECT} ${chosen ? "text-(--flow-text)" : "text-(--flow-muted)"}`}
      >
        <option value="" className="bg-(--flow-card) text-(--flow-muted)">
          {all}
        </option>
        {options.map((option) => (
          <option key={option.id} value={option.id} className="bg-(--flow-card) text-(--flow-text)">
            {option.name}
          </option>
        ))}
      </select>
      <LucideChevronDown className="pointer-events-none absolute top-1/2 right-2 size-3.5 -translate-y-1/2 max-md:right-3 max-md:size-4" />
    </div>
  );
}

function FilterRow({ filter, projects, machines, onLost }: { filter: FlowFilter; projects: SharedSettings["projects"]; machines: MachineView[]; onLost: () => void }) {
  const row = useRef<HTMLElement>(null);
  const focusBack = useFocusBack();
  const clear = () => {
    if (!focusBack(row.current)) onLost();
    clearFlowFilter();
  };
  return (
    <section ref={row} aria-label="Filter" className="flex items-center gap-2 max-md:px-4 max-md:pt-4">
      <FilterSelect
        label="Filter by project"
        all="All projects"
        value={filter.project}
        options={projects}
        onPick={(project) => setFlowFilter({ ...filter, project })}
      />
      <FilterSelect
        label="Filter by machine"
        all="All machines"
        value={filter.machine}
        options={machines}
        onPick={(machine) => setFlowFilter({ ...filter, machine })}
      />
      {filterOn(filter) && (
        <button
          type="button"
          onClick={clear}
          className="h-7 shrink-0 cursor-pointer px-1 font-flow text-xs leading-[normal] whitespace-nowrap text-(--flow-muted) hover:underline max-md:h-11 max-md:text-base"
        >
          Clear
        </button>
      )}
    </section>
  );
}

function moreText(column: Column, hidden: Placed[]): string | undefined {
  return column === "building" ? `${hidden.length} more building` : undefined;
}

function LabsLink() {
  return (
    <Link to="/settings/$category" params={{ category: "labs" }} className="flex w-fit items-center gap-1.5 self-start rounded-md px-1 py-1.5 text-xs leading-[normal] text-(--flow-muted) hover:text-(--flow-text) max-md:min-h-10">
      <FlaskConicalIcon size="size-3.5" />
      Labs settings
    </Link>
  );
}

export function FlowPage({
  factory,
  machines,
  held,
  here,
  settings,
  hostWorkspaces,
  onCreated,
  onMenu,
  remembering = false,
}: {
  factory: Record<string, FactoryStatus> | undefined;
  machines: MachineView[];
  held: Record<string, MachineHeld>;
  here: string | undefined;
  settings: SharedSettings;
  hostWorkspaces: ManualWorkspace[] | undefined;
  onCreated: (session: string, warning: string | null) => void;
  onMenu: () => void;
  remembering?: boolean;
}) {
  const overview = useFactoryOverview(factory, settings.seq);
  const firstLaunch = useCreateWorkspace();
  const workspaces = machines.flatMap((m) => m.workspaces);
  const launchpad = showsLaunchpad({ workspaces, hostWorkspaces, factory }, firstLaunch, (s) => s.runs.length > 0 || s.held_up.length > 0 || s.ready.length > 0);
  const mine = here ? held[here] : undefined;
  const all = useBoard();
  const filter = useFlowFilter();
  const [lift, setLift] = useState(false);
  const board = useMemo(() => (lift ? all : filterBoard(all, filter)), [all, filter, lift]);
  if (lift && !filterOn(filter)) setLift(false);
  useEffect(() => {
    if (lift) clearFlowFilter();
  }, [lift]);
  const { items: attention, error: attentionError } = useFlowAttention();
  const { stale, contact = IN_CONTACT } = useFleetView();
  const reachOf = useMemo(() => reachIn(machines, contact), [machines, contact]);
  const now = useNow(30_000);
  const ahead = useMemo(() => aheadOf(all, factory, now, (card) => reachOf(card) !== undefined), [all, factory, now, reachOf]);
  const dismissed = dismissedRows(board);
  const lines = queueLines(factory, settings.projects, lift ? {} : filter);
  const header = headers(board, now, overview.data?.settings.max_gates);
  const navigate = useNavigate();
  const showCard = useShowCard();
  const router = useRouter();
  const [opened, setOpened] = useState<ReadonlySet<Column>>(new Set());
  const [chosen, setChosen] = useState<{ key: string; id: string; peek: boolean }>();
  const [stepped, setStepped] = useState<{ key?: string }>();
  const [peekOpen, setPeekOpen] = useState(false);
  const [facing, setFacing] = useState<{ key: string; id: string }>();
  const phone = !useMediaQuery(MD, true);
  const [slotsOpen, setSlotsOpen] = useSlotsView();
  const slotsToggle = useRef<HTMLButtonElement>(null);
  const slowBuilding = slow(board.columns.building, factory);
  const shownGroups = useShownGroups();
  const naming = useExperiment("unlocks");
  const blocked = useMemo(() => upNextGroups(board.columns.next).waiting, [board]);
  const waiting = new Set(blocked);
  const anyBlocked = blocked.length > 0;
  const anyHeld = anyBlocked || waitsFor(board.columns.next).some(({ reason }) => reason !== NO_RUN_SLOT);
  const [holdsOpen, setHoldsOpen] = useState(false);
  if (holdsOpen && (phone || launchpad)) setHoldsOpen(false);
  const drawn = (id: Column) => (phone && id === "next" ? board.columns.next.filter((c) => !waiting.has(c)) : board.columns[id]);
  const cut = (id: Column) => {
    if (id === "next") return upNextOrder(board.columns.next, { phone, open: opened.has(id), shown: shownGroups });
    const cards = drawn(id);
    const shown = LOOK[id].shown;
    return shown === undefined || opened.has(id) ? cards : cards.slice(0, shown);
  };
  const selected = chosen && followed(board, chosen.key, chosen.id);
  const follow = (card: Placed) => setChosen({ key: card.key, id: idOf(card), peek: hasPeek(card) });
  const choose = (card: Placed) => {
    if (card.key !== selected?.key) follow(card);
  };
  if (selected !== undefined && hasPeek(selected) !== chosen?.peek) {
    follow(selected);
    setPeekOpen(false);
  }
  const order = launchpad ? [] : COLUMNS.flatMap(cut);
  const asked = useSearch({ from: "__root__", select: (s) => s.card });
  const blockedParam = useSearch({ from: "__root__", select: (s) => s.blocked });
  const [took, setTook] = useState<string>();
  const [found, setFound] = useState<{ key: string; column: Column }>();
  const [tookBlocked, setTookBlocked] = useState<boolean>();
  const [wasOpen, setWasOpen] = useState(() => blockedParam !== undefined && phone && anyBlocked);
  const [reveal, setReveal] = useState<{ group: QueueGroup }>();
  useEffect(() => {
    if (reveal !== undefined) showGroup(reveal.group, true);
  }, [reveal]);
  if (asked !== took && !remembering) {
    setTook(asked);
    if (asked !== undefined) setFacing(undefined);
    const card = asked === undefined ? undefined : COLUMNS.flatMap((id) => all.columns[id]).find((c) => c.key === asked);
    if (card && !lift && !matches(card, filter)) setLift(true);
    if (card && phone && card.column === "next" && card.blocked && card.ready?.postponed !== true) {
      setChosen(undefined);
      setPeekOpen(false);
      setTookBlocked(true);
      setWasOpen(true);
    } else if (card) {
      setTookBlocked(false);
      setWasOpen(false);
      choose(card);
      setFound({ key: card.key, column: card.column });
      setPeekOpen(hasPeek(card) && router.history.location.state.peekClosed !== true);
      setOpened((was) => new Set(was).add(card.column));
      if (router.history.location.state.focusCard === true) setStepped({ key: card.key });
      const group = card.column !== "next" ? undefined : card.ready?.postponed === true ? "postponed" : card.blocked ? "waiting" : undefined;
      if (group !== undefined && !shownGroups[group]) setReveal({ group });
    } else {
      setTookBlocked(undefined);
    }
  }
  const settling = asked !== undefined && asked === took && tookBlocked !== undefined;
  const blockedOpen = (settling ? tookBlocked : blockedParam !== undefined) && phone && anyBlocked;
  const [backs, setBacks] = useState(0);
  if (wasOpen !== blockedOpen) {
    setWasOpen(blockedOpen);
    if (wasOpen) setBacks((n) => n + 1);
  }
  const viewAsked = useEffectEvent((key: string) => {
    if (router.history.location.state.browsing === true && tookBlocked !== true) return;
    const card = followed(all, key, undefined);
    if (card) view(card);
  });
  useEffect(() => {
    if (asked === undefined || asked !== took) return;
    viewAsked(asked);
    void navigate({ to: ".", search: (s) => ({ ...s, card: undefined, edit: undefined, ...(tookBlocked === undefined ? {} : { blocked: tookBlocked ? (1 as const) : undefined }) }), replace: true });
  }, [asked, took, tookBlocked, navigate]);
  const statusesIn = factoryIn(settings, factory);
  const keepsBlocked = phone && (anyBlocked || !statusesIn);
  useEffect(() => {
    if (blockedParam !== undefined && !keepsBlocked && !settling && !remembering) void navigate({ to: ".", search: (s) => ({ ...s, blocked: undefined }), replace: true });
  }, [blockedParam, keepsBlocked, settling, remembering, navigate]);
  const closing = useRef(false);
  useEffect(() => {
    if (blockedParam === undefined) closing.current = false;
  }, [blockedParam]);
  const openBlocked = () => void navigate({ to: ".", search: (s) => ({ ...s, blocked: 1 }), state: { blockedPushed: true } });
  const closeBlocked = () => {
    if (closing.current) return;
    closing.current = true;
    if (router.history.location.state.blockedPushed === true) router.history.back();
    else void navigate({ to: ".", search: (s) => ({ ...s, blocked: undefined }), replace: true });
  };
  const peeking = peekOpen && selected !== undefined && hasPeek(selected) ? selected : undefined;
  const [last, setLast] = useState<Placed>();
  if (peeking !== undefined && peeking !== last) setLast(peeking);
  const [rowHeld, setRowHeld] = useState(false);
  const left = useMemo(() => (last && peekOpen && rowHeld && chosen && selected === undefined && followed(all, chosen.key, chosen.id) === undefined ? leftOf(last) : undefined), [last, peekOpen, rowHeld, chosen, selected, all]);
  if (chosen !== undefined && selected === undefined && left === undefined) {
    setChosen(undefined);
    setPeekOpen(false);
  }
  const faced = facing && followed(all, facing.key, facing.id);
  const face = (card: Placed) => {
    view(card);
    setFacing({ key: card.key, id: idOf(card) });
  };
  const peekCard = peeking ?? left;
  const [reviewed, setReviewed] = useState<{ key: string }>();
  if (reviewed && reviewed.key !== peekCard?.key) setReviewed(undefined);
  const shown = faced ?? peeking;
  const peeked = shown && idOf(shown);
  const { changes } = useChanges();
  useEffect(() => {
    if (peeked !== undefined && changes.some((one) => one.id === peeked)) lookAt([peeked]);
  }, [peeked, changes]);
  const openLead = useCallback(
    (card: Placed) => {
      const lead = leadOf(card);
      if (lead === undefined) return;
      view(card);
      lookAt([idOf(card)]);
      void navigate({ to: "/terminals/$terminalId", params: { terminalId: lead } });
    },
    [navigate],
  );
  const openIssue = (card: Placed) => {
    if (card.issueUrl === undefined) return;
    view(card);
    lookAt([idOf(card)]);
    window.open(card.issueUrl, "_blank", "noopener,noreferrer");
  };
  const dismissing = useRef(false);
  const notePress = () => {
    dismissing.current = document.querySelector('[role="menu"][data-state="open"]') !== null;
  };
  const pick = (card: Placed, event: MouseEvent, keep = false) => {
    if (event.metaKey || event.ctrlKey) {
      openLead(card);
      return;
    }
    if (card.kind === "ready") {
      openIssue(card);
      return;
    }
    if (!hasPeek(card)) return;
    if (!keep && (event.detail > 1 || dismissing.current)) return;
    if (!keep && peeking?.key === card.key) {
      closePeek(true);
      return;
    }
    view(card);
    choose(card);
    setPeekOpen(true);
  };
  const walkNeeds = () => {
    const need = board.columns.need;
    if (need.length === 0) return;
    if (peeking) view(peeking);
    setPeekOpen(false);
    face(selected?.column === "need" ? selected : need[0]);
  };
  const onKey = useEffectEvent((event: KeyboardEvent) => {
    if (!boardKey(event) || blockedOpen || facing !== undefined || holdsOpen) return;
    if (event.key.toLowerCase() === "a" && !launchpad) {
      event.preventDefault();
      walkNeeds();
      return;
    }
    if (event.key.toLowerCase() === "w" && !launchpad) {
      event.preventDefault();
      if (phone && anyBlocked) openBlocked();
      else if (!phone && anyHeld) setHoldsOpen(true);
      return;
    }
    if (event.key.toLowerCase() === "s" && !launchpad) {
      event.preventDefault();
      setSlotsOpen(!slotsOpen);
      return;
    }
    if (event.key === " ") {
      if (left !== undefined) {
        event.preventDefault();
        setPeekOpen(false);
        return;
      }
      if (selected === undefined) return;
      event.preventDefault();
      if (!hasPeek(selected)) return;
      view(selected);
      setPeekOpen(!peekOpen);
      return;
    }
    if (event.key === "Enter") {
      if (selected === undefined) return;
      event.preventDefault();
      openLead(selected);
      return;
    }
    const step = event.key === "j" || event.key === "J" ? 1 : event.key === "k" || event.key === "K" ? -1 : 0;
    if (step === 0 || order.length === 0) return;
    event.preventDefault();
    const at = selected === undefined ? -1 : order.findIndex((c) => c.key === selected.key);
    const next = at < 0 ? order[0] : order[Math.min(Math.max(at + step, 0), order.length - 1)];
    choose(next);
    setStepped({ key: next.key });
  });
  useEffect(() => {
    const listen = (event: KeyboardEvent) => onKey(event);
    window.addEventListener("keydown", listen);
    return () => window.removeEventListener("keydown", listen);
  }, []);
  const page = useRef<HTMLDivElement>(null);
  const bring = useRef<{ key: string; column: Column }>(undefined);
  useLayoutEffect(() => {
    bring.current = found;
  }, [found]);
  useLayoutEffect(() => {
    if (phone && bring.current && bringCard(page.current, bring.current.column, bring.current.key, false)) bring.current = undefined;
  }, [phone, found, shownGroups.postponed]);
  useEffect(() => {
    if (phone && blockedOpen) lookAtColumn("next");
  }, [phone, blockedOpen]);
  const focusFirst = useCallback(() => void focusCard(pageInView(page.current) ?? page.current, undefined, pageInView(page.current) !== undefined), []);
  const step = useEffectEvent((key: string | undefined) => {
    if (key === undefined) {
      focusFirst();
      return true;
    }
    const at = selected?.key === key ? selected.column : undefined;
    if (phone && at !== undefined) bringCard(page.current, at, key, true);
    return focusCard(page.current, key, phone);
  });
  const reached = useRef<typeof stepped>(undefined);
  useEffect(() => {
    if (stepped !== undefined && stepped !== reached.current && step(stepped.key)) reached.current = stepped;
  }, [stepped, shownGroups.postponed, shownGroups.waiting]);
  const cardKeys = COLUMNS.flatMap((id) => board.columns[id].map((card) => card.key)).join("\n");
  const shownKeys = useRef(cardKeys);
  const loaded = useRef(false);
  useEffect(() => {
    const was = shownKeys.current.split("\n");
    shownKeys.current = cardKeys;
    const now = new Set(cardKeys.split("\n"));
    if (loaded.current && was.some((key) => key !== "" && !now.has(key)) && lostFocus()) focusFirst();
    if (statusesIn) loaded.current = true;
  }, [cardKeys, statusesIn, focusFirst]);
  useEffect(() => {
    holdBoardFocus(focusFirst);
    return () => releaseBoardFocus(focusFirst);
  }, [focusFirst]);
  const closePeek = useCallback(
    (held: boolean) => {
      if (held) focusCard(page.current, selected?.key);
      if (selected) view(selected);
      setPeekOpen(false);
    },
    [selected],
  );
  const openSlots = () => {
    setSlotsOpen(true);
    slotsToggle.current?.focus();
    slotsToggle.current?.scrollIntoView?.({ block: "center" });
  };
  const visit = (id: Column, card: Placed) => {
    setOpened((was) => new Set(was).add(id));
    choose(card);
    setStepped({ key: card.key });
  };
  const aside = (id: Column) => {
    const offline = id === "building" || id === "gate" ? board.columns[id].filter((card) => reachOf(card)?.offline) : [];
    const next = offline[(offline.findIndex((card) => card.key === selected?.key) + 1) % offline.length];
    const slowOnes = id === "building" && slowBuilding > 0;
    const dot = " · ";
    return (
      <>
        {slowOnes && (
          <>
            {header[id].qualifier !== undefined && dot}
            <button type="button" onClick={openSlots} className={ASIDE}>
              {slowBuilding} past usual
            </button>
          </>
        )}
        {next !== undefined && (
          <>
            {(slowOnes || header[id].qualifier !== undefined) && dot}
            <button type="button" aria-label={`${offline.length} on an offline machine: go to the next`} onClick={() => visit(id, next)} className={ASIDE}>
              {offline.length} offline
            </button>
          </>
        )}
      </>
    );
  };
  const strandedBy = (card: Placed) => {
    const item = card.kind === "alert" ? card.items[0] : undefined;
    if (item?.kind !== "machine_offline") return undefined;
    return { cards: strandedOn(item.machine, all, reachOf), since: contact.since[item.machine], onGo: (to: Placed) => showCard(to.key) };
  };
  const column = (id: Column, cards = board.columns[id]) => {
    const look = LOOK[id];
    return (
      <FlowColumn
        key={id}
        name={COLUMN_NAMES[id]}
        label={look.label}
        dot={look.dot}
        need={id === "need"}
        tone={look.tone}
        header={header[id]}
        aside={aside(id)}
        walk={(id === "need" && cards.length > 0 && <WalkButton onWalk={walkNeeds} />) || (id === "next" && anyHeld && <HoldsButton onOpen={() => setHoldsOpen(true)} />)}
        shown={look.shown}
        more={look.shown === undefined ? undefined : moreText(id, cards.slice(look.shown))}
        open={opened.has(id)}
        onOpen={() => setOpened((was) => new Set(was).add(id))}
        notice={
          id === "merge" ? (
            <QueueLines lines={lines} />
          ) : (
            <>
              <Notice text={(id === "next" && overview.isError && "Could not read the factory") || (id === "need" && attentionError !== null && "Could not read what needs you") || undefined} />
              {id === "need" && <Dismissed rows={dismissed} look="flow" className="px-0.5 pt-3" />}
            </>
          )
        }
      >
        {id === "next"
          ? (cards.length > 0 ? [<UpNext key="queue" cards={board.columns.next} projects={settings.projects} machines={machines} phone={phone} open={opened.has(id)} onOpen={() => setOpened((was) => new Set(was).add(id))} selected={selected?.key} starts={ahead.starts} onPick={pick} />] : []).concat(naming && !phone ? [<LabsLink key="labs" />] : [])
          : cards.map((card) => (
              <FlowCard
                key={card.key}
                card={card}
                now={now}
                projects={settings.projects}
                machines={machines}
                typical={card.project === undefined ? undefined : factory?.[card.project]?.typical_minutes}
                selected={card.key === selected?.key}
                onPick={(event, keep) => pick(card, event, keep)}
                onReview={(event) => {
                  pick(card, event, true);
                  setReviewed({ key: card.key });
                }}
                reach={reachOf(card)}
                stranded={strandedBy(card)}
              />
            ))}
      </FlowColumn>
    );
  };
  const holds = {
    waiting: blocked,
    board: all,
    factory,
    projects: settings.projects,
    machines,
    reachOf,
    now,
    onGo: (card: string) => {
      setHoldsOpen(false);
      showCard(card);
    },
    onIssue: openIssue,
  };
  const read = statusesIn && (attention !== undefined || attentionError !== null);
  const browse = (card: Placed) => void navigate({ to: ".", search: (s) => ({ ...s, card: card.key }), state: { focusCard: true, browsing: true }, replace: true });
  const filterRow = !launchpad && !blockedOpen && <FilterRow filter={lift ? {} : filter} projects={settings.projects} machines={machines} onLost={focusFirst} />;
  return (
    <div ref={page} data-flow onPointerDownCapture={notePress} className="absolute inset-0 bg-(--flow-bg) font-flow text-(--flow-text)">
      <div data-board-scroll className="absolute inset-0 overflow-y-auto max-md:[container-type:size]">
        <div className="flex min-h-full flex-col">
          <FlowBody
            board={board}
            phone={phone}
            blockedOpen={blockedOpen}
            backs={backs}
            onBlocked={(open) => (open ? openBlocked() : closeBlocked())}
            slots={
              <>
                <SlotsStrip
                  factory={factory}
                  machines={machines}
                  held={held}
                  settings={settings}
                  max={overview.data?.settings.max_runs}
                  paused={overview.data?.settings.paused ?? false}
                  pool={poolMode(overview.data, settings)}
                  filter={phone ? undefined : filterRow}
                  toggle={launchpad ? undefined : { open: slotsOpen, controls: SLOTS_VIEW, onToggle: () => setSlotsOpen(!slotsOpen) }}
                  toggleRef={slotsToggle}
                  awaited={contact.awaited.machines}
                />
                {slotsOpen && !launchpad && (
                  <SlotsView
                    board={all}
                    factory={factory}
                    machines={machines}
                    reachOf={reachOf}
                    held={held}
                    used={factoryUsed(settings)}
                    projects={settings.projects}
                    max={overview.data?.settings.max_runs}
                    qualifier={slotsQualifier(factory, settings, overview.data?.settings.paused ?? false, poolMode(overview.data, settings), machines)}
                    selected={selected?.key}
                    ahead={ahead}
                    onGo={(card) => void navigate({ to: ".", search: (s) => ({ ...s, card }) })}
                    onClose={() => setSlotsOpen(false)}
                    toggle={slotsToggle}
                  />
                )}
              </>
            }
            filter={phone && filterRow}
            recent={<RecentStrip board={all} statuses={factory} settled={read && all.reading !== true && !remembering} current={peeked} onOpen={browse} onLead={openLead} onLost={focusFirst} />}
            launchpad={
              launchpad ? (
                <div className="relative min-h-80 flex-1">
                  <Launchpad projects={settings.projects} workspaces={workspaces} launch={firstLaunch} onCreated={onCreated} onMenu={onMenu} settings={settings} held={mine} />
                </div>
              ) : undefined
            }
            desktop={<div className="grid grid-cols-1 gap-3.5 px-6 pt-4.5 pb-6 md:grid-cols-5">{COLUMNS.map((id) => column(id))}</div>}
            column={column}
            drawn={drawn}
            opens={{ whole: !stale && read, reading: all.reading === true, remembering, full: slotsOpen, room: changes.length > 0 }}
            notices={{ need: attentionError !== null, next: overview.isError }}
            kept={{ merge: lines.length > 0, need: dismissed.length > 0, next: naming }}
            counts={{ need: header.need.count, next: header.next.count, building: header.building.count, gate: header.gate.count, merge: header.merge.count }}
            blockedList={<HoldsList {...holds} />}
            labs={naming && <LabsLink />}
          />
          {changes.length > 0 && (!phone || blockedOpen || launchpad) && <div aria-hidden className="h-14 shrink-0" />}
        </div>
      </div>
      {facing !== undefined && (
        <NeedView
          board={board}
          all={all}
          at={facing.key}
          projects={settings.projects}
          machines={machines}
          here={here}
          now={now}
          onGo={face}
          onClose={() => {
            setFacing(undefined);
            if (faced === undefined) setStepped({});
            else if (!order.includes(faced)) void navigate({ to: ".", search: (s) => ({ ...s, card: faced.key }), state: { focusCard: true, peekClosed: true } });
            else {
              choose(faced);
              setStepped({ key: faced.key });
            }
          }}
        />
      )}
      {holdsOpen && (
        <HoldsView
          {...holds}
          onClose={() => {
            setHoldsOpen(false);
            if (selected) setStepped({ key: selected.key });
          }}
        />
      )}
      {peekCard && <FlowPeek key={chosen?.key} card={peekCard} left={left !== undefined} projects={settings.projects} here={here} ahead={peeking && ahead.runs.get(peeking.key)} reviewed={reviewed} onHold={setRowHeld} onClose={closePeek} />}
    </div>
  );
}

export function FlowRoute() {
  const { state, machines, here, remembering } = useFleetView();
  const { started, openJump } = useShell();
  if (!state.synced) return null;
  return (
    <FlowPage
      factory={state.factory}
      machines={machines}
      held={state.held}
      here={here}
      settings={state.settings}
      hostWorkspaces={state.hostWorkspaces}
      onCreated={started}
      onMenu={openJump}
      remembering={remembering}
    />
  );
}

const dismissedRows = (board: FlowBoard): DismissedRow[] =>
  (board.dismissed ?? []).map((card) => {
    const need = needOf(card);
    return { key: card.key, name: needTitle(card), lines: need ? [need.reason] : [], cards: card.reasons ?? [] };
  });

function Notice({ text }: { text: string | undefined }) {
  return text === undefined ? null : <p className="px-0.5 pt-3 text-xs text-(--flow-err)">{text}</p>;
}
