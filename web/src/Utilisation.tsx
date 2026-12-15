import { useQueries } from "@tanstack/react-query";
import { useLayoutEffect, useRef, useState, type PointerEvent, type ReactNode } from "react";
import { useWidth } from "./media";
import { buttonShape, pressed } from "./Modal";
import { browserZone } from "./scheduleApi";
import { readStored, store } from "./storage";
import { fetchUsage, fleetLine, fleetSummary, isOlder, keepUsage, keptUsage, machineSummary, percent, runs, ticks, when, type Days, type UsageAnswer } from "./usage";

const RANGES: { days: Days; name: string; words: string }[] = [
  { days: 1, name: "1 day", words: "last day" },
  { days: 7, name: "7 days", words: "last 7 days" },
  { days: 30, name: "30 days", words: "last 30 days" },
  { days: 90, name: "90 days", words: "last 90 days" },
];

export const RANGE_KEY = "foundry.usageRange";

function keptRange(): Days {
  return RANGES.find((r) => String(r.days) === readStored(RANGE_KEY))?.days ?? 7;
}

const REFRESH_MS = 5 * 60_000;
const HEIGHT = 30;
const APART = 8;

const COLUMNS = "grid grid-cols-[minmax(0,3fr)_2.75rem_2.75rem_minmax(0,2fr)_2.75rem] gap-x-3 md:grid-cols-[minmax(6rem,10rem)_minmax(0,3fr)_3rem_3rem_minmax(0,2fr)_3rem]";
const ROW = "col-span-full grid grid-cols-subgrid items-center gap-y-1.5 border-t border-neutral-800 px-4 py-3";
const NAME = "col-span-full min-w-0 md:col-span-1";

interface Values {
  cpu: number;
  peak?: number;
  memory: number;
}

interface Line {
  key: string;
  at: { at: number; value: number }[];
}

export function Utilisation({ machines }: { machines: { id: string; name: string }[] }) {
  const [days, setDays] = useState<Days>(keptRange);
  const [hover, setHover] = useState<number>();
  const range = RANGES.find((r) => r.days === days)!;
  const results = useQueries({
    queries: machines.map((m) => ({
      queryKey: ["usage", m.id, days],
      queryFn: async ({ signal }) => {
        const answer = await fetchUsage(m.id, days, signal);
        keepUsage(m.id, days, answer, machines.map((n) => n.id));
        return answer;
      },
      initialData: () => keptUsage(m.id, days)?.answer,
      initialDataUpdatedAt: () => keptUsage(m.id, days)?.at,
      retry: false,
      refetchInterval: REFRESH_MS,
      refetchOnWindowFocus: false,
    })),
  });
  const loading = results.every((r) => r.isPending);
  const updating = results.some((r) => r.isFetching);
  const latest = results.map((r) => (r.isError ? undefined : r.data));
  const answered = latest.flatMap((u) => (u ? [u] : []));
  const failed = machines.length - answered.length;
  const summary = fleetSummary(answered);
  const first = answered[0];
  const span = first && { from: Math.min(...answered.map((u) => u.from)), to: Math.max(...answered.map((u) => u.to)), bucket: first.bucket_seconds };
  const fleet = fleetLine(answered);
  const zone = browserZone();
  const chart = { span, words: range.words, hover, onHover: setHover };
  const atHover = <T extends { at: number }>(points: T[]): T | null | undefined => (hover === undefined ? undefined : (points.find((p) => p.at === hover) ?? null));
  const fleetAt = atHover(fleet);
  return (
    <section aria-label="Utilisation" className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="flex items-baseline gap-2 text-sm font-medium text-neutral-100">
          Utilisation
          {updating && !loading && <span className="text-xs font-normal text-neutral-500">Updating…</span>}
        </h2>
        <div role="group" aria-label="Range" className="flex items-center gap-1.5 text-xs">
          {RANGES.map((r) => (
            <button
              key={r.days}
              type="button"
              aria-pressed={days === r.days}
              onClick={() => {
                setHover(undefined);
                setDays(r.days);
                store(RANGE_KEY, String(r.days));
              }}
              className={`${buttonShape} ${pressed} border-neutral-700 text-neutral-300 hover:bg-neutral-800`}
            >
              {r.name}
            </button>
          ))}
        </div>
      </div>
      <p className="text-xs text-neutral-500">Sessions on Vims are not counted here: they run on Vims, not on these machines.</p>
      {loading ? (
        <p role="status" className="text-xs text-neutral-500">
          Loading utilisation…
        </p>
      ) : (
        <div role="table" aria-label="Utilisation by machine" className={`${COLUMNS} rounded-xl border border-neutral-800 bg-neutral-900/60 text-sm`}>
          <div role="row" className="col-span-full grid grid-cols-subgrid items-end px-4 pt-3 pb-2 text-xs text-neutral-500">
            <span role="columnheader" className="hidden truncate font-mono text-neutral-300 md:block">
              {hover !== undefined && span ? when(hover, span.bucket, zone) : "Machine"}
            </span>
            <span role="columnheader" aria-label="CPU" className="flex items-center gap-3">
              <span className="font-medium text-neutral-300">CPU</span>
              <span className="hidden items-center gap-1.5 md:flex">
                <span className="h-0.5 w-3 rounded-full bg-sky-400" />
                average
              </span>
              <span className="hidden items-center gap-1.5 md:flex">
                <span className="h-2 w-3 rounded-sm bg-sky-400/25" />
                peak
              </span>
            </span>
            <span role="columnheader" aria-label="CPU average" className="text-right">
              avg
            </span>
            <span role="columnheader" aria-label="CPU peak" className="text-right">
              peak
            </span>
            <span role="columnheader" aria-label="Memory" className="font-medium text-neutral-300">
              Memory
            </span>
            <span role="columnheader" aria-label="Memory average" className="text-right">
              avg
            </span>
          </div>
          <div role="row" aria-label="Fleet" className={ROW}>
            <span role="rowheader" className={NAME}>
              <span className="font-semibold text-neutral-100">Fleet</span>
              {failed > 0 && <span className="block text-xs text-neutral-500">{`${answered.length} of ${machines.length} machines`}</span>}
            </span>
            {summary ? (
              <Numbers
                chart={chart}
                cpu={[{ key: "cpu-mean", at: fleet.map((p) => ({ at: p.at, value: p.cpu })) }]}
                memory={fleet.map((p) => ({ at: p.at, value: p.memory }))}
                shown={fleetAt === undefined ? { cpu: summary.cpu, peak: summary.busiest, memory: summary.memory } : fleetAt && { cpu: fleetAt.cpu, memory: fleetAt.memory }}
                peakTitle="The fleet's busiest bucket"
              />
            ) : (
              <Message>{answered.length === 0 && failed > 0 ? "No utilisation could be loaded" : "No utilisation recorded in this range"}</Message>
            )}
          </div>
          {machines.map((m, i) => (
            <div key={m.id} role="row" aria-label={m.name} className={ROW}>
              <span role="rowheader" title={m.name} className={`${NAME} truncate font-semibold text-neutral-100`}>
                {m.name}
              </span>
              {results[i].isPending ? <Message>Loading…</Message> : <MachineRow usage={latest[i]} error={results[i].error} chart={chart} atHover={atHover} />}
            </div>
          ))}
          {span && summary && (
            <div role="row" aria-label="Time" className="col-span-full grid grid-cols-subgrid px-4 pt-1 pb-3 text-[11px] text-neutral-500">
              <span role="cell" className="hidden md:block" />
              <Axis span={span} days={days} zone={zone} />
              <span role="cell" />
              <span role="cell" />
              <Axis span={span} days={days} zone={zone} />
              <span role="cell" />
            </div>
          )}
        </div>
      )}
    </section>
  );
}

