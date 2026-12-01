import type { MachineHeld } from "./api";
import type { MachineView } from "./fleet";

export interface Coverage {
  holding: string[];
  missing: string[];
  unknown: string[];
  none: boolean;
}

export function coverage(login: string, held: Record<string, MachineHeld>, machines: MachineView[]): Coverage | null {
  if (login.trim() === "") return null;
  const found: Coverage = { holding: [], missing: [], unknown: [], none: true };
  for (const machine of machines) {
    const record = held[machine.id];
    if (!record) found.unknown.push(machine.id);
    else if (record.logins.includes(login)) {
      found.holding.push(machine.id);
      if (machine.status === "online") found.none = false;
    } else if ((record.default ?? null) === null && (record.gateway ?? null) === null) found.unknown.push(machine.id);
    else found.missing.push(machine.id);
  }
  return found;
}
