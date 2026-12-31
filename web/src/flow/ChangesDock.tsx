import { useNavigate } from "@tanstack/react-router";
import { useEffect, useEffectEvent, useMemo, useRef, useState } from "react";
import type { FactoryStatus, Project, SharedSettings } from "../api";
import { IN_CONTACT, waitsForAny } from "../contact";
import { issueShown, issueUrl } from "../factory";
import { factoryWatched } from "../factoryReadout";
import type { MachineView } from "../fleet";
import { useFleetView } from "../FleetView";
import { githubRepo } from "../integrations";
import { useNow } from "../StepsPanel";
import { useFlowAttention } from "./attention";
import { type Change, idOf, lookAt, observe, type Outcome, OUTCOMES, sceneOf, useChanges } from "./changes";
import { filterOn, type FlowFilter, matches, useFlowFilter } from "./filter";
import { projectChip, titleOf } from "./cardText";
import { boardKey, factoryIn } from "./FlowPage";
import { LucideChevronDown } from "./icons";
import { BAR_BUTTON, barLook } from "./look";
import { ageText, COLUMNS, type FlowBoard } from "./place";
import { reachIn } from "./reach";

const SETTLE = 2000;
const CLOCK = 30_000;
const NAMED = 3;

const OUTCOME: Record<Outcome, { heading: string; words: string; dot: string; text: string }> = {
  need: { heading: "Need you", words: "need you", dot: "bg-(--flow-accent)", text: "text-(--flow-accent-text)" },
  conflict: { heading: "In conflict", words: "in conflict", dot: "bg-(--flow-err)", text: "text-(--flow-err)" },
  dead: { heading: "Session died", words: "died", dot: "bg-(--flow-err)", text: "text-(--flow-err)" },
  merge: { heading: "Ready for merge", words: "ready for merge", dot: "bg-(--flow-ok)", text: "text-(--flow-ok)" },
  gate: { heading: "At the gate", words: "at the gate", dot: "bg-(--flow-warn)", text: "text-(--flow-text)" },
  merged: { heading: "Merged", words: "merged", dot: "bg-(--flow-ok)", text: "text-(--flow-text)" },
  closed: { heading: "Pull request closed", words: "closed", dot: "bg-(--flow-dim)", text: "text-(--flow-text)" },
  building: { heading: "Building", words: "building", dot: "bg-(--flow-accent)", text: "text-(--flow-text)" },
  next: { heading: "Up next", words: "up next", dot: "bg-(--flow-muted)", text: "text-(--flow-text)" },
  blocked: { heading: "Waiting on another issue", words: "blocked", dot: "bg-(--flow-dim)", text: "text-(--flow-text)" },
  gone: { heading: "Left the board", words: "left the board", dot: "bg-(--flow-dim)", text: "text-(--flow-text)" },
};

const wordsOf = (to: Outcome, count: number) => (to === "need" && count === 1 ? "1 needs you" : `${count} ${OUTCOME[to].words}`);

const unheardIn = (settings: SharedSettings, factory: Record<string, FactoryStatus> | undefined) => settings.projects.flatMap(({ id }) => (factoryWatched(settings, id) && factory?.[id]?.holds === false ? [id] : []));

function useWatch(board: FlowBoard, settings: SharedSettings, factory: Record<string, FactoryStatus> | undefined, machines: MachineView[], ready: boolean, settle: number) {
  const now = useNow(CLOCK);
  const scene = useMemo(() => {
    const reachOf = reachIn(machines, IN_CONTACT);
    return sceneOf(board, factory, titleOf, (card) => reachOf(card) !== undefined, unheardIn(settings, factory));
  }, [board, factory, machines, settings]);
  const places = Object.entries(scene.cards)
    .map(([id, spot]) => `${id} ${spot.place} ${scene.ended[id] ?? ""}`)
    .concat(scene.unheard ?? [], scene.quiet)
    .join("\n");
  const settled = useEffectEvent(() => observe(scene, Date.now()));
  const on = ready && factoryIn(settings, factory);
  useEffect(() => {
    if (!on) return;
    const timer = setTimeout(() => settled(), settle);
    return () => clearTimeout(timer);
  }, [on, places, now, settle]);
}

