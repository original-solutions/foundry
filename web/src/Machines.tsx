import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { placementPreview, type Room } from "./api";
import { Link } from "@tanstack/react-router";
import { rows, type MachineView } from "./fleet";
import { plural, urgency, type Glyph } from "./labels";
import { NextTaskHead, RoomLine } from "./MachineRoom";
import { checkMachine, isPaused, limitsText, machineLink } from "./machineApi";
import { heardAgo, scaled, span, spanWords, type History, type Point } from "./samples";
import { glyphFill, glyphText, StateGlyph } from "./StateGlyph";
import { useNow } from "./StepsPanel";
import { Utilisation } from "./Utilisation";

const statusText = { online: "text-neutral-400", offline: "text-red-400", unknown: "text-neutral-400" };
const statusDot = { online: "bg-emerald-400", offline: "bg-red-400", unknown: "bg-neutral-500" };

/** A count of terminals in a state, in words. */
const stateWord: Record<Glyph, string> = {
  waiting: "needs you",
  stuck: "stuck",
  failed: "failed",
  working: "working",
  starting: "starting",
  ready: "ready",
  done: "ended",
  away: "unreachable",
};

/** Load per core: grey with room, amber near full, red past one per core. */
const loadTone = (load: number) => (load >= 1 ? "text-red-400" : load >= 0.7 ? "text-amber-400" : "text-neutral-200");
const gb = (bytes: number) => `${(bytes / 1e9).toFixed(1)} GB`;

interface Props {
  machines: MachineView[];
  /** Each machine's samples since this page opened. */
  history: History;
  /** The machine whose daemon serves this page. */
  here?: string;
  connected: boolean;
  /** Opens the task box set to a machine: none for this one, or another machine's id. A card's New task here calls it. */
  onCreate?: (machine?: string) => void;
}

/** The machines on a page of their own, under a "Machines" heading headed like Factory's, as `/machines` shows them. */
export function MachinesPage(props: Props) {
  return (
    <div className="absolute inset-0 overflow-y-auto">
      <div className="mx-auto flex max-w-7xl flex-col gap-5 px-4 pt-4 pb-16 md:px-6 md:pt-6">
        <h1 className="text-lg font-semibold text-neutral-100">Machines</h1>
        <Machines {...props} />
      </div>
    </div>
  );
}

/**
 * Every machine in the fleet as a card: online or offline and when this page last heard from it,
 * its load per core drawn over the last ten minutes (or since the page opened), its free memory and disk, its terminals
 * counted by state and one link, "N workspaces · M sessions", to the board showing only that
 * machine's workspaces. An offline machine
 * keeps its card, greyed, with its last known numbers; nothing of it is hidden. Cards run in the
 * order machines take the coordinator role, the one holding it marked. Each card links to its
 * machine's settings page, where its name, limits, update and removal are; the order and adding a
 * machine are in Settings → Machines. The home's third view, under the head it shares with the
 * board and the timeline.
 *
 * With another machine listed, the view is headed by where a task Foundry chooses the machine for
 * would go now, as the daemon's placement rule says (`placementPreview`), and each card says whether it is that pick, has room or is full and by
 * which limits. An online card starts a task on its machine; the head only says where Foundry would place one.
 */