interface ChartContext {
  span: { from: number; to: number; bucket: number } | undefined;
  words: string;
  hover: number | undefined;
  onHover: (at: number | undefined) => void;
}

function MachineRow({ usage, error, chart, atHover }: { usage: UsageAnswer | undefined; error: Error | null; chart: ChartContext; atHover: <T extends { at: number }>(points: T[]) => T | null | undefined }) {
  if (!usage) {
    const message = error?.message ?? "no answer";
    return <Message>{isOlder(error) ? "Runs an older Foundry. Update it to see its usage." : `Usage could not be loaded: ${message}`}</Message>;
  }
  const points = usage.points;
  const summary = machineSummary(points);
  if (!summary) return <Message>No utilisation recorded in this range</Message>;
  const at = atHover(points);
  return (
    <Numbers
      chart={chart}
      cpu={[
        { key: "cpu-peak", at: points.map((p) => ({ at: p.at, value: p.cpu_max })) },
        { key: "cpu-mean", at: points.map((p) => ({ at: p.at, value: p.cpu_mean })) },
      ]}
      memory={points.map((p) => ({ at: p.at, value: p.memory_mean }))}
      shown={at === undefined ? summary : at && { cpu: at.cpu_mean, peak: at.cpu_max, memory: at.memory_mean }}
    />
  );
}

function Numbers({ chart, cpu, memory, shown, peakTitle }: { chart: ChartContext; cpu: Line[]; memory: Line["at"]; shown: Values | null; peakTitle?: string }) {
  const cell = (n: number | undefined) => (n === undefined ? "–" : `${percent(n)}%`);
  return (
    <>
      <Chart chart={chart} lines={cpu} name="CPU" tone="text-sky-400" />
      <span role="cell" data-value className="text-right font-mono text-neutral-100 tabular-nums">
        {cell(shown?.cpu)}
      </span>
      <span role="cell" data-value title={peakTitle} className="text-right font-mono text-neutral-400 tabular-nums">
        {cell(shown?.peak)}
      </span>
      <Chart chart={chart} lines={[{ key: "memory-mean", at: memory }]} name="memory" tone="text-violet-400" />
      <span role="cell" data-value className="text-right font-mono text-neutral-100 tabular-nums">
        {cell(shown?.memory)}
      </span>
    </>
  );
}

function Message({ children }: { children: ReactNode }) {
  return (
    <span role="cell" className="col-span-full text-xs text-neutral-400 md:col-span-5">
      {children}
    </span>
  );
}

