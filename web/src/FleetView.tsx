import { useQuery } from "@tanstack/react-query";
import { createContext, useContext, useMemo, useSyncExternalStore, type ReactNode } from "react";
import { machineQuery, type Briefs } from "./api";
import { fleet, withFactory, type FleetState, type MachineView } from "./fleet";
import { useMemory, type Remembered } from "./memory";
import type { History } from "./samples";
import { useBriefs } from "./useBriefs";
import { useFleetCore, type Link, type TelemetrySnapshot, type TelemetryStore } from "./useFleet";

export interface FleetViewValue {
  sent: FleetState;
  state: FleetState;
  connected: boolean;
  samples: History;
  link: Link;
  memory: Remembered | undefined;
  remembering: boolean;
  stale: boolean;
  briefs: Briefs;
  here: string | undefined;
  machines: MachineView[];
}

export const FleetViewContext = createContext<FleetViewValue | undefined>(undefined);
const TelemetryContext = createContext<TelemetryStore | undefined>(undefined);
const EMPTY_SAMPLES: History = {};
const EMPTY_SNAPSHOT: TelemetrySnapshot = { samples: EMPTY_SAMPLES, latest: {} };
const NOOP_SUBSCRIBE = () => () => {};
const EMPTY_GET = () => EMPTY_SNAPSHOT;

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

export function FleetViewProvider({ children }: { children: ReactNode }) {
  const { state: sent, connected, link, telemetry } = useFleetCore();
  const memory = useMemory(sent, link.lostAt === undefined);
  const remembering = !sent.synced && memory !== undefined;
  const state = useMemo<FleetState>(() => (remembering ? { records: memory.records, settings: memory.settings, synced: true, held: {}, capabilities: {} } : sent), [remembering, memory, sent]);
  const briefs = useBriefs(state.records);
  const { data: here } = useQuery(machineQuery);
  const machines = useMemo(
    () => withFactory(fleet(state.records, state.settings, briefs, state.online, here, { status: state.status, acting: state.acting }), state.factory, state.settings.project_factory),
    [state.records, state.settings, briefs, state.online, here, state.status, state.acting, state.factory],
  );
  const stale = link.lostAt !== undefined || remembering;
  const value = useMemo(
    () => ({ sent, state, connected, samples: EMPTY_SAMPLES, link, memory, remembering, stale, briefs, here, machines }),
    [sent, state, connected, link, memory, remembering, stale, briefs, here, machines],
  );
  return (
    <FleetViewContext.Provider value={value}>
      <TelemetryContext.Provider value={telemetry}>{children}</TelemetryContext.Provider>
    </FleetViewContext.Provider>
  );
}
