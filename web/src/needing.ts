import type { Step } from "./api";
import { needingRows, type MachineView } from "./fleet";
import type { Glyph } from "./labels";
import { lanes, type Card, type Lane } from "./lanes";

export interface Needing {
  terminal: string;
  workspace: string;
  name: string;
  glyph: Glyph;
  label: string;
  fullLabel: string;
  now?: Step;
}

export function needing(machines: MachineView[], board: { lane: Lane; cards: Card[] }[] = lanes(machines)): Needing[] {
  const needs = board.find((l) => l.lane === "needs")?.cards ?? [];
  return needs.flatMap((card) =>
    needingRows(card.workspace, card.rows).map((row) => ({ terminal: row.terminal, workspace: card.workspace.name, name: row.name, glyph: row.glyph, label: row.label, fullLabel: row.fullLabel, now: row.now })),
  );
}

export function upNext(machines: MachineView[], current?: string): { next: Needing; others: number } | undefined {
  const all = needing(machines);
  const at = all.findIndex((n) => n.terminal === current);
  const others = all.length - (at === -1 ? 0 : 1);
  if (others === 0) return undefined;
  return { next: all[(at + 1) % all.length], others };
}
