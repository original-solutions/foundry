import type { Step } from "./api";
import { needingRows, type MachineView } from "./fleet";
import type { Glyph } from "./labels";
import { lanes, type Card, type Lane } from "./lanes";

/** A terminal that needs a person: where it is, what it is called, and what it asks. */
export interface Needing {
  terminal: string;
  /** Its workspace's name. */
  workspace: string;
  name: string;
  glyph: Glyph;
  label: string;
  /** The label uncut: all of a factory run's reason where `label` cuts it, else `label`. */
  fullLabel: string;
  /** What its session asks, when it asks something. */
  now?: Step;
}

/**
 * Every terminal in the fleet that needs a person (waiting, stuck or failed, and no live factory
 * run's: `needingRows`), in the order the board shows them: workspace by workspace down its
 * needs-you lane, most urgent first. A held-up run with no such terminal has none. A caller that
 * already holds `lanes(machines)` passes it as `board`.
 */
export function needing(machines: MachineView[], board: { lane: Lane; cards: Card[] }[] = lanes(machines)): Needing[] {
  const needs = board.find((l) => l.lane === "needs")?.cards ?? [];
  return needs.flatMap((card) =>
    needingRows(card.workspace, card.rows).map((row) => ({ terminal: row.terminal, workspace: card.workspace.name, name: row.name, glyph: row.glyph, label: row.label, fullLabel: row.fullLabel, now: row.now })),
  );
}

/**
 * The terminal to go to next from `current` (the open terminal, or none on the board): the one
 * after it among those that need you, round again to the first after the last, or the first when
 * `current` needs nothing. `others` counts those that need you besides `current`. Nothing when no
 * other terminal needs you.
 */
export function upNext(machines: MachineView[], current?: string): { next: Needing; others: number } | undefined {
  const all = needing(machines);
  const at = all.findIndex((n) => n.terminal === current);
  const others = all.length - (at === -1 ? 0 : 1);
  if (others === 0) return undefined;
  return { next: all[(at + 1) % all.length], others };
}