function shownIn(changes: Change[], board: FlowBoard, filter: FlowFilter): Change[] {
  if (!filterOn(filter)) return changes;
  const cards = new Map(COLUMNS.flatMap((id) => board.columns[id]).map((card) => [idOf(card), card]));
  return changes.filter((one) => {
    const card = cards.get(one.id);
    return card ? matches(card, filter) : filter.machine === undefined && (one.project === undefined || filter.project === undefined || one.project === filter.project);
  });
}

function issueLink(change: Change, projects: Project[]): string | undefined {
  const repo = githubRepo(projects.find((p) => p.id === change.project)?.repo ?? "");
  return repo && change.issue !== undefined ? issueUrl({ ...repo, issue: change.issue }) : undefined;
}

function Line({ change, projects, onGo }: { change: Change; projects: Project[]; onGo: (change: Change) => void }) {
  const chip = projectChip(change.project, projects);
  const inside = (
    <>
      {chip && <span className={chip.look}>{chip.letters}</span>}
      {change.issue !== undefined && <span className="font-flow-mono text-[11px] text-(--flow-muted)">{issueShown(change.issue)}</span>}
      <span className="min-w-0 text-xs leading-4 break-words text-(--flow-text) max-md:order-last max-md:basis-full md:flex-1">{change.title}</span>
      <span className="ml-auto shrink-0 text-[11px] text-(--flow-muted)">{change.tag}</span>
    </>
  );
  const box = "flex w-full items-baseline gap-x-2 gap-y-1 rounded-md px-2.5 py-1.5 text-left leading-[normal] max-md:flex-wrap max-md:py-2.5";
  const pressable = `${box} cursor-pointer hover:bg-(--flow-raised)`;
  if (change.key !== undefined)
    return (
      <li>
        <button type="button" onClick={() => onGo(change)} className={pressable}>
          {inside}
        </button>
      </li>
    );
  const url = issueLink(change, projects);
  const seen = () => lookAt([change.id]);
  return (
    <li>
      {url === undefined ? (
        <div className={box}>{inside}</div>
      ) : (
        <a href={url} target="_blank" rel="noreferrer" onClick={seen} onAuxClick={(event) => event.button === 1 && seen()} className={pressable}>
          {inside}
        </a>
      )}
    </li>
  );
}

const KEY = "font-flow-mono text-[10px] font-normal opacity-70 max-md:hidden";

