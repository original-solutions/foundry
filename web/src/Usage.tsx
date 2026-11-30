import { useQueries } from "@tanstack/react-query";
import { useState } from "react";
import { ApiError } from "./api";
import { buttonShape, pressed } from "./Modal";
import { fetchUsage, fleetLine, fleetSummary, isOlder, machineSummary, percent, pointsOf, runs, type Days, type Usage } from "./usage";

const RANGES: { days: Days; name: string; words: string }[] = [
  { days: 1, name: "1 day", words: "last day" },
  { days: 7, name: "7 days", words: "last 7 days" },
  { days: 30, name: "30 days", words: "last 30 days" },
  { days: 90, name: "90 days", words: "last 90 days" },
];

const REFRESH_MS = 5 * 60_000;
const HEIGHT = 30;

/** One line of a chart: its values by bucket, how it is told apart, and how faint it is. */
interface Series {
  key: string;
  at: { at: number; value: number }[];
  tone: string;
  opacity?: number;
}

/**
 * The Utilisation section: CPU and memory as a percentage over a range the reader picks, for the fleet
 * and then each machine. Every machine is read when the section mounts, when the range changes and every 5 minutes.
 */
export function Usage({ machines }: { machines: { id: string; name: string }[] }) {
  const [days, setDays] = useState<Days>(7);
  const range = RANGES.find((r) => r.days === days)!;
  const results = useQueries({
    queries: machines.map((m) => ({
      queryKey: ["usage", m.id, days],
      queryFn: () => fetchUsage(m.id, days),
      retry: false,
      refetchInterval: REFRESH_MS,
    })),
  });
  const loading = results.some((r) => r.isPending);
  const answered = results.flatMap((r) => (r.data ? [r.data] : []));
  const failed = machines.length - answered.length;
  const summary = fleetSummary(answered);
  const first = answered[0];
  const from = Math.min(...answered.map((u) => u.from));
  const to = Math.max(...answered.map((u) => u.to));
  const fleet = fleetLine(answered);
  return (
    <section aria-label="Utilisation" className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="text-sm font-medium text-neutral-100">Utilisation</h2>
        <div role="group" aria-label="Range" className="flex items-center gap-1.5 text-xs">
          {RANGES.map((r) => (
            <button
              key={r.days}
              type="button"
              aria-pressed={days === r.days}
              onClick={() => setDays(r.days)}
              className={`${buttonShape} ${pressed} border-neutral-700 text-neutral-300 hover:bg-neutral-800`}
            >
              {r.name}
            </button>
          ))}
        </div>
      </div>
      {loading ? (
        <p role="status" className="text-xs text-neutral-500">
          Loading utilisation…
        </p>
      ) : (
        <ul className="flex flex-col gap-3">
          <li aria-label="Fleet" className="rounded-xl border border-neutral-800 bg-neutral-900/60 p-4">
            <p className="text-sm text-neutral-200">
              {summary
                ? `Fleet: CPU average ${percent(summary.cpu)}%, busiest ${percent(summary.busiest)}% · memory average ${percent(summary.memory)}%`
                : "Fleet: no utilisation recorded in this range"}
              {failed > 0 && ` · from ${answered.length} of ${machines.length} machines`}
            </p>
            {summary && first && (
              <Chart
                from={from}
                to={to}
                bucket={first.bucket_seconds}
                words={range.words}
                names="CPU and memory"
                series={[
                  { key: "cpu", at: fleet.map((p) => ({ at: p.at, value: p.cpu })), tone: "text-sky-400" },
                  { key: "memory", at: fleet.map((p) => ({ at: p.at, value: p.memory })), tone: "text-violet-400" },
                ]}
              />
            )}
          </li>
          {machines.map((m, i) => (
            <li key={m.id} aria-label={m.name} className="rounded-xl border border-neutral-800 bg-neutral-900/60 p-4">
              <h3 className="text-[15px] font-semibold text-neutral-100">{m.name}</h3>
              <MachineRow usage={results[i].data} error={results[i].error} words={range.words} />
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

function MachineRow({ usage, error, words }: { usage: Usage | undefined; error: Error | null; words: string }) {
  if (!usage) {
    const status = error instanceof ApiError ? error.status : undefined;
    const message = error?.message ?? "no answer";
    return <p className="text-xs text-neutral-400">{isOlder(status, message) ? "Runs an older Foundry. Update it to see its usage." : `Usage could not be loaded: ${message}`}</p>;
  }
  const points = pointsOf(usage);
  const summary = machineSummary(points);
  if (!summary) return <p className="text-xs text-neutral-400">No utilisation recorded in this range</p>;
  return (
    <>
      <p className="text-sm text-neutral-200">
        CPU average {percent(summary.cpu)}%, peak {percent(summary.peak)}% · memory average {percent(summary.memory)}%
      </p>
      <Chart
        from={usage.from}
        to={usage.to}
        bucket={usage.bucket_seconds}
        words={words}
        names="CPU mean, CPU max and memory mean"
        series={[
          { key: "cpu-max", at: points.map((p) => ({ at: p.at, value: p.cpu_max })), tone: "text-sky-400", opacity: 0.4 },
          { key: "cpu-mean", at: points.map((p) => ({ at: p.at, value: p.cpu_mean })), tone: "text-sky-400" },
          { key: "memory-mean", at: points.map((p) => ({ at: p.at, value: p.memory_mean })), tone: "text-violet-400" },
        ]}
      />
    </>
  );
}

/** Lines over `from` to `to` on a 0 to 100% axis. A missing bucket breaks a line; a lone bucket is drawn across its own width. */
function Chart({ from, to, bucket, words, names, series }: { from: number; to: number; bucket: number; words: string; names: string; series: Series[] }) {
  const span = to - from || 1;
  const x = (at: number) => (Math.min(Math.max(at - from, 0), span) / span) * 100;
  const y = (v: number) => (1 - Math.min(Math.max(v, 0), 100) / 100) * HEIGHT;
  const range = (s: Series) => {
    const values = s.at.map((p) => p.value);
    return `${percent(Math.min(...values))}% to ${percent(Math.max(...values))}%`;
  };
  const shown = series.filter((s) => s.opacity === undefined);
  const label = `${names}, ${words}: ${shown.map((s) => `${s.key.startsWith("cpu") ? "CPU" : "memory"} from ${range(s)}`).join(", ")}`;
  return (
    <div className="mt-2 h-16">
      <svg role="img" aria-label={label} viewBox={`0 0 100 ${HEIGHT}`} preserveAspectRatio="none" className="size-full overflow-visible">
        {series.map((s) =>
          runs(s.at, bucket).map((run) => {
            const coords = run.length === 1 ? [[run[0].at, run[0].value] as const, [run[0].at + bucket, run[0].value] as const] : run.map((p) => [p.at, p.value] as const);
            return (
              <g key={`${s.key}-${run[0].at}`} className={s.tone}>
                <polyline
                  data-series={s.key}
                  points={coords.map(([at, v]) => `${x(at).toFixed(2)},${y(v).toFixed(2)}`).join(" ")}
                  fill="none"
                  stroke="currentColor"
                  strokeWidth={1.5}
                  opacity={s.opacity}
                  vectorEffect="non-scaling-stroke"
                />
              </g>
            );
          }),
        )}
      </svg>
    </div>
  );
}
