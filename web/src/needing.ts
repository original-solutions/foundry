import type { Step } from "./api";
import { cardKey, heldCard, waitCard } from "./cards";
import { gateMadeAgain } from "./factory";
import { needingRows, type MachineView, type Row, type WorkspaceView } from "./fleet";
import type { Glyph } from "./labels";
import { lanes } from "./lanes";

export interface Needing {
  terminal: string;
  workspace: string;
  name: string;
  glyph: Glyph;
  label: string;
  fullLabel: string;
  now?: Step;
}

export function rowDismissed(workspace: WorkspaceView, row: Row, dismissed: string[]): boolean {
  const run = workspace.factory;
  if (run?.held) return dismissed.includes(heldCard({ run: run.run, kind: run.held, held_since: run.heldSince }));
  const session = workspace.sessions.find((s) => s.id === row.session);
  if (session === undefined) return row.terminal === workspace.setup && dismissed.includes(cardKey("setup_failed", workspace.id));
  return dismissed.includes(waitCard(session));
}

export function needing(machines: MachineView[], dismissed: string[] = []): Needing[] {
  const needs = lanes(machines).find((l) => l.lane === "needs")?.cards ?? [];
  return needs.filter((card) => !gateMadeAgain(card.workspace.name)).flatMap((card) =>
    needingRows(card.workspace, card.rows.filter((row) => !rowDismissed(card.workspace, row, dismissed))).map((row) => ({ terminal: row.terminal, workspace: card.workspace.name, name: row.name, glyph: row.glyph, label: row.label, fullLabel: row.fullLabel, now: row.now })),
  );
}

export function upNext(machines: MachineView[], current?: string, dismissed: string[] = []): { next: Needing; others: number } | undefined {
  const all = needing(machines, dismissed);
  const at = all.findIndex((n) => n.terminal === current);
  const others = all.length - (at === -1 ? 0 : 1);
  if (others === 0) return undefined;
  return { next: all[(at + 1) % all.length], others };
}
