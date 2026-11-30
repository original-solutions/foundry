import type { MachineHeld } from "./api";
import type { MachineView } from "./fleet";
import type { Integration } from "./integrations";

/** The protocol version from which a machine takes secrets and a default login from a peer (the daemon's `MACHINE_SETTINGS_SINCE`). */
export const MACHINE_SETTINGS_SINCE = 7;

/** What the page may change on one machine: the shared settings always, what the machine keeps only while it can take it. */
export interface Access {
  shared: { editable: true };
  kept: { editable: boolean; reason?: "offline" | "older" };
}

/**
 * What can be changed on `machine` from the page `here` serves. The serving machine is always
 * editable; another machine with no protocol entry is offline, and one below
 * `MACHINE_SETTINGS_SINCE` is older.
 */
export function machineAccess(machine: MachineView, protocols: Record<string, number>, here: string | undefined): Access {
  const shared = { editable: true } as const;
  if (machine.id === here) return { shared, kept: { editable: true } };
  const protocol = protocols[machine.id];
  if (protocol === undefined) return { shared, kept: { editable: false, reason: "offline" } };
  if (protocol < MACHINE_SETTINGS_SINCE) return { shared, kept: { editable: false, reason: "older" } };
  return { shared, kept: { editable: true } };
}

/**
 * What can be changed of a host's token on `machine` from the page `here` serves: the section's
 * access, and also locked as older where the machine's link speaks a protocol below the host's
 * `since`, or where its held record does not report the host's token flag (a peer that speaks the
 * protocol but not the host's name, which refuses the token). The rest of the section follows
 * `machineAccess`. The serving machine is always editable.
 */
export function hostTokenAccess(machine: MachineView, protocols: Record<string, number>, here: string | undefined, integration: Integration, held: MachineHeld | undefined): Access["kept"] {
  const kept = machineAccess(machine, protocols, here).kept;
  if (!kept.editable || machine.id === here) return kept;
  const protocol = protocols[machine.id];
  if (protocol !== undefined && protocol < integration.since) return { editable: false, reason: "older" };
  const flag = held ? integration.held(held) : undefined;
  if (flag === undefined || flag === null) return { editable: false, reason: "older" };
  return kept;
}