export function Machines({ machines, history, here, connected, onCreate }: Props) {
  // Moved on every second, for "heard 4 s ago" and the lines' sliding window.
  const now = useNow(1000);
  // Listed machines in the order they take the coordinator role, then the rest as given.
  const ranked = machines.filter((m) => m.rank !== undefined).sort((a, b) => a.rank! - b.rank!);
  const sorted = [...ranked, ...machines.filter((m) => m.rank === undefined)];
  const order = ranked.map((m) => m.id);
  // Foundry chooses only among several: the task box offers it once another machine is listed.
  const several = machines.some((m) => m.listed && m.id !== here);
  // Asked again whenever what the rule reads changes, showing the last answer until the next arrives.
  const facts = machines.map((m) => [m.id, m.status, m.sample?.load_per_core, m.sample?.sessions, m.sample?.free_disk, m.limits]);
  const { data: next } = useQuery({ queryKey: ["placement-preview", facts], queryFn: placementPreview, retry: false, placeholderData: (previous) => previous });
  const roomOf = (id: string): Room => next?.room[id] ?? { kind: "unknown" };
  const roomy = machines.filter((m) => ["pick", "room"].includes(roomOf(m.id).kind)).length;
  // A task goes to this machine, or to another listed one by id, and never to one offline.
  const createOn = (machine: MachineView) =>
    onCreate && machine.status === "online" && (machine.id === here || (machine.listed && here !== undefined)) ? () => onCreate(machine.id === here ? undefined : machine.id) : undefined;
  return (
    <section aria-label="Machines" className="flex flex-col gap-6">
      {!connected && (
        <p role="status" className="rounded-lg border border-amber-400/30 bg-amber-400/10 px-3 py-2 text-xs text-amber-300">
          Disconnected from the daemon: these are the last numbers this page saw, until it reconnects.
        </p>
      )}
      {several && next && (
        <div className="flex flex-wrap items-start justify-end gap-3">
          <NextTaskHead
            pick={next.pick === null ? undefined : (machines.find((m) => m.id === next.pick)?.name ?? next.pick)}
            count={machines.length}
            roomy={roomy}
            reasons={next.reasons}
          />
        </div>
      )}
      <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,24rem),1fr))] gap-4">
        {sorted.map((machine) => (
          <MachineCard
            key={machine.id}
            machine={machine}
            orderOf={order.length}
            points={history[machine.id]?.points ?? []}
            heard={history[machine.id]?.heard}
            here={machine.id === here}
            now={now}
            room={roomOf(machine.id)}
            several={several}
            onCreate={createOn(machine)}
          />
        ))}
      </div>
      <Utilisation machines={sorted.filter((m) => m.listed || m.id === here).map((m) => ({ id: m.id, name: m.name }))} />
    </section>
  );
}

