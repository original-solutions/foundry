import type { MachineHeld } from "./api";

const known = new WeakMap<MachineHeld, Record<string, MachineHeld>>();

export function followCliRuns(before: MachineHeld | undefined, next: MachineHeld) {
  if (!before) return;
  const running = (before.cli_updates ?? []).filter((u) => u.running);
  known.set(next, { ...known.get(before), ...Object.fromEntries(running.map((u) => [u.provider, next])) });
}

export function ranBetween(before: MachineHeld, now: MachineHeld, provider: string): boolean {
  const lastRun = known.get(now)?.[provider];
  return lastRun !== undefined && lastRun !== known.get(before)?.[provider];
}
