import type { Limits, MachineSample } from "./api";
import type { MachineView } from "./fleet";

export type Room = { kind: "pick" } | { kind: "room" } | { kind: "full"; over: string[] } | { kind: "offline" } | { kind: "unknown" };

const trimmed = (text: string) => {
  const cut = text.replace(/0+$/, "");
  return cut.endsWith(".") ? `${cut}0` : cut;
};

function apart(value: number, limit: number): [string, string] {
  for (let places = 2; places <= 17; places++) {
    const shown = [value.toFixed(places), limit.toFixed(places)];
    if (shown[0] !== shown[1]) return [trimmed(shown[0]), trimmed(shown[1])];
  }
  const equal = trimmed(value.toFixed(2));
  return [equal, equal];
}

export function overLimits(sample: MachineSample, limits: Limits): string[] {
  const over: string[] = [];
  if (sample.sessions >= limits.max_sessions) {
    over.push(`sessions ${sample.sessions} ${sample.sessions === limits.max_sessions ? "at" : "over"} limit ${limits.max_sessions}`);
  }
  if (sample.load_per_core >= limits.max_load_per_core) {
    const [value, limit] = apart(sample.load_per_core, limits.max_load_per_core);
    over.push(`load ${value} ${sample.load_per_core === limits.max_load_per_core ? "at" : "over"} limit ${limit}`);
  }
  if (sample.free_disk < limits.min_free_disk) {
    const [value, limit] = apart(sample.free_disk / 1e9, limits.min_free_disk / 1e9);
    over.push(`free disk ${value} GB under limit ${limit} GB`);
  }
  return over;
}

export function rooms(machines: MachineView[]): { pick?: string; room: Map<string, Room>; reasons: string[] } {
  const room = new Map<string, Room>();
  const reasons: string[] = [];
  let best: MachineView | undefined;
  for (const machine of machines) {
    const { sample } = machine;
    if (!sample || machine.status === "unknown") {
      room.set(machine.id, { kind: "unknown" });
      continue;
    }
    if (machine.status === "offline") {
      room.set(machine.id, { kind: "offline" });
      reasons.push(`${machine.name}: offline`);
      continue;
    }
    const over = machine.limits ? overLimits(sample, machine.limits) : [];
    if (over.length > 0) {
      room.set(machine.id, { kind: "full", over });
      reasons.push(`${machine.name}: ${over.join(", ")}`);
      continue;
    }
    room.set(machine.id, { kind: "room" });
    if (!best || roomier(machine, sample, best)) best = machine;
  }
  if (best) room.set(best.id, { kind: "pick" });
  return { pick: best?.id, room, reasons };
}

function roomier(a: MachineView, sample: MachineSample, b: MachineView): boolean {
  const other = b.sample!;
  if (sample.load_per_core !== other.load_per_core) return sample.load_per_core < other.load_per_core;
  if (sample.sessions !== other.sessions) return sample.sessions < other.sessions;
  return a.id < b.id;
}
