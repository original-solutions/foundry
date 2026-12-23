import type { Contact } from "../contact";
import type { MachineView } from "../fleet";
import type { FlowBoard, FlowCard } from "./place";

export interface Reach {
  machine: string;
  offline: boolean;
  since?: number;
}

export type ReachOf = (card: FlowCard) => Reach | undefined;

function worksOn(card: FlowCard): string | undefined {
  if (card.column === "merge" || card.kind === "ready" || card.kind === "alert") return undefined;
  if (card.run === undefined || card.run.held !== undefined) return card.workspaces[0]?.machine?.id;
  const { host, machine, gate_machine } = card.run.item;
  if (host !== undefined) return undefined;
  return card.column === "gate" ? (gate_machine ?? machine) : machine;
}

export function reachIn(machines: MachineView[], contact: Contact): ReachOf {
  const known = new Map(machines.map((m) => [m.id, m]));
  return (card) => {
    const id = worksOn(card);
    const machine = id === undefined ? undefined : known.get(id);
    if (machine === undefined) return undefined;
    const since = contact.since[machine.id];
    if (machine.status === "offline") return { machine: machine.name, offline: true, ...(since !== undefined && { since }) };
    return contact.awaited.machines.includes(machine.id) ? { machine: machine.name, offline: false } : undefined;
  };
}

export function strandedOn(machine: string, board: FlowBoard, reachOf: ReachOf): FlowCard[] {
  return [...board.columns.building, ...board.columns.gate].filter((card) => worksOn(card) === machine && reachOf(card)?.offline === true);
}
