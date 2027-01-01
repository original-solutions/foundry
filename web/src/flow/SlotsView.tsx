import { type RefObject, useState } from "react";
import type { FactoryStatus, MachineHeld, Project } from "../api";
import { issueShown } from "../factory";
import type { MachineView } from "../fleet";
import { plural } from "../labels";
import { readStored, store } from "../storage";
import { about, type Ahead, type RunAhead } from "./ahead";
import { activityText, lastKnown, projectChip, titleOf } from "./cardText";
import { TONE } from "./needText";
import { closestToLimit, type Lane, lanesOf } from "./lanes";
import { BUTTON } from "./look";
import { COLUMN_NAMES, type FlowBoard, type FlowCard, minutesText } from "./place";
import type { ReachOf } from "./reach";
import { machineNote } from "./SlotsStrip";

const OPEN_KEY = "foundry.flow.slots";
export const SLOTS_VIEW = "slot-by-slot";

export function useSlotsView(): [boolean, (open: boolean) => void] {
  const [open, setOpen] = useState(() => readStored(OPEN_KEY) === "open");
  return [
    open,
    (next) => {
      setOpen(next);
      store(OPEN_KEY, next ? "open" : "closed");
    },
  ];
}

function stateOf(lane: Lane, machines: MachineView[], reachOf: ReachOf): { text: string; look: string; plain?: boolean } {
  if (lane.card?.dead) return { text: "dead", look: TONE.err };
  if (lane.card?.column === "need") return { text: "Needs you", look: "text-(--flow-accent-text)" };
  const activity = activityText(lane.item, machines);
  const reach = lane.card && reachOf(lane.card);
  return { text: lastKnown(activity ?? (lane.card ? COLUMN_NAMES[lane.card.column] : lane.item.step), reach), look: "text-(--flow-muted)", plain: !activity && !reach?.offline };
}

function nextOf(lane: Lane, ahead: RunAhead | undefined): string | undefined {
  if (lane.past !== undefined) return lane.left === undefined ? undefined : `${minutesText(lane.left)} to its limit`;
  if (ahead?.build) return ahead.build.left === undefined ? undefined : `frees in ~${about(ahead.build.left)}`;
  return ahead?.ready?.left === undefined ? undefined : `ready in ~${about(ahead.ready.left)}`;
}

const named = (card: FlowCard) => (card.issue === undefined ? titleOf(card) : issueShown(card.issue));

const LEAD = "cursor-pointer text-left underline decoration-(--flow-dim) underline-offset-2 hover:decoration-current max-md:min-h-10";

const ESTIMATE = "An estimate, from how long the project's last runs took";

function Track({ lane }: { lane: Lane }) {
  if (lane.share === undefined) return <span aria-hidden className="h-1.5 min-w-0 flex-1 rounded-full outline-1 outline-offset-[-0.5px] outline-(--flow-border) outline-dashed" />;
  const usual = Math.min(lane.share, lane.mark ?? 1);
  return (
    <span aria-hidden data-track className="relative h-1.5 min-w-0 flex-1 rounded-full bg-(--flow-raised)">
      <span className="absolute inset-y-0 left-0 rounded-full bg-(--flow-accent)" style={{ width: `${usual * 100}%` }} />
      {lane.past !== undefined && <span className="absolute inset-y-0 rounded-r-full bg-(--flow-warn)" style={{ left: `${usual * 100}%`, width: `${(lane.share - usual) * 100}%` }} />}
      {lane.mark !== undefined && <span data-usual className="absolute -top-1 h-3.5 w-0.5 -translate-x-1/2 rounded-full bg-(--flow-text)" style={{ left: `${lane.mark * 100}%` }} />}
    </span>
  );
}