function MachineCard({
  machine,
  orderOf,
  points,
  heard,
  here,
  now,
  room,
  several,
  onCreate,
}: {
  machine: MachineView;
  orderOf: number;
  points: Point[];
  heard?: number;
  here: boolean;
  now: number;
  room: Room;
  several: boolean;
  onCreate?: () => void;
}) {
  const { sample, status } = machine;
  const away = status === "offline";
  const all = machine.workspaces.flatMap(rows);
  const sessions = machine.workspaces.reduce((n, w) => n + w.sessions.length, 0);
  const ago = away ? undefined : heardAgo(heard, now);
  const loads = points.map((p) => p.load);
  const memories = points.map((p) => p.memory);
  // An offline machine's lines stop where it was last heard.
  const end = away ? (points.at(-1)?.at ?? now) : now;
  const covers = span(points, end);
  return (
    <article
      aria-label={machine.name}
      className={`relative flex flex-col overflow-hidden rounded-xl border bg-neutral-900/60 ${away ? "border-red-400/30" : here ? "border-neutral-700" : "border-neutral-800"}`}
    >
      <header className="flex flex-wrap items-center gap-x-2 gap-y-1 px-4 pt-3.5">
        <span aria-hidden="true" className={`size-2 shrink-0 rounded-full ${statusDot[status]}`} />
        <h3 className="min-w-0 truncate text-[15px] font-semibold text-neutral-100" title={machine.id}>
          {machine.name}
        </h3>
        {here && <span className="rounded-full bg-neutral-800 px-2 py-px text-[11px] font-medium text-neutral-300">This machine</span>}
        {machine.acting && <span className="rounded-full bg-sky-400/10 px-2 py-px text-[11px] font-medium text-sky-300">Coordinator</span>}
        {isPaused(machine.limits) && <span className="rounded-full bg-amber-400/10 px-2 py-px text-[11px] font-medium text-amber-300">Paused</span>}
        <span className="ml-auto flex items-baseline gap-1.5 text-xs">
          <span className={statusText[status]}>{status}</span>
          {ago && <span className="text-neutral-500">· heard {ago}</span>}
        </span>
        <Link to="/settings/machines/$machine" params={{ machine: machine.id }} className="text-xs text-sky-300 hover:underline">
          Settings
        </Link>
      </header>
      <p className="truncate px-4 font-mono text-[11px] text-neutral-600">{machine.id}</p>
      <p className="px-4 pt-1 text-xs text-neutral-400">
        {sample?.version ? (
          <>
            Version <span className="font-mono text-neutral-200">{sample.version}</span>
          </>
        ) : (
          "Version unknown"
        )}
        {sample?.update_ready && <span className="text-sky-300"> · {sample.update_ready} waiting</span>}
      </p>
      <p className="px-4 pt-1.5 text-xs text-neutral-400">{machine.limits ? limitsText(machine.limits) : "No limits"}</p>
      {machine.rank !== undefined && orderOf >= 2 && (
        <p className="px-4 pt-1.5 text-xs text-neutral-400">
          Coordinator order {machine.rank + 1} of {orderOf}
        </p>
      )}
      <RoomLine name={machine.name} room={room} several={several} onCreate={onCreate} />

      {sample ? (
        <div className={away ? "opacity-60 grayscale" : undefined}>
          <div className="flex items-end justify-between gap-3 px-4 pt-4">
            <div
              role="meter"
              aria-label="Load per core"
              aria-valuenow={sample.load_per_core}
              aria-valuemin={0}
              aria-valuemax={Math.max(1, sample.load_per_core)}
              className="flex items-baseline gap-1"
            >
              <span className={`text-3xl font-semibold tabular-nums ${away ? "text-neutral-400" : loadTone(sample.load_per_core)}`}>{sample.load_per_core.toFixed(2)}</span>
              <span className="text-sm text-neutral-500">load per core</span>
            </div>
            <span className="pb-1 text-[11px] text-neutral-600">{spanWords(covers)}</span>
          </div>
          <Spark
            points={points}
            value={(p) => p.load}
            top={Math.max(1.25, ...loads) * 1.08}
            guide={1}
            now={end}
            covers={covers}
            tone={away ? "text-neutral-500" : loadTone(sample.load_per_core)}
            label={loads.length ? `Load per core, ${spanWords(covers)}, from ${Math.min(...loads).toFixed(2)} to ${Math.max(...loads).toFixed(2)}` : "Load per core, no samples yet"}
            tall
          />
          <dl className="mt-3 grid grid-cols-3 border-y border-neutral-800 text-xs">
            <div className="flex flex-col gap-0.5 px-4 py-2.5">
              <dt className="text-neutral-500">Memory free</dt>
              <dd className="font-medium text-neutral-100 tabular-nums">{gb(sample.free_memory)}</dd>
              <Spark
                points={points}
                value={(p) => p.memory}
                top={Math.max(1, ...memories) * 1.15}
                now={end}
                covers={covers}
                tone="text-violet-400"
                label={memories.length ? `Free memory, ${spanWords(covers)}, from ${gb(Math.min(...memories))} to ${gb(Math.max(...memories))}` : "Free memory, no samples yet"}
              />
            </div>
            <div className="flex flex-col gap-0.5 border-l border-neutral-800 px-4 py-2.5">
              <dt className="text-neutral-500">Disk free</dt>
              <dd className="font-medium text-neutral-100 tabular-nums">{gb(sample.free_disk)}</dd>
            </div>
            <div className="flex flex-col gap-0.5 border-l border-neutral-800 px-4 py-2.5">
              <dt className="text-neutral-500">Sessions</dt>
              <dd className="font-medium text-neutral-100 tabular-nums">{sample.sessions}</dd>
            </div>
          </dl>
        </div>
      ) : (
        <p className="mx-4 mt-4 mb-1 rounded-lg border border-dashed border-neutral-800 px-3 py-4 text-center text-xs text-neutral-500">No sample yet</p>
      )}

      {away && (
        <div className="mx-4 mt-3 flex flex-col gap-1.5 rounded-lg bg-red-400/10 px-3 py-2 text-xs text-red-300">
          <p>{plural(all.length, "terminal")} unreachable until it is heard from. Its numbers are the last known.</p>
          <OfflineWhy id={machine.id} name={machine.name} now={now} />
        </div>
      )}

      <States glyphs={all.map((r) => r.glyph)} />

      <Link to="/" search={{ machine: machine.id }} className="mx-4 mt-2 mb-3 self-start text-xs text-sky-300 hover:underline">
        {`${plural(machine.workspaces.length, "workspace")} · ${plural(sessions, "session")}`}
      </Link>
    </article>
  );
}

/** The machine's terminals counted by state, most urgent first, over a bar of the same shares. */
function States({ glyphs }: { glyphs: Glyph[] }) {
  if (glyphs.length === 0) return null;
  const counts = urgency.map((glyph) => ({ glyph, n: glyphs.filter((g) => g === glyph).length })).filter((c) => c.n > 0);
  return (
    <div className="flex flex-col gap-2 px-4 pt-3 pb-1">
      <div aria-hidden="true" className="flex h-1.5 gap-0.5 overflow-hidden rounded-full">
        {counts.map(({ glyph, n }) => (
          <span key={glyph} className={glyphFill[glyph]} style={{ flexGrow: n }} />
        ))}
      </div>
      <ul aria-label="Terminals by state" className="flex flex-wrap gap-x-3 gap-y-1 text-xs">
        {counts.map(({ glyph, n }) => (
          <li key={glyph} className={`flex items-center gap-1.5 ${glyphText[glyph]}`}>
            <StateGlyph glyph={glyph} still />
            {`${n} ${stateWord[glyph]}`}
          </li>
        ))}
      </ul>
    </div>
  );
}

