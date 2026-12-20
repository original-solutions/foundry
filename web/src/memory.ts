import { useEffect, useRef, useState } from "react";
import type { AnyRecord, SharedSettings } from "./api";
import { newerSample, type FleetState, type LatestSamples } from "./fleet";
import { sessionEnded } from "./labels";
import { readStoredJson, storeJson } from "./storage";
import type { TelemetryStore } from "./useFleet";

export const MEMORY_KEY = "foundry.last";
export const KEEP_AFTER = 1000;
export const KEEP_EVERY = 10_000;
const VERSION = 1;

export interface Remembered {
  at: number;
  records: AnyRecord[];
  settings: SharedSettings;
}

export const withLatest = (records: AnyRecord[], latest: LatestSamples): AnyRecord[] =>
  records.map((r) => {
    if (r.kind !== "machine_sample") return r;
    const live = latest[r.owner];
    return live && newerSample(r, live) ? { ...r, version: live.version, body: live.body } : r;
  });

const shown = (r: AnyRecord) => !((r.kind === "session" && sessionEnded(r.body.state)) || (r.kind === "terminal" && r.body.state === "exited"));

export function kept(records: AnyRecord[]): AnyRecord[] {
  const used = new Set<string>();
  const ended = new Set<string>();
  for (const r of records) if (r.kind === "session" && !r.deleted) (shown(r) ? used : ended).add(r.body.terminal);
  const left = records.filter((r) => (r.kind === "terminal" ? used.has(r.body.id) || (shown(r) && !ended.has(r.body.id)) : shown(r)));
  const named = new Set<string>();
  for (const r of left) if (r.kind === "session" || r.kind === "terminal") named.add(r.body.workspace);
  return left.filter((r) => r.kind !== "workspace" || !r.deleted || named.has(r.body.id));
}

const remember = (records: AnyRecord[], settings: SharedSettings, at: number, latest: LatestSamples = {}) =>
  storeJson(MEMORY_KEY, { v: VERSION, at, records: withLatest(records, latest), settings });

export function keep(state: FleetState, at: number, latest: LatestSamples = {}) {
  if (!state.synced) return;
  remember(kept(state.records), state.settings, at, latest);
}

export function recall(): Remembered | undefined {
  const read = readStoredJson(MEMORY_KEY);
  const stored = read && typeof read === "object" ? (read as { v?: unknown; at?: unknown; records?: unknown; settings?: unknown }) : undefined;
  if (stored?.v !== VERSION || typeof stored.at !== "number" || !Array.isArray(stored.records) || typeof stored.settings !== "object" || !stored.settings) return undefined;
  return { at: stored.at, records: stored.records as AnyRecord[], settings: stored.settings as SharedSettings };
}

interface Written {
  records?: AnyRecord[];
  settings?: SharedSettings;
  at: number;
}

function same(written: Written | undefined, records: AnyRecord[], settings: SharedSettings) {
  const before = written?.records;
  return !!before && written.settings === settings && before.length === records.length && before.every((r, i) => r === records[i]);
}

export function useMemory(state: FleetState, live: boolean, telemetry?: TelemetryStore): Remembered | undefined {
  const [memory] = useState(recall);
  const latest = useRef({ state, live, telemetry });
  const pending = useRef<ReturnType<typeof setTimeout>>(undefined);
  const written = useRef<Written>(undefined);
  const flush = useRef(() => {
    clearTimeout(pending.current);
    pending.current = undefined;
    const now = latest.current;
    if (!now.live || !now.state.synced) return;
    const at = Date.now();
    const records = kept(now.state.records);
    const stored = remember(records, now.state.settings, at, now.telemetry?.getSnapshot().latest);
    written.current = stored ? { records, settings: now.state.settings, at } : { at };
  });
  useEffect(() => {
    latest.current = { state, live, telemetry };
    if (!state.synced || !live || pending.current || same(written.current, kept(state.records), state.settings)) return;
    const last = written.current;
    pending.current = setTimeout(() => flush.current(), last ? Math.max(KEEP_AFTER, last.at + KEEP_EVERY - Date.now()) : KEEP_AFTER);
  }, [state, live, telemetry]);
  useEffect(() => {
    const now = () => {
      if (pending.current) flush.current();
    };
    const hide = () => {
      if (document.visibilityState === "hidden") now();
    };
    document.addEventListener("visibilitychange", hide);
    window.addEventListener("pagehide", now);
    return () => {
      document.removeEventListener("visibilitychange", hide);
      window.removeEventListener("pagehide", now);
      clearTimeout(pending.current);
      pending.current = undefined;
    };
  }, []);
  return memory;
}
