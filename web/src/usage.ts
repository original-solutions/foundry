// A machine's CPU and memory utilisation over 1, 7, 30 or 90 days, and the pure sums the Utilisation section shows.

import { ApiError, post, refused } from "./api";

/** The days a range can cover. */
export type Days = 1 | 7 | 30 | 90;

/** One bucket of a machine's utilisation, as percentages. `at` is the bucket's start in seconds since the epoch. */
export interface UsagePoint {
  at: number;
  /** How many minutes of samples the bucket holds. */
  minutes: number;
  cpu_mean: number;
  cpu_max: number;
  memory_mean: number;
  memory_max: number;
}

/** The answer of `POST /api/machines/{id}/usage`: buckets lowest `at` first, with none for a bucket without samples. */
export interface UsageAnswer {
  bucket_seconds: number;
  from: number;
  to: number;
  points: UsagePoint[];
}

/** The sentence a daemon that predates the `not_carried` reason answers (400) when a call is carried to an owner that does not know the route; read only when a refusal names no reason. See `crates/foundryd/src/sync/call.rs`. */
export const NOT_CARRIED = "a carried call names a route that is not carried";

/**
 * How long a machine's usage read may go without an answer. A linked peer whose daemon stalls would
 * otherwise hold the carried call open until the daemon's own limit, 15 minutes.
 */
export const USAGE_WAIT_MS = 30_000;

/** The error of a read that got no answer within `USAGE_WAIT_MS`, as the machine's row shows it. */
export const NO_ANSWER = `no answer in ${USAGE_WAIT_MS / 1000} s`;

/**
 * Reads `machine`'s utilisation over the last `days`, with `points` empty when the body has none, or throws the daemon's refusal as an `ApiError`.
 * With no answer within `USAGE_WAIT_MS` it throws an `Error` saying so (`NO_ANSWER`). When `signal` (the caller's) aborts first, it throws that abort instead.
 */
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

/** Whether `error` is a refusal that says the machine runs a Foundry too old to answer. */
export function isOlder(error: unknown): boolean {
  if (!(error instanceof ApiError)) return false;
  return error.status === 404 || (error.status === 400 && (error.reason === "not_carried" || (error.reason === undefined && error.message === NOT_CARRIED)));
}

/** A whole-number percentage, rounded half up. */
export function percent(n: number): string {
  return String(Math.floor(n + 0.5));
}

function weighted(points: UsagePoint[], value: (p: UsagePoint) => number): number | undefined {
  const minutes = points.reduce((sum, p) => sum + p.minutes, 0);
  return minutes > 0 ? points.reduce((sum, p) => sum + value(p) * p.minutes, 0) / minutes : undefined;
}

/** A machine's average CPU and memory over the range, weighted by minutes, and its highest CPU peak. */
export function machineSummary(points: UsagePoint[]): { cpu: number; peak: number; memory: number } | undefined {
  const cpu = weighted(points, (p) => p.cpu_mean);
  const memory = weighted(points, (p) => p.memory_mean);
  if (cpu === undefined || memory === undefined) return undefined;
  return { cpu, peak: Math.max(...points.map((p) => p.cpu_max)), memory };
}

/** The fleet's line: for each bucket, the mean of the machines that have a point in it, lowest `at` first. */
export function fleetLine(usages: UsageAnswer[]): { at: number; cpu: number; memory: number }[] {
  const buckets = new Map<number, UsagePoint[]>();
  for (const u of usages) for (const p of u.points) buckets.set(p.at, [...(buckets.get(p.at) ?? []), p]);
  const mean = (ps: UsagePoint[], value: (p: UsagePoint) => number) => ps.reduce((sum, p) => sum + value(p), 0) / ps.length;
  return [...buckets]
    .sort(([x], [y]) => x - y)
    .map(([at, ps]) => ({ at, cpu: mean(ps, (p) => p.cpu_mean), memory: mean(ps, (p) => p.memory_mean) }));
}

/** The fleet's average CPU and memory, weighted by minutes over every machine's points, and its busiest bucket's CPU. */
export function fleetSummary(usages: UsageAnswer[]): { cpu: number; busiest: number; memory: number } | undefined {
  const all = usages.flatMap((u) => u.points);
  const cpu = weighted(all, (p) => p.cpu_mean);
  const memory = weighted(all, (p) => p.memory_mean);
  if (cpu === undefined || memory === undefined) return undefined;
  return { cpu, busiest: Math.max(...fleetLine(usages).map((p) => p.cpu)), memory };
}

/** Splits `points` into runs of consecutive buckets, a new run after any gap. */
export function runs<T extends { at: number }>(points: T[], bucketSeconds: number): T[][] {
  const out: T[][] = [];
  for (const p of points) {
    const run = out.at(-1);
    if (run && p.at - run[run.length - 1].at === bucketSeconds) run.push(p);
    else out.push([p]);
  }
  return out;
}
