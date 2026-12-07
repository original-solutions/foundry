import type { Changes, FactoryStatus, RunHost } from "./api";
import { inReview, issueUrl, prNumber, runParts } from "./factory";
import { byUrgency, needsYouIn, rows, tendedByFactory, type FactoryRun, type MachineView, type Row, type WorkspaceView } from "./fleet";
import { addsSteps, needsYou, urgency, type Glyph } from "./labels";

export type Lane = "needs" | "triage" | "building" | "gate" | "review" | "working" | "quiet";

export const laneOrder: Lane[] = ["needs", "working", "triage", "building", "gate", "review", "quiet"];

function stepLane(run: FactoryRun | undefined): Lane | undefined {
  if (!run || !tendedByFactory(run)) return undefined;
  if (inReview(run)) return "review";
  switch (run.step) {
    case "claimed":
    case "triage":
      return "triage";
    case "building":
      return run.gating ? "gate" : "building";
    default:
      return undefined;
  }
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

export function lanes(machines: MachineView[], all: Card[] = cards(machines), prs: OpenPr[] = [], hosts: HostRunItem[] = []): BoardLane[] {
  const placed = all
    .filter((card) => !card.workspace.factory?.held || card.rows.some((r) => needsYouIn(r.glyph, card.workspace.factory)))
    .map((card) => ({ card, lane: laneOf(card.lead?.glyph, card.workspace.factory) }));
  return laneOrder
    .map((lane) => ({
      lane,
      cards: placed.filter((c) => c.lane === lane).map((c) => c.card).sort((a, b) => rank(a) - rank(b)),
      runs: lane === "review" ? prs : [],
      hosts: hosts.filter((h) => h.lane === lane),
    }))
    .filter((l) => laneSize(l) > 0);
}

export const emptyLane = <L extends Lane>(lane: L) => ({ lane, cards: [] as Card[], runs: [] as OpenPr[], hosts: [] as HostRunItem[] });

export const laneSize = (lane: { cards: Card[]; runs?: OpenPr[]; hosts?: HostRunItem[] }): number => lane.cards.length + (lane.runs?.length ?? 0) + (lane.hosts?.length ?? 0);

export interface BoardLane {
  lane: Lane;
  cards: Card[];
  runs: OpenPr[];
  hosts: HostRunItem[];
}

export function glance(board: { lane: Lane; cards: Card[]; runs?: OpenPr[]; hosts?: HostRunItem[] }[], needs: number, relays: { lane: Lane }[] = []): string {
  const count = (lane: Lane) => {
    const found = board.find((l) => l.lane === lane);
    return (found ? laneSize(found) : 0) + relays.filter((r) => r.lane === lane).length;
  };
  const busy = count("triage") + count("building") + count("gate") + count("working");
  const review = count("review");
  return [
    needs === 0 ? "Nothing needs you" : `${needs} ${needs === 1 ? "needs" : "need"} you`,
    ...(busy ? [`${busy} working`] : []),
    ...(review ? [`${review} waiting for merge`] : []),
    ...(count("quiet") ? [`${count("quiet")} quiet`] : []),
  ].join(" · ");
}

export function topFiles(changes: Changes, count: number): { names: string[]; more: number } {
  const size = (f: Changes["files"][number]) => (f.added ?? 0) + (f.removed ?? 0);
  const names = [...changes.files]
    .sort((a, b) => size(b) - size(a))
    .slice(0, count)
    .map((f) => f.path);
  return { names, more: changes.files.length - names.length };
}

export interface OpenPr {
  run: string;
  issue: number;
  url: string;
  pr?: { number: number; url: string };
  title: string;
  project: string;
  machine: string;
  minutes: number;
}

function onBoard(all: Card[]) {
  const shown = new Set(all.map((c) => `${c.workspace.projectId}/${c.workspace.id}`));
  const marked = new Set(all.flatMap((c) => (c.workspace.factory ? [c.workspace.factory.run] : [])));
  return (project: string, run: { run: string; workspaces: string[] }) => marked.has(run.run) || run.workspaces.some((w) => shown.has(`${project}/${w}`));
}

type Projects = { id: string; name: string }[];

function standing(status: FactoryStatus, r: FactoryStatus["runs"][number], projects: Projects) {
  const parts = runParts(r);
  const number = prNumber(r.pr_url);
  return {
    issue: parts && { issue: parts.issue, url: issueUrl(parts) },
    pr: r.pr_url && number !== undefined ? { number, url: r.pr_url } : undefined,
    seen: { title: r.title, project: projects.find((p) => p.id === status.project)?.name ?? status.project, machine: r.machine, minutes: r.minutes_used },
  };
}

export function openPrs(statuses: Record<string, FactoryStatus> | undefined, all: Card[], projects: Projects): OpenPr[] {
  const carried = onBoard(all);
  return Object.values(statuses ?? {}).flatMap((status) =>
    status.runs.flatMap((r) => {
      const { issue, pr, seen } = standing(status, r, projects);
      if (!inReview(r) || !issue || r.host || carried(status.project, r)) return [];
      return [{ run: r.run, ...issue, ...(pr && { pr }), ...seen }];
    }),
  );
}

export interface HostRunItem {
  run: string;
  lane: Lane;
  mark: FactoryRun;
  title: string;
  project: string;
  machine: string;
  minutes: number;
  host: RunHost;
}

export function hostRuns(statuses: Record<string, FactoryStatus> | undefined, all: Card[], projects: Projects): HostRunItem[] {
  const carried = onBoard(all);
  return Object.values(statuses ?? {}).flatMap((status) =>
    status.runs.flatMap((r) => {
      if (!r.host || carried(status.project, r)) return [];
      const { issue, pr, seen } = standing(status, r, projects);
      const mark: FactoryRun = {
        run: r.run,
        ...issue,
        step: r.step,
        ...(r.gate_retries_used > 0 && { gateTries: r.gate_retries_used }),
        ...(r.gating && { gating: true }),
        ...(pr && { prUrl: pr.url }),
      };
      return [{ run: r.run, lane: stepLane(mark) ?? "working", mark, ...seen, host: r.host }];
    }),
  );
}
