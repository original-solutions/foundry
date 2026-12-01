import { useEffect, useRef, useState } from "react";
import type { AnyRecord, SharedSettings } from "./api";
import type { FleetState } from "./fleet";
import { readStoredJson, storeJson } from "./storage";

export const MEMORY_KEY = "foundry.last";
export const KEEP_AFTER = 1000;
const VERSION = 1;

export interface Remembered {
  at: number;
  records: AnyRecord[];
  settings: SharedSettings;
}

export function keep(state: FleetState, at: number) {
  if (!state.synced) return;
  storeJson(MEMORY_KEY, { v: VERSION, at, records: state.records, settings: state.settings });
}

export function recall(): Remembered | undefined {
  const read = readStoredJson(MEMORY_KEY);
  const kept = read && typeof read === "object" ? (read as { v?: unknown; at?: unknown; records?: unknown; settings?: unknown }) : undefined;
  if (kept?.v !== VERSION || typeof kept.at !== "number" || !Array.isArray(kept.records) || typeof kept.settings !== "object" || !kept.settings) return undefined;
  return { at: kept.at, records: kept.records as AnyRecord[], settings: kept.settings as SharedSettings };
}

export function useMemory(state: FleetState, live: boolean): Remembered | undefined {
  const [memory] = useState(recall);
  const latest = useRef({ state, live });
  const pending = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => {
    latest.current = { state, live };
    if (!state.synced || !live || pending.current) return;
    pending.current = setTimeout(() => {
      pending.current = undefined;
      if (latest.current.live) keep(latest.current.state, Date.now());
    }, KEEP_AFTER);
  }, [state, live]);
  useEffect(
    () => () => {
      clearTimeout(pending.current);
      pending.current = undefined;
    },
    [],
  );
  return memory;
}
