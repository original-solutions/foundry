import type { Changes } from "./api";
import { stepStage } from "./factory";
import { byUrgency, needsYouIn, rows, tendedByFactory, type FactoryRun, type MachineView, type Row, type WorkspaceView } from "./fleet";
import { addsSteps, needsYou, urgency, type Glyph } from "./labels";

export type Lane = "needs" | "triage" | "building" | "gate" | "review" | "working" | "quiet";

export const laneOrder: Lane[] = ["needs", "working", "triage", "building", "gate", "review", "quiet"];

function stepLane(run: FactoryRun | undefined): Lane | undefined {
  return run && tendedByFactory(run) ? stepStage(run) : undefined;
}

export interface Card {
  workspace: WorkspaceView;
  machine: MachineView;
  rows: Row[];
  lead?: Row;
}


export const laneOf = (glyph: Glyph | undefined, run: FactoryRun | undefined): Lane => {
  if (glyph !== undefined && needsYouIn(glyph, run)) return "needs";
  const step = stepLane(run);
  if (step) return step;
  if (glyph === undefined) return "quiet";
  return needsYou.includes(glyph) || addsSteps.includes(glyph) ? "working" : "quiet";
};

const rank = (card: Card) => (card.lead ? urgency.indexOf(card.lead.glyph) : urgency.length);

export function cards(machines: MachineView[]): Card[] {
  return machines.flatMap((machine) =>
    machine.workspaces.map((workspace) => {
      const sorted = byUrgency(rows(workspace));
      return { workspace, machine, rows: sorted, lead: sorted[0] };
    }),
  );
}

export function lanes(machines: MachineView[], all: Card[] = cards(machines)): BoardLane[] {
  const placed = all
    .filter((card) => !card.workspace.factory?.held || card.rows.some((r) => needsYouIn(r.glyph, card.workspace.factory)))
    .map((card) => ({ card, lane: laneOf(card.lead?.glyph, card.workspace.factory) }));
  return laneOrder
    .map((lane) => ({
      lane,
      cards: placed.filter((c) => c.lane === lane).map((c) => c.card).sort((a, b) => rank(a) - rank(b)),
    }))
    .filter((l) => laneSize(l) > 0);
}

export const laneSize = (lane: { cards: Card[] }): number => lane.cards.length;

export interface BoardLane {
  lane: Lane;
  cards: Card[];
}

export function topFiles(changes: Changes, count: number): { names: string[]; more: number } {
  const size = (f: Changes["files"][number]) => (f.added ?? 0) + (f.removed ?? 0);
  const names = [...changes.files]
    .sort((a, b) => size(b) - size(a))
    .slice(0, count)
    .map((f) => f.path);
  return { names, more: changes.files.length - names.length };
}
