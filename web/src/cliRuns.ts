import type { MachineHeld } from "./api";

interface Runs {
  first: MachineHeld;
  runs: Record<string, MachineHeld>;
}

const known = new WeakMap<MachineHeld, Runs>();

const runsOf = (record: MachineHeld): Runs => known.get(record) ?? { first: record, runs: {} };

export function followCliRuns(before: MachineHeld | undefined, next: MachineHeld) {
  if (!before) return;
  const { first, runs } = runsOf(before);
  const running = (before.cli_updates ?? []).filter((u) => u.running);
  known.set(next, { first, runs: { ...runs, ...Object.fromEntries(running.map((u) => [u.provider, next])) } });
}

export function mayHaveRunBetween(before: MachineHeld, now: MachineHeld, provider: string): boolean {
  const lastRun = (record: MachineHeld) => runsOf(record).runs[provider] ?? runsOf(record).first;
  return lastRun(before) !== lastRun(now);
}
