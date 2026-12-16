import type { Capabilities, MachineHeld } from "./api";
import type { MachineView } from "./fleet";
import type { Integration } from "./integrations";

export interface Access {
  shared: { editable: true };
  kept: { editable: boolean; reason?: "offline" | "older" };
}

export function machineAccess(machine: MachineView, capabilities: Record<string, Capabilities>, here: string | undefined): Access {
  const shared = { editable: true } as const;
  if (machine.id === here) return { shared, kept: { editable: true } };
  const taken = capabilities[machine.id];
  if (taken === undefined) return { shared, kept: { editable: false, reason: "offline" } };
  if (!taken.machine_settings) return { shared, kept: { editable: false, reason: "older" } };
  return { shared, kept: { editable: true } };
}

export function takesStartChoices(machine: { id: string }, capabilities: Record<string, Capabilities>, here: string | undefined): boolean {
  return machine.id === here || capabilities[machine.id]?.start_choices === true;
}

export function hostTokenAccess(machine: MachineView, capabilities: Record<string, Capabilities>, here: string | undefined, integration: Integration, held: MachineHeld | undefined): Access["kept"] {
  const kept = machineAccess(machine, capabilities, here).kept;
  if (!kept.editable || machine.id === here) return kept;
  const taken = capabilities[machine.id];
  if (taken !== undefined && !taken[integration.capability]) return { editable: false, reason: "older" };
  const flag = held ? integration.held(held) : undefined;
  if (flag === undefined || flag === null) return { editable: false, reason: "older" };
  return kept;
}