/**
 * A line of one number over the last `covers` milliseconds, ending at `now` on the right, with the area
 * under it shaded and a dot on the newest point. `guide` draws a dashed line at that value.
 */
function Spark({
  points,
  value,
  top,
  now,
  covers,
  tone,
  label,
  guide,
  tall = false,
}: {
  points: Point[];
  value: (p: Point) => number;
  top: number;
  now: number;
  covers: number;
  tone: string;
  label: string;
  guide?: number;
  tall?: boolean;
}) {
  const h = 30;
  const xy = scaled(points, value, top, now, covers).map(([x, y]) => [x * 100, y * h] as const);
  const line = xy.map(([x, y]) => `${x.toFixed(2)},${y.toFixed(2)}`).join(" ");
  const last = xy.at(-1);
  const guideY = guide === undefined ? undefined : (1 - guide / top) * h;
  return (
    <div className={`relative ${tall ? "mx-4 mt-2 h-16" : "mt-1 h-6"} ${tone}`}>
      <svg role="img" aria-label={label} viewBox={`0 0 100 ${h}`} preserveAspectRatio="none" className="absolute inset-0 size-full overflow-visible">
        {guideY !== undefined && (
          <line x1="0" x2="100" y1={guideY} y2={guideY} className="stroke-neutral-700" strokeDasharray="3 3" vectorEffect="non-scaling-stroke" />
        )}
        {xy.length > 1 && (
          <>
            <polygon points={`${xy[0][0]},${h} ${line} ${last![0]},${h}`} fill="currentColor" opacity={0.12} />
            <polyline points={line} fill="none" stroke="currentColor" strokeWidth={1.5} strokeLinejoin="round" vectorEffect="non-scaling-stroke" />
          </>
        )}
      </svg>
      {guideY !== undefined && (
        <span className="pointer-events-none absolute left-0 -translate-y-full pb-0.5 text-[10px] text-neutral-600" style={{ top: `${(guideY / h) * 100}%` }}>
          1 per core
        </span>
      )}
      {last && (
        <span
          aria-hidden="true"
          className="pointer-events-none absolute size-1.5 -translate-x-1/2 -translate-y-1/2 rounded-full bg-current ring-2 ring-neutral-900"
          style={{ left: `${last[0]}%`, top: `${(last[1] / h) * 100}%` }}
        />
      )}
    </div>
  );
}

/** How often an offline card asks why the machine cannot be reached. */
const WHY_EVERY = 5_000;

/**
 * Why this machine last failed to reach an offline one, and a button that dials it now. The
 * daemon already dials every second; Check now gives a fresh answer on request.
 */
function OfflineWhy({ id, name, now }: { id: string; name: string; now: number }) {
  const client = useQueryClient();
  const key = ["machine-link", id];
  const link = useQuery({ queryKey: key, queryFn: () => machineLink(id), refetchInterval: WHY_EVERY, retry: false });
  const check = useMutation({
    mutationFn: () => checkMachine(id),
    onSettled: () => client.invalidateQueries({ queryKey: key }),
  });
  const why = link.data?.why;
  const ago = link.data?.ago_secs;
  return (
    <>
      {why && (
        <p className="text-red-200">
          <span className="text-red-300/80">Last try{ago !== null && ago !== undefined ? `, ${heardAgo(now - ago * 1000, now)}` : ""}: </span>
          <span className="font-mono">{why}</span>
        </p>
      )}
      <p className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          onClick={() => check.mutate()}
          disabled={check.isPending}
          className="rounded-md border border-red-300/30 px-2 py-0.5 font-medium text-red-200 hover:bg-red-400/10 disabled:opacity-60"
        >
          {check.isPending ? "Checking…" : "Check now"}
        </button>
        <span aria-live="polite">
          {check.data?.reached && `Reached ${name} just now. It shows online once it sends its records.`}
          {check.data && !check.data.reached && "Still not reached."}
          {check.error && `The check failed: ${check.error.message}`}
        </span>
      </p>
    </>
  );
}
