import type { Capabilities, MachineHeld } from "./api";
import type { MachineView } from "./fleet";
import type { Integration } from "./integrations";

/** What the page may change on one machine: the shared settings always, what the machine keeps only while it can take it. */
export interface Access {
  shared: { editable: true };
  kept: { editable: boolean; reason?: "offline" | "older" };
}

/**
 * What can be changed on `machine` from the page `here` serves. The serving machine is always
 * editable; another machine with no capabilities entry is offline, and one whose link does not
 * take machine settings is older.
 */
export function machineAccess(machine: MachineView, capabilities: Record<string, Capabilities>, here: string | undefined): Access {
  const shared = { editable: true } as const;
  if (machine.id === here) return { shared, kept: { editable: true } };
  const taken = capabilities[machine.id];
  if (taken === undefined) return { shared, kept: { editable: false, reason: "offline" } };
  if (!taken.machine_settings) return { shared, kept: { editable: false, reason: "older" } };
  return { shared, kept: { editable: true } };
}

/**
 * What can be changed of a host's token on `machine` from the page `here` serves: the section's
 * access, and also locked as older where the machine's link lacks the host's `capability`, or
 * where its held record does not report the host's token flag (a peer with the capability but not the host's name, which refuses the token). The rest of the section follows
 * `machineAccess`. The serving machine is always editable.
 */
export function hostTokenAccess(machine: MachineView, capabilities: Record<string, Capabilities>, here: string | undefined, integration: Integration, held: MachineHeld | undefined): Access["kept"] {
  const kept = machineAccess(machine, capabilities, here).kept;
  if (!kept.editable || machine.id === here) return kept;
  const taken = capabilities[machine.id];
  if (taken !== undefined && !taken[integration.capability]) return { editable: false, reason: "older" };
  const flag = held ? integration.held(held) : undefined;
  if (flag === undefined || flag === null) return { editable: false, reason: "older" };
  return kept;
}
