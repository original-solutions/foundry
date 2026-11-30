import type { Changes, FactoryStatus } from "./api";
import { issueUrl, parseRun, prNumber } from "./factory";
import { byUrgency, needsYouIn, rows, tendedByFactory, type FactoryRun, type MachineView, type Row, type WorkspaceView } from "./fleet";
import { addsSteps, needsYou, urgency, type Glyph } from "./labels";

/**
 * Where a workspace sits on the board: it needs a person; a live factory run's, by its run's step
 * (triage, building, at its gate, ready for review); or by hand, busy or with nothing happening.
 */
export type Lane = "needs" | "triage" | "building" | "gate" | "review" | "working" | "quiet";

/** The lanes in the board's order: what needs you, then a factory run's steps as it moves, then the work by hand. */
export const laneOrder: Lane[] = ["needs", "triage", "building", "gate", "review", "working", "quiet"];

/** The lane of a live run's step; none for a held-up run or a step it does not know. */
function stepLane(run: FactoryRun | undefined): Lane | undefined {
  if (!run || !tendedByFactory(run)) return undefined;
  switch (run.step) {
    case "claimed":
    case "triage":
      return "triage";
    case "building":
      return run.gating ? "gate" : "building";
    case "pr-open":
      return "review";
    default:
      return undefined;
  }
}

export interface Card {
  workspace: WorkspaceView;
  machine: MachineView;
  /** Its terminals, most urgent first. */
  rows: Row[];
  /** The terminal a click on the card's title peeks at, or opens with a modifier: its most urgent one. */
  lead?: Row;
}


/**
 * A card's lane by its most urgent terminal, in factory run `run` if it is one's. A terminal that
 * needs you (`needsYouIn`) puts it under needs you, a held-up run's included: only the run's own
 * terminals move its card there. Otherwise a live run's card goes by its run's step (`stepLane`):
 * triage, building, gate or review, whatever its terminals do. Any other card works with the busy
 * ones, or is quiet.
 */
const laneOf = (glyph: Glyph | undefined, run: FactoryRun | undefined): Lane => {
  if (glyph !== undefined && needsYouIn(glyph, run)) return "needs";
  const step = stepLane(run);
  if (step) return step;
  if (glyph === undefined) return "quiet";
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
 * The fleet's workspaces as cards in lanes, in `laneOrder`: the ones that need a person, a live
 * factory run's by its run's step, then the ones working and the quiet rest. A factory run's
 * workspace (`withFactory`) goes by its run, which decides whether it needs you (`laneOf`). A held-up run's workspace none of whose
 * terminals needs you is left out: that run is on the Factory view (`cards` has it). Within a lane
 * the most urgent comes first; ties keep the sidebar's order. The runs ready for review whose
 * build has left the board (`prs`, from `openPrs`) join the review lane as its `runs`, after its
 * cards; every other lane has none. Empty lanes are left out. A caller that already holds
 * `cards(machines)` passes it as `all`, so the rows are sorted once.
 */
export function lanes(machines: MachineView[], all: Card[] = cards(machines), prs: OpenPr[] = []): BoardLane[] {
  const placed = all
    .filter((card) => !card.workspace.factory?.held || card.rows.some((r) => needsYouIn(r.glyph, card.workspace.factory)))
    .map((card) => ({ card, lane: laneOf(card.lead?.glyph, card.workspace.factory) }));
  return laneOrder
    .map((lane) => ({ lane, cards: placed.filter((c) => c.lane === lane).map((c) => c.card).sort((a, b) => rank(a) - rank(b)), runs: lane === "review" ? prs : [] }))
    .filter((l) => l.cards.length + l.runs.length > 0);
}

/** A lane of the board: its workspaces' cards, and the runs drawn from their status (`OpenPr`), which only the review lane has. */
export interface BoardLane {
  lane: Lane;
  cards: Card[];
  runs: OpenPr[];
}

/**
 * The board's lanes in one line, for a glance from a phone: how many need you (said plainly when
 * none do), then how many workspaces work, how many factory runs are ready for review, and how many
 * rest. A lane with nothing in it is left out. How many need you is `needs`, the terminals that do
 * (`needing().length`): the number the Needs you section and the phone bar's badge say. A lane
 * counts its cards and its runs (`lanes`).
 */
export function glance(board: { lane: Lane; cards: Card[]; runs?: OpenPr[] }[], needs: number): string {
  const count = (lane: Lane) => {
    const found = board.find((l) => l.lane === lane);
    return (found?.cards.length ?? 0) + (found?.runs?.length ?? 0);
  };
  // A factory run on its way, from triage to its gate, works too.
  const busy = count("triage") + count("building") + count("gate") + count("working");
  const review = count("review");
  return [
    needs === 0 ? "Nothing needs you" : `${needs} ${needs === 1 ? "needs" : "need"} you`,
    ...(busy ? [`${busy} working`] : []),
    ...(review ? [`${review} ready for review`] : []),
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

/** A factory run whose pull request is open, with no workspace left on the board: the daemon archived its build. */
export interface OpenPr {
  run: string;
  issue: number;
  url: string;
  /** Its pull request, when its status names it (absent from an older daemon). */
  pr?: { number: number; url: string };
  title: string;
  /** Its project's name. */
  project: string;
  /** The machine it built on, by id. */
  machine: string;
  minutes: number;
}

/**
 * The runs in `statuses` whose pull request is open (`pr-open`) and none of whose workspaces is
 * among `all`, the board's cards: once its gate passes the daemon archives the build, so the run
 * would leave the board while its pull request waits for review. A run with a workspace still on
 * the board, one its status lists or a gate workspace that carries its mark, shows as that
 * workspace's card instead. In each project's order.
 */
export function openPrs(statuses: Record<string, FactoryStatus> | undefined, all: Card[], projects: { id: string; name: string }[]): OpenPr[] {
  const shown = new Set(all.map((c) => `${c.workspace.projectId}/${c.workspace.id}`));
  // A gate workspace left behind carries its run's mark by its name, though the status does not list it.
  const marked = new Set(all.flatMap((c) => (c.workspace.factory ? [c.workspace.factory.run] : [])));
  return Object.values(statuses ?? {}).flatMap((status) =>
    status.runs.flatMap((r) => {
      const parts = parseRun(r.run);
      if (r.step !== "pr-open" || !parts || marked.has(r.run) || r.workspaces.some((w) => shown.has(`${status.project}/${w}`))) return [];
      const project = projects.find((p) => p.id === status.project)?.name ?? status.project;
      const number = prNumber(r.pr_url);
      const pr = r.pr_url && number !== undefined ? { pr: { number, url: r.pr_url } } : {};
      return [{ run: r.run, issue: parts.issue, url: issueUrl(parts), ...pr, title: r.title, project, machine: r.machine, minutes: r.minutes_used }];
    }),
  );
}