export function ChangesDock({ board, settle = SETTLE }: { board: FlowBoard; settle?: number }) {
  const { state, stale, machines, contact = IN_CONTACT } = useFleetView();
  const attention = useFlowAttention().items;
  useWatch(board, state.settings, state.factory, machines, state.synced && !stale && !waitsForAny(contact.awaited) && attention !== undefined && board.reading !== true, settle);
  const { since, changes: all } = useChanges();
  const filter = useFlowFilter();
  const changes = shownIn(all, board, filter);
  const [open, setOpen] = useState(false);
  const bar = useRef<HTMLElement>(null);
  const toggle = useRef<HTMLButtonElement>(null);
  const navigate = useNavigate();
  const clock = useNow(CLOCK);
  if (open && changes.length === 0) setOpen(false);
  const go = (change: Change) => {
    setOpen(false);
    lookAt([change.id]);
    void navigate({ to: "/", search: { card: change.key }, state: { focusCard: true } });
  };
  const next = changes.find((one) => one.key !== undefined);
  const onKey = useEffectEvent((event: KeyboardEvent) => {
    if (changes.length === 0 || !boardKey(event)) return;
    if (event.key === "Escape" && open) {
      event.preventDefault();
      event.stopPropagation();
      if (event.target instanceof Node && bar.current?.contains(event.target)) toggle.current?.focus();
      setOpen(false);
      return;
    }
    const key = event.key.toLowerCase();
    if (key !== "n" && key !== "c") return;
    event.preventDefault();
    if (key === "n" && next) go(next);
    else setOpen((was) => key === "n" || !was);
  });
  useEffect(() => {
    const listen = (event: KeyboardEvent) => onKey(event);
    window.addEventListener("keydown", listen, true);
    return () => window.removeEventListener("keydown", listen, true);
  }, []);
  const groups = OUTCOMES.flatMap((to) => {
    const list = changes.filter((one) => one.to === to);
    return list.length === 0 ? [] : [{ to, list }];
  });
  const count = `${changes.length} ${changes.length === 1 ? "change" : "changes"}`;
  const spoken = groups.map(({ to, list }) => wordsOf(to, list.length)).join(", ");
  const age = ageText(Math.max(0, clock - since));
  const ago = age === "0m" ? "just now" : `in ${age}`;
  return (
    <>
      <p aria-live="polite" className="sr-only">
        {changes.length > 0 && `${count} since you looked: ${spoken}`}
      </p>
      {changes.length > 0 && (
        <section
          aria-label="Changes since you looked"
          ref={bar}
          data-fleet
          data-stale={stale || undefined}
          className="motion-safe:animate-dock-in pointer-events-auto mr-auto flex max-w-full flex-col overflow-hidden rounded-xl bg-(--flow-card) font-flow text-(--flow-text) shadow-[0_8px_32px_var(--flow-shadow)] outline-1 outline-offset-[-0.5px] outline-(--flow-accent-line) outline-solid max-md:w-full md:ml-4 md:mb-2 md:w-[520px]"
        >
          {open && (
            <div className="flex max-h-[55dvh] flex-col gap-1.5 overflow-y-auto border-b border-(--flow-border) p-2.5">
              {groups.map(({ to, list }) => (
                <div key={to}>
                  <h2 className="flex items-center gap-1.75 px-2.5 pt-1 pb-1 font-flow-mono text-[10px] leading-[normal] tracking-[1.5px] text-(--flow-muted)">
                    <span aria-hidden className={`size-1.5 rounded-full ${OUTCOME[to].dot}`} />
                    {OUTCOME[to].heading.toUpperCase()}
                    <span className="tracking-normal">{list.length}</span>
                  </h2>
                  <ul>
                    {list.map((change) => (
                      <Line key={change.id} change={change} projects={state.settings.projects} onGo={go} />
                    ))}
                  </ul>
                </div>
              ))}
            </div>
          )}
          <div className="flex items-center gap-1 p-1.5">
            <button ref={toggle} type="button" aria-expanded={open} aria-label={`${count} since you looked: ${spoken}`} onClick={() => setOpen(!open)} className="flex min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-md px-2 py-1 text-left text-xs leading-4 hover:bg-(--flow-raised)">
              <span className="flex min-w-0 flex-1 flex-col">
                <span className="whitespace-nowrap">
                  <span className="font-semibold">{count}</span> <span className="text-(--flow-muted)">{ago}</span>
                </span>
                <span className="truncate text-[11px]">
                  {groups.slice(0, NAMED).map(({ to, list }, at) => (
                    <span key={to}>
                      {at > 0 && <span className="text-(--flow-dim)"> · </span>}
                      <span className={OUTCOME[to].text}>{wordsOf(to, list.length)}</span>
                    </span>
                  ))}
                  {groups.length > NAMED && <span className="text-(--flow-muted)">{` · +${groups.slice(NAMED).reduce((sum, { list }) => sum + list.length, 0)} more`}</span>}
                </span>
              </span>
              <LucideChevronDown className={`flow-muted-icon size-3.5 shrink-0 ${open ? "" : "rotate-180"}`} />
            </button>
            {next && (
              <button type="button" aria-label={`Next change: ${next.title}`} onClick={() => go(next)} className={barLook(true)}>
                Next
                <span aria-hidden className={KEY}>
                  N
                </span>
              </button>
            )}
            <button type="button" onClick={() => lookAt(changes.map((one) => one.id), Date.now(), true)} className={`${BAR_BUTTON} text-(--flow-muted) hover:bg-(--flow-raised) ${open ? "" : "max-md:hidden"}`}>
              Mark all seen
            </button>
          </div>
        </section>
      )}
    </>
  );
}
