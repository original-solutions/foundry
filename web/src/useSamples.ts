import type { AnyRecord, MachineSample } from "./api";
import { liveMachines, type MachineView } from "./fleet";
import { useTelemetry } from "./FleetView";

export function useSamples(machines: MachineView[], records: AnyRecord[]): (machine: string) => MachineSample | undefined {
  const telemetry = useTelemetry();
  const live = new Map(liveMachines(machines, records, telemetry?.latest).map((m) => [m.id, m.sample ?? undefined]));
  return (machine) => live.get(machine);
}
