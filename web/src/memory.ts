import { useEffect, useRef, useState } from "react";
import type { AnyRecord, SharedSettings } from "./api";
import { newerSample, type FleetState, type LatestSamples } from "./fleet";
import { readStoredJson, storeJson } from "./storage";
import type { TelemetryStore } from "./useFleet";

export const MEMORY_KEY = "foundry.last";
export const KEEP_AFTER = 1000;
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

export function keep(state: FleetState, at: number, latest: LatestSamples = {}) {
  if (!state.synced) return;
  storeJson(MEMORY_KEY, { v: VERSION, at, records: withLatest(state.records, latest), settings: state.settings });
}

export function recall(): Remembered | undefined {
  const read = readStoredJson(MEMORY_KEY);
  const kept = read && typeof read === "object" ? (read as { v?: unknown; at?: unknown; records?: unknown; settings?: unknown }) : undefined;
  if (kept?.v !== VERSION || typeof kept.at !== "number" || !Array.isArray(kept.records) || typeof kept.settings !== "object" || !kept.settings) return undefined;
  return { at: kept.at, records: kept.records as AnyRecord[], settings: kept.settings as SharedSettings };
}

export function useMemory(state: FleetState, live: boolean, telemetry?: TelemetryStore): Remembered | undefined {
  const [memory] = useState(recall);
  const latest = useRef({ state, live, telemetry });
  const pending = useRef<ReturnType<typeof setTimeout>>(undefined);
  const schedule = useRef(() => {
    if (!latest.current.state.synced || !latest.current.live || pending.current) return;
    pending.current = setTimeout(() => {
      pending.current = undefined;
      const now = latest.current;
      if (now.live) keep(now.state, Date.now(), now.telemetry?.getSnapshot().latest);
    }, KEEP_AFTER);
  });
  useEffect(() => {
    latest.current = { state, live, telemetry };
    schedule.current();
  }, [state, live, telemetry]);
  useEffect(() => telemetry?.subscribe(() => schedule.current()), [telemetry]);
  useEffect(
    () => () => {
      clearTimeout(pending.current);
      pending.current = undefined;
    },
    [],
  );
  return memory;
}