function Row({ lane, ahead, projects, machines, reachOf, selected, onGo }: { lane: Lane; ahead: RunAhead | undefined; projects: Project[]; machines: MachineView[]; reachOf: ReachOf; selected: boolean; onGo: (key: string) => void }) {
  const chip = projectChip(lane.project, projects);
  const state = stateOf(lane, machines, reachOf);
  const key = lane.card?.key;
  const pace = lane.past !== undefined ? `${minutesText(lane.past)} past usual` : lane.usual !== undefined ? `${minutesText(lane.used)} of a usual ${minutesText(lane.usual)}` : `${minutesText(lane.used)}, no usual time yet`;
  const next = nextOf(lane, ahead);
  const inside = (
    <>
      <span className="flex w-full items-baseline gap-1.5">
        {chip && <span className={chip.look}>{chip.letters}</span>}
        {lane.issue !== undefined && <span className="font-flow-mono text-[11px] text-(--flow-muted)">{issueShown(lane.issue)}</span>}
        <span title={lane.title} className="min-w-0 flex-1 truncate text-xs text-(--flow-text)">
          {lane.title}
        </span>
        <span className={`shrink-0 text-[11px] ${lane.past !== undefined ? TONE.warn : "text-(--flow-muted)"}`}>{pace}</span>
      </span>
      <span className="flex w-full items-center gap-3">
        <Track lane={lane} />
        <span className="flex w-48 shrink-0 justify-end gap-1 text-[11px] max-md:w-36">
          {(next === undefined || !state.plain) && (
            <span title={state.text} className={`min-w-0 truncate ${state.look}`}>
              {state.text}
            </span>
          )}
          {next !== undefined && !state.plain && (
            <span aria-hidden className="text-(--flow-dim)">
              ·
            </span>
          )}
          {next !== undefined && <span className="shrink-0 text-(--flow-text)">{next}</span>}
        </span>
      </span>
    </>
  );
  const box = "flex w-full flex-col gap-1.5 rounded-md px-2 py-1.5 text-left leading-[normal] max-md:py-2.5";
  return (
    <li>
      {key === undefined ? (
        <div className={box}>{inside}</div>
      ) : (
        <button type="button" aria-current={selected ? "true" : undefined} onClick={() => onGo(key)} className={`${box} cursor-pointer hover:bg-(--flow-raised) ${selected ? "bg-(--flow-raised) outline-1 outline-offset-[-0.5px] outline-(--flow-accent) outline-solid" : ""}`}>
          {inside}
        </button>
      )}
    </li>
  );
}

const HEAD = "px-2 pb-1 font-flow-mono text-[11px] leading-[normal] text-(--flow-muted)";

