import type { MachineHeld } from "./api";
import type { MachineView } from "./fleet";
import type { Integration } from "./integrations";

export const MACHINE_SETTINGS_SINCE = 7;

export interface Access {
  shared: { editable: true };
  kept: { editable: boolean; reason?: "offline" | "older" };
}

export function machineAccess(machine: MachineView, protocols: Record<string, number>, here: string | undefined): Access {
  const shared = { editable: true } as const;
  if (machine.id === here) return { shared, kept: { editable: true } };
  const protocol = protocols[machine.id];
  if (protocol === undefined) return { shared, kept: { editable: false, reason: "offline" } };
  if (protocol < MACHINE_SETTINGS_SINCE) return { shared, kept: { editable: false, reason: "older" } };
  return { shared, kept: { editable: true } };
}

export function hostTokenAccess(machine: MachineView, protocols: Record<string, number>, here: string | undefined, integration: Integration, held: MachineHeld | undefined): Access["kept"] {
  const kept = machineAccess(machine, protocols, here).kept;
  if (!kept.editable || machine.id === here) return kept;
  const protocol = protocols[machine.id];
  if (protocol !== undefined && protocol < integration.since) return { editable: false, reason: "older" };
  const flag = held ? integration.held(held) : undefined;
  if (flag === undefined || flag === null) return { editable: false, reason: "older" };
  return kept;
}
