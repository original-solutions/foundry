
import { ApiError, post, refused } from "./api";
import type { UsageAnswer, UsagePoint } from "./generated/rest";
import { readStoredJson, storeJson } from "./storage";

export type Days = 1 | 7 | 30 | 90;

export type { UsageAnswer, UsagePoint } from "./generated/rest";

export const USAGE_WAIT_MS = 30_000;

export const NO_ANSWER = `no answer in ${USAGE_WAIT_MS / 1000} s`;

export async function carriedPost(path: string, body: unknown, signal?: AbortSignal): Promise<Record<string, unknown>> {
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
    answer = await post(path, body, { signal: stop.signal });
  } catch (error) {
    if (late && !signal?.aborted) throw new Error(NO_ANSWER, { cause: error });
    throw error;
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener("abort", follow);
  }
  const { status, json } = answer;
  if (status < 200 || status >= 300) throw refused(status, json);
  return json;
}

export async function fetchUsage(machine: string, days: Days, signal?: AbortSignal): Promise<UsageAnswer> {
  const json = await carriedPost(`/api/machines/${encodeURIComponent(machine)}/usage`, { days }, signal);
  const points = Array.isArray(json.points) ? json.points.filter(isPoint) : [];
  return { ...json, points } as UsageAnswer;
}

const POINT_FIELDS = ["at", "minutes", "cpu_mean", "cpu_max", "memory_mean", "memory_max"] as const;

function isPoint(value: unknown): value is UsagePoint {
  return typeof value === "object" && value !== null && POINT_FIELDS.every((field) => typeof (value as Record<string, unknown>)[field] === "number");
}

export function isOlder(error: unknown): boolean {
  if (!(error instanceof ApiError)) return false;
  return error.status === 404 || (error.status === 400 && (error.reason === "not_carried" || error.reason === undefined));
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

export function ticks(from: number, to: number, days: Days, zone: string): { x: number; label: string }[] {
  const format = new Intl.DateTimeFormat("en-GB", days === 1 ? { timeZone: zone, hour: "2-digit", minute: "2-digit", hourCycle: "h23" } : { timeZone: zone, weekday: "short", day: "numeric", month: "short" });
  return [0, 1, 2, 3, 4].map((k) => ({ x: k * 25, label: k === 4 ? "now" : format.format((from + ((to - from) * k) / 4) * 1000) }));
}

export function when(at: number, bucketSeconds: number, zone: string): string {
  const daily = bucketSeconds >= 86_400;
  return new Intl.DateTimeFormat("en-GB", { timeZone: zone, weekday: "short", day: "numeric", month: "short", ...(daily ? {} : { hour: "2-digit", minute: "2-digit", hourCycle: "h23" }) }).format(at * 1000);
}

export const USAGE_KEY = "foundry.usage";

interface Kept {
  at: number;
  answer: UsageAnswer;
}

function keptAll(): Record<string, Kept> {
  const read = readStoredJson(USAGE_KEY);
  if (typeof read !== "object" || read === null || Array.isArray(read)) return {};
  return Object.fromEntries(Object.entries(read).filter(([, k]) => typeof k?.at === "number" && Array.isArray(k?.answer?.points) && k.answer.points.every(isPoint))) as Record<string, Kept>;
}

export function keptUsage(machine: string, days: Days): Kept | undefined {
  return keptAll()[`${machine}/${days}`];
}

export function keepUsage(machine: string, days: Days, answer: UsageAnswer, machines: string[], at = Date.now()) {
  const listed = Object.entries(keptAll()).filter(([key]) => machines.includes(key.slice(0, key.lastIndexOf("/"))));
  storeJson(USAGE_KEY, { ...Object.fromEntries(listed), [`${machine}/${days}`]: { at, answer } });
}