export function SlotsView({
  board,
  factory,
  machines,
  reachOf,
  held,
  used,
  projects,
  max,
  qualifier,
  selected,
  ahead,
  onGo,
  onClose,
  toggle,
}: {
  board: FlowBoard;
  factory: Record<string, FactoryStatus> | undefined;
  machines: MachineView[];
  reachOf: ReachOf;
  held: Record<string, MachineHeld>;
  used: boolean;
  projects: Project[];
  max: number | undefined;
  qualifier: string;
  selected: string | undefined;
  ahead: Ahead;
  onGo: (key: string) => void;
  onClose: () => void;
  toggle: RefObject<HTMLButtonElement | null>;
}) {
  const lanes = lanesOf(board, factory);
  const past = lanes.filter((lane) => lane.past !== undefined).length;
  const unknown = lanes.filter((lane) => lane.usual === undefined).length;
  const pace = past > 0 ? `${plural(past, "run")} past usual` : unknown > 0 ? `${plural(unknown, "run")} with no usual time yet` : "Every run is within its usual time";
  const closest = closestToLimit(lanes);
  const known = new Set(machines.map((m) => m.id));
  const groups = [
    ...machines.map((m) => ({ id: m.id, name: m.name, lanes: lanes.filter((lane) => !lane.vims && lane.machine === m.id) })),
    { id: "vims", name: "vims", lanes: lanes.filter((lane) => lane.vims) },
    { id: "elsewhere", name: "A machine not on this fleet", lanes: lanes.filter((lane) => !lane.vims && !known.has(lane.machine)) },
  ].filter((group) => group.lanes.length > 0);
  const empty = machines.filter((m) => !groups.some((group) => group.id === m.id));
  const slot = ahead.slots[0];
  const ready = ahead.ready[0];
  const free = max === undefined ? 0 : max - lanes.length;
  return (
    <section id={SLOTS_VIEW} aria-label="Slot by slot" className="flex shrink-0 flex-col gap-4 border-b border-(--flow-border) px-6 pt-3.5 pb-5 font-flow leading-[normal] text-(--flow-text) max-md:px-4">
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1.5 text-xs">
        {lanes.length > 0 && <span className={past > 0 ? TONE.warn : "text-(--flow-muted)"}>{pace}</span>}
        {closest?.card && (
          <button type="button" onClick={() => onGo(closest.card?.key ?? closest.run)} className={LEAD}>
            {`${closest.issue === undefined ? closest.title : issueShown(closest.issue)} has ${minutesText(closest.left ?? 0)} of work before the factory stops it`}
          </button>
        )}
        {slot && (
          <button type="button" title={ESTIMATE} onClick={() => onGo(slot.card.key)} className={LEAD}>
            {`${named(slot.card)} frees its slot in ~${about(slot.left)}${slot.starts ? `, then ${named(slot.starts)} starts` : ""}`}
          </button>
        )}
        {ready && (
          <button type="button" title={ESTIMATE} onClick={() => onGo(ready.card.key)} className={LEAD}>
            {`${named(ready.card)} is ready for merge in ~${about(ready.left)}`}
          </button>
        )}
        {free > 0 && <span>{`${free} of ${max} slots free`}</span>}
        {qualifier !== "" && <span className="text-(--flow-muted) md:hidden">{qualifier}</span>}
        <span className="ml-auto flex items-center gap-1.5 text-[11px] text-(--flow-muted) max-md:ml-0 max-md:flex-wrap">
          <span aria-hidden className="h-3 w-0.5 rounded-full bg-(--flow-text)" />
          the project's usual time
          <span aria-hidden className="ml-2 h-1.5 w-6 rounded-full bg-(--flow-raised) outline-1 outline-offset-[-0.5px] outline-(--flow-border) outline-solid" />
          ends at the run's time limit
          <span aria-hidden className="ml-2 font-flow-mono text-(--flow-text)">
            ~
          </span>
          an estimate
        </span>
        <button
          type="button"
          aria-label="Hide slot by slot"
          onClick={() => {
            toggle.current?.focus();
            onClose();
          }}
          className={`${BUTTON} cursor-pointer gap-1.5 text-(--flow-muted) hover:bg-(--flow-raised) md:-mr-2.5 max-md:hidden`}
        >
          Hide
          <kbd aria-hidden className="font-flow-mono text-[10px] opacity-70">
            S
          </kbd>
        </button>
      </div>
      <div className="-mx-2 grid grid-cols-1 items-start gap-x-4 gap-y-4 md:grid-cols-2 xl:grid-cols-3">
        {groups.map((group) => (
          <div key={group.id} className="min-w-0">
            <h3 className={HEAD}>
              {group.name} <span className="text-(--flow-dim)">{group.lanes.length}</span>
            </h3>
            <ul aria-label={group.name}>
              {group.lanes.map((lane) => (
                <Row key={lane.run} lane={lane} ahead={ahead.runs.get(lane.run)} projects={projects} machines={machines} reachOf={reachOf} selected={lane.run === selected} onGo={onGo} />
              ))}
            </ul>
          </div>
        ))}
        {empty.length > 0 && (
          <div className="min-w-0">
            <h3 className={HEAD}>No run</h3>
            <ul aria-label="Machines with no run" className="flex flex-col gap-1.5 px-2 pt-1 text-xs text-(--flow-muted)">
              {empty.map((m) => {
                const waits = m.status === "unknown";
                const note = machineNote(m, held, used, waits);
                return <li key={m.id}>{waits || note.off || note.stopped ? note.why : `${m.name} is online`}</li>;
              })}
            </ul>
          </div>
        )}
      </div>
    </section>
  );
}
