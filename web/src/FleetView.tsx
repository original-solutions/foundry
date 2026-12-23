import { useQuery } from "@tanstack/react-query";
import { createContext, useContext, useEffect, useMemo, useState, useSyncExternalStore, type ReactNode } from "react";
import { machineQuery, type AnyRecord, type Briefs } from "./api";
import { fleet, settledSessions, settledUntil, withFactory, type FleetState, type MachineView } from "./fleet";
import { type Contact, useContact } from "./contact";
import { useMemory, type Remembered } from "./memory";
import { useBriefs } from "./useBriefs";
import { useFleet, type Link, type TelemetrySnapshot, type TelemetryStore } from "./useFleet";

export interface FleetViewValue {
  sent: FleetState;
  state: FleetState;
  connected: boolean;
  link: Link;
  memory: Remembered | undefined;
  remembering: boolean;
  stale: boolean;
  briefs: Briefs;
  here: string | undefined;
  machines: MachineView[];
  now: number;
  contact?: Contact;
}

export const FleetViewContext = createContext<FleetViewValue | undefined>(undefined);
export const TelemetryContext = createContext<TelemetryStore | undefined>(undefined);
const EMPTY_SNAPSHOT: TelemetrySnapshot = { samples: {}, latest: {} };
const NOOP_SUBSCRIBE = () => () => {};
const EMPTY_GET = () => EMPTY_SNAPSHOT;
const LONGEST_WAIT = 2 ** 31 - 1;

export function useSettledNow(records: AnyRecord[]): number {
  const [now, setNow] = useState(() => Date.now());
  const next = Math.min(...settledSessions(records, now).flatMap((s) => settledUntil(s) ?? []));
  useEffect(() => {
    if (!Number.isFinite(next)) return;
    const timer = setTimeout(() => setNow(Date.now()), Math.min(Math.max(0, next - Date.now()), LONGEST_WAIT));
    return () => clearTimeout(timer);
  }, [next, now]);
  return now;
}

export function useFleetView(): FleetViewValue {
  const value = useContext(FleetViewContext);
  if (!value) throw new Error("useFleetView needs a FleetViewProvider");
  return value;
}

export function useTelemetry(): TelemetrySnapshot | undefined {
  const store = useContext(TelemetryContext);
  const snap = useSyncExternalStore(store ? store.subscribe : NOOP_SUBSCRIBE, store ? store.getSnapshot : EMPTY_GET);
  return store ? snap : undefined;
}

export interface Heard {
  machines: string[];
  late: boolean;
}

const UNHEARD: Heard = { machines: [], late: false };

export function useHeardSince(moment: number | undefined, wait: number): Heard {
  const store = useContext(TelemetryContext);
  const [heard, setHeard] = useState<Heard & { since?: number }>(UNHEARD);
  useEffect(() => {
    if (moment === undefined || !store) return;
    const before = store.getSnapshot().latest;
    let waited = false;
    const timer = setTimeout(() => {
      waited = true;
    }, wait);
    const stop = store.subscribe(() => {
      const { latest } = store.getSnapshot();
      const machines = Object.keys(latest).filter((id) => latest[id].version > (before[id]?.version ?? 0));
      const late = waited;
      setHeard((was) => (was.since === moment && was.late === late && was.machines.length === machines.length ? was : { since: moment, machines, late }));
    });
    return () => {
      clearTimeout(timer);
      stop();
    };
  }, [store, moment, wait]);
  return moment !== undefined && heard.since === moment ? heard : UNHEARD;
}

export function FleetViewProvider({ children }: { children: ReactNode }) {
  const { state: sent, sentAt, connected, link, telemetry } = useFleet();
  const { state: bridged, contact } = useContact(sent, link, sentAt);
  const memory = useMemory(sent, link.lostAt === undefined, telemetry);
  const remembering = !sent.synced && memory !== undefined;
  const state = useMemo<FleetState>(() => (remembering ? { records: memory.records, settings: memory.settings, synced: true, held: {}, capabilities: {} } : bridged), [remembering, memory, bridged]);
  const briefs = useBriefs(state.records);
  const { data: here } = useQuery(machineQuery);
  const now = useSettledNow(state.records);
  const machines = useMemo(
    () => withFactory(fleet(state.records, state.settings, briefs, state.online, here, { status: state.status, acting: state.acting, now }), state.factory, state.settings.project_factory),
    [state.records, state.settings, briefs, state.online, here, state.status, state.acting, now, state.factory],
  );
  const stale = link.lostAt !== undefined || remembering;
  const value = useMemo(
    () => ({ sent, state, connected, link, memory, remembering, stale, briefs, here, machines, now, contact }),
    [sent, state, connected, link, memory, remembering, stale, briefs, here, machines, now, contact],
  );
  return (
    <FleetViewContext.Provider value={value}>
      <TelemetryContext.Provider value={telemetry}>{children}</TelemetryContext.Provider>
    </FleetViewContext.Provider>
  );
}
