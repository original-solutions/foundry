import type { MachineHeld } from "./api";
import type { MachineView } from "./fleet";

/** Which machines hold a GitHub login: by machine id, in the order of the machines given. */
export interface Coverage {
  /** The machines whose held logins include it. */
  holding: string[];
  /** The machines that report what they hold, and it is not there. */
  missing: string[];
  /** The machines that have not reported what they hold. */
  unknown: string[];
  /** Whether no online machine holds it. */
  none: boolean;
}

/**
 * Where `login` is held, from what each machine reports (`held`, by machine id) over `machines`.
 * Null for a blank login. The match is on the login's exact case, as the daemon's placing is. A
 * machine with no record is unknown, and so is one whose record names neither a default login nor
 * the gateway keys: a build older than the one that reported them wrote it, and its list of logins
 * cannot be trusted to be whole.
 */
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
