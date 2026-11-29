import type { Changes } from "./api";
import { byUrgency, needsYouIn, rows, type FactoryRun, type MachineView, type Row, type WorkspaceView } from "./fleet";
import { addsSteps, needsYou, urgency, type Glyph } from "./labels";

/** Where a workspace sits on the board: it needs a person, it is busy, or nothing is happening. */
export type Lane = "needs" | "working" | "quiet";

export interface Card {
  workspace: WorkspaceView;
  machine: MachineView;
  /** Its terminals, most urgent first. */
  rows: Row[];
  /** The terminal a click on the card opens: its most urgent one. */
  lead?: Row;
}


/**
 * A card's lane by its most urgent terminal, in factory run `run` if it is one's. A terminal that
 * needs you (`needsYouIn`) puts it under needs you, a held-up run's included: only the run's own
 * terminals move its card there. One a live run tends instead works, with the busy ones. The rest
 * are quiet.
 */
const laneOf = (glyph: Glyph | undefined, run: FactoryRun | undefined): Lane => {
  if (glyph === undefined) return "quiet";
  if (needsYouIn(glyph, run)) return "needs";
  return needsYou.includes(glyph) || addsSteps.includes(glyph) ? "working" : "quiet";
};

const rank = (card: Card) => (card.lead ? urgency.indexOf(card.lead.glyph) : urgency.length);

/** Every workspace in the fleet as one card, in the sidebar's order, whatever lane it is in. */
export function cards(machines: MachineView[]): Card[] {
  return machines.flatMap((machine) =>
    machine.workspaces.map((workspace) => {
      const sorted = byUrgency(rows(workspace));
      return { workspace, machine, rows: sorted, lead: sorted[0] };
    }),
  );
}

/**
 * The fleet's workspaces as cards in lanes by their most urgent terminal: the ones that need a
 * person, the ones working, and the quiet rest. A factory run's workspace (`withFactory`) goes by
 * its run, which decides whether it needs you (`laneOf`). A held-up run's workspace none of whose
 * terminals needs you is left out: that run is on the Factory view (`cards` has it). Within a lane
 * the most urgent comes first; ties keep the sidebar's order. Empty lanes are left out. A caller
 * that already holds `cards(machines)` passes it as `all`, so the rows are sorted once.
 */
export function lanes(machines: MachineView[], all: Card[] = cards(machines)): { lane: Lane; cards: Card[] }[] {
  const placed = all
    .filter((card) => !card.workspace.factory?.held || card.rows.some((r) => needsYouIn(r.glyph, card.workspace.factory)))
    .map((card) => ({ card, lane: laneOf(card.lead?.glyph, card.workspace.factory) }));
  return (["needs", "working", "quiet"] as const)
    .map((lane) => ({ lane, cards: placed.filter((c) => c.lane === lane).map((c) => c.card).sort((a, b) => rank(a) - rank(b)) }))
    .filter((l) => l.cards.length > 0);
}

/**
 * The board's lanes in one line, for a glance from a phone: how many need you (said plainly when
 * none do), then how many workspaces work and rest. A lane with nothing in it is left out. How many
 * need you is `needs`, the terminals that do (`needing().length`): the number the Needs you
 * section and the phone bar's badge say.
 */
export function glance(board: { lane: Lane; cards: Card[] }[], needs: number): string {
  const count = (lane: Lane) => board.find((l) => l.lane === lane)?.cards.length ?? 0;
  return [
    needs === 0 ? "Nothing needs you" : `${needs} ${needs === 1 ? "needs" : "need"} you`,
    ...(count("working") ? [`${count("working")} working`] : []),
    ...(count("quiet") ? [`${count("quiet")} quiet`] : []),
  ].join(" · ");
}

/** The `count` files with the most lines changed, and how many others there are. */
export function topFiles(changes: Changes, count: number): { names: string[]; more: number } {
  const size = (f: Changes["files"][number]) => (f.added ?? 0) + (f.removed ?? 0);
  const names = [...changes.files]
    .sort((a, b) => size(b) - size(a))
    .slice(0, count)
    .map((f) => f.path);
  return { names, more: changes.files.length - names.length };
}