function apart(width: number, labels: number[]): boolean {
  const boxes = labels.map((w, k) => {
    const at = (width * k) / (labels.length - 1);
    const left = k === 0 ? 0 : k === labels.length - 1 ? width - w : at - w / 2;
    return { left, right: left + w };
  });
  return boxes.every((box, k) => k === 0 || box.left - boxes[k - 1].right >= APART);
}

function Axis({ span, days, zone }: { span: { from: number; to: number }; days: Days; zone: string }) {
  const cell = useRef<HTMLSpanElement>(null);
  const width = useWidth(cell);
  const marks = ticks(span.from, span.to, days, zone);
  const labels = marks.map((t) => t.label).join("\n");
  const [crowded, setCrowded] = useState(false);
  const [cramped, setCramped] = useState(false);
  const [bare, setBare] = useState(false);
  useLayoutEffect(() => {
    const sizes = [...(cell.current?.children ?? [])].map((t) => t.getBoundingClientRect().width);
    setCrowded(width !== undefined && !apart(width, sizes));
    setCramped(width !== undefined && sizes.length === 5 && !apart(width, [sizes[0], sizes[2], sizes[4]]));
    setBare(width !== undefined && sizes.length === 5 && !apart(width, [sizes[0], sizes[4]]));
  }, [width, labels]);
  return (
    <span ref={cell} role="cell" data-axis className="relative h-4">
      {marks.map((t) => (
        <span key={t.x} className={`absolute whitespace-nowrap ${t.x === 0 ? "" : t.x === 100 ? "-translate-x-full" : "-translate-x-1/2"} ${t.x === 25 || t.x === 75 ? `hidden lg:inline ${crowded ? "invisible" : ""}` : (t.x === 50 && cramped) || (t.x === 0 && bare) ? "invisible" : ""}`} style={{ left: `${t.x}%` }}>
          {t.label}
        </span>
      ))}
    </span>
  );
}

function Chart({ chart, lines, name, tone }: { chart: ChartContext; lines: Line[]; name: string; tone: string }) {
  const { span, words, hover, onHover } = chart;
  if (!span) return <span role="cell" />;
  const { from, to, bucket } = span;
  const width = to - from || 1;
  const x = (at: number) => (Math.min(Math.max(at - from, 0), width) / width) * 100;
  const y = (v: number) => (1 - Math.min(Math.max(v, 0), 100) / 100) * HEIGHT;
  const xy = (at: number, v: number) => `${x(at).toFixed(2)},${y(v).toFixed(2)}`;
  const range = (l: Line) => {
    const values = l.at.map((p) => p.value);
    return `from ${percent(Math.min(...values))}% to ${percent(Math.max(...values))}%`;
  };
  const mean = lines.find((l) => l.key.endsWith("-mean"))!;
  const peak = lines.find((l) => l.key === "cpu-peak");
  const label = `${words}: ${name} average ${range(mean)}${peak ? `, peak ${range(peak)}` : ""}`;
  const drawn = (run: Line["at"]) => (run.length === 1 ? [run[0], { at: run[0].at + bucket, value: run[0].value }] : run);
  const move = (event: PointerEvent<HTMLElement>) => {
    const box = event.currentTarget.getBoundingClientRect();
    if (box.width <= 0) return;
    const t = from + ((event.clientX - box.left) / box.width) * width;
    onHover(Math.floor(Math.min(Math.max(t, from), to - 1) / bucket) * bucket);
  };
  return (
    <span role="cell" data-chart className={`relative block h-10 ${tone}`} onPointerMove={move} onPointerLeave={() => onHover(undefined)}>
      <svg role="img" aria-label={label} viewBox={`0 0 100 ${HEIGHT}`} preserveAspectRatio="none" className="size-full overflow-visible">
        <line x1={0} x2={100} y1={y(50)} y2={y(50)} className="text-neutral-700" stroke="currentColor" strokeDasharray="2 3" vectorEffect="non-scaling-stroke" />
        {peak &&
          runs(peak.at, bucket).map((run) => {
            const under = run.map((p) => ({ at: p.at, value: mean.at.find((m) => m.at === p.at)?.value ?? p.value }));
            const outline = [...drawn(run), ...drawn(under).reverse()];
            return <polygon key={`peak-${run[0].at}`} data-series="cpu-peak" points={outline.map((p) => xy(p.at, p.value)).join(" ")} fill="currentColor" opacity={0.2} />;
          })}
        {runs(mean.at, bucket).map((run) => (
          <polyline key={`${mean.key}-${run[0].at}`} data-series={mean.key} points={drawn(run).map((p) => xy(p.at, p.value)).join(" ")} fill="none" stroke="currentColor" strokeWidth={1.5} vectorEffect="non-scaling-stroke" />
        ))}
        {hover !== undefined && hover >= from && hover < to && (
          <line data-crosshair={x(hover).toFixed(2)} x1={x(hover)} x2={x(hover)} y1={0} y2={HEIGHT} className="text-neutral-400" stroke="currentColor" vectorEffect="non-scaling-stroke" />
        )}
      </svg>
    </span>
  );
}
