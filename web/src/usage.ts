
import { ApiError, post, refused } from "./api";

export type Days = 1 | 7 | 30 | 90;

export interface UsagePoint {
  at: number;
  minutes: number;
  cpu_mean: number;
  cpu_max: number;
  memory_mean: number;
  memory_max: number;
}

export interface UsageAnswer {
  bucket_seconds: number;
  from: number;
  to: number;
  points: UsagePoint[];
}

export const NOT_CARRIED = "a carried call names a route that is not carried";

export const USAGE_WAIT_MS = 30_000;

export const NO_ANSWER = `no answer in ${USAGE_WAIT_MS / 1000} s`;

export async function fetchUsage(machine: string, days: Days, signal?: AbortSignal): Promise<UsageAnswer> {
  signal?.throwIfAborted();
  const stop = new AbortController();
  let late = false;
  const timer = setTimeout(() => {
    late = true;
    stop.abort();
  }, USAGE_WAIT_MS);
  const follow = () => stop.abort(signal?.reason);
  signal?.addEventListener("abort", follow, { once: true });
  let answer: { status: number; json: Record<string, unknown> };
  try {
    answer = await post(`/api/machines/${encodeURIComponent(machine)}/usage`, { days }, { signal: stop.signal });
  } catch (error) {
    if (late && !signal?.aborted) throw new Error(NO_ANSWER, { cause: error });
    throw error;
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener("abort", follow);
  }
  const { status, json } = answer;
  if (status < 200 || status >= 300) throw refused(status, json);
  const points = Array.isArray(json.points) ? json.points : [];
  return { ...json, points } as unknown as UsageAnswer;
}

export function isOlder(error: unknown): boolean {
  if (!(error instanceof ApiError)) return false;
  return error.status === 404 || (error.status === 400 && (error.reason === "not_carried" || (error.reason === undefined && error.message === NOT_CARRIED)));
}

export function percent(n: number): string {
  return String(Math.floor(n + 0.5));
}

function weighted(points: UsagePoint[], value: (p: UsagePoint) => number): number | undefined {
  const minutes = points.reduce((sum, p) => sum + p.minutes, 0);
  return minutes > 0 ? points.reduce((sum, p) => sum + value(p) * p.minutes, 0) / minutes : undefined;
}

export function machineSummary(points: UsagePoint[]): { cpu: number; peak: number; memory: number } | undefined {
  const cpu = weighted(points, (p) => p.cpu_mean);
  const memory = weighted(points, (p) => p.memory_mean);
  if (cpu === undefined || memory === undefined) return undefined;
  return { cpu, peak: Math.max(...points.map((p) => p.cpu_max)), memory };
}

export function fleetLine(usages: UsageAnswer[]): { at: number; cpu: number; memory: number }[] {
  const buckets = new Map<number, UsagePoint[]>();
  for (const u of usages) for (const p of u.points) buckets.set(p.at, [...(buckets.get(p.at) ?? []), p]);
  const mean = (ps: UsagePoint[], value: (p: UsagePoint) => number) => ps.reduce((sum, p) => sum + value(p), 0) / ps.length;
  return [...buckets]
    .sort(([x], [y]) => x - y)
    .map(([at, ps]) => ({ at, cpu: mean(ps, (p) => p.cpu_mean), memory: mean(ps, (p) => p.memory_mean) }));
}

export function fleetSummary(usages: UsageAnswer[]): { cpu: number; busiest: number; memory: number } | undefined {
  const all = usages.flatMap((u) => u.points);
  const cpu = weighted(all, (p) => p.cpu_mean);
  const memory = weighted(all, (p) => p.memory_mean);
  if (cpu === undefined || memory === undefined) return undefined;
  return { cpu, busiest: Math.max(...fleetLine(usages).map((p) => p.cpu)), memory };
}

export function runs<T extends { at: number }>(points: T[], bucketSeconds: number): T[][] {
  const out: T[][] = [];
  for (const p of points) {
    const run = out.at(-1);
    if (run && p.at - run[run.length - 1].at === bucketSeconds) run.push(p);
    else out.push([p]);
  }
  return out;
}
