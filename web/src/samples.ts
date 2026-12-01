import type { AnyRecord } from "./api";

export const SAMPLES_WINDOW = 10 * 60_000;

export interface Point {
  version: number;
  at: number;
  load: number;
  memory: number;
}

export interface Trace {
  points: Point[];
  heard?: number;
}

export type History = Record<string, Trace>;

export function remember(history: History, records: AnyRecord[], now: number): History {
  let next = history;
  for (const r of records) {
    if (r.kind !== "machine_sample") continue;
    const trace = next[r.owner];
    const last = trace?.points.at(-1);
    if (last && r.version <= last.version) continue;
    const point = { version: r.version, at: now, load: r.body.load_per_core, memory: r.body.free_memory };
    const points = [...(trace?.points ?? []), point].filter((p) => now - p.at <= SAMPLES_WINDOW);
    next = { ...next, [r.owner]: { points, heard: trace ? now : undefined } };
  }
  return next;
}

export function heardAgo(heard: number | undefined, now: number): string | undefined {
  if (heard === undefined) return undefined;
  const seconds = Math.floor((now - heard) / 1000);
  if (seconds < 1) return "just now";
  if (seconds < 60) return `${seconds} s ago`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)} min ago`;
  return `${Math.floor(seconds / 3600)} h ago`;
}

const SHORTEST = 60_000;

export function span(points: Point[], now: number): number {
  const oldest = points.at(0)?.at ?? now;
  return Math.min(SAMPLES_WINDOW, Math.max(SHORTEST, now - oldest));
}

export const spanWords = (span: number) => `last ${Math.ceil(span / 60_000)} min`;

export function scaled(points: Point[], value: (p: Point) => number, top: number, now: number, span: number): [number, number][] {
  return points.map((p) => [1 - (now - p.at) / span, 1 - Math.min(value(p) / top, 1)]);
}
