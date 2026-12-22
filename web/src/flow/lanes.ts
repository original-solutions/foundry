import type { FactoryStatus, LiveRun } from "../api";
import { runParts } from "../factory";
import { COLUMNS, type FlowBoard, type FlowCard } from "./place";

export interface Lane {
  run: string;
  project: string;
  machine: string;
  vims: boolean;
  title: string;
  issue?: number;
  item: LiveRun;
  card?: FlowCard;
  used: number;
  usual?: number;
  past?: number;
  left?: number;
  share?: number;
  mark?: number;
}

type Statuses = Record<string, FactoryStatus> | undefined;

export function pastUsual(used: number, usual: number | undefined): number | undefined {
  return usual === undefined || usual <= 0 || used <= usual ? undefined : used - usual;
}

function laneOf(project: string, item: LiveRun, typical: number | undefined, card: FlowCard | undefined): Lane {
  const used = item.minutes_used;
  const usual = typical !== undefined && typical > 0 ? typical : undefined;
  const limit = item.limits_minutes;
  const end = limit ?? (usual === undefined ? undefined : Math.max(usual * 2, used));
  const past = pastUsual(used, usual);
  const issue = runParts(item)?.issue;
  return {
    run: item.run,
    project,
    machine: item.machine,
    vims: item.host !== undefined,
    title: item.title,
    ...(issue !== undefined && { issue }),
    item,
    ...(card && { card }),
    used,
    ...(usual !== undefined && { usual }),
    ...(past !== undefined && { past }),
    ...(limit !== undefined && card?.column === "building" && !card.dead && { left: Math.max(0, limit - used) }),
    ...(end !== undefined && { share: Math.min(1, used / end) }),
    ...(end !== undefined && usual !== undefined && usual <= end && { mark: usual / end }),
  };
}

export function lanesOf(board: FlowBoard, statuses: Statuses): Lane[] {
  const cards = COLUMNS.flatMap((id) => board.columns[id]);
  const at = new Map(cards.map((card, i) => [card.key, i]));
  const place = (lane: Lane) => at.get(lane.run) ?? cards.length;
  return Object.values(statuses ?? {})
    .flatMap((status) => status.runs.filter((item) => item.holds_slot === true).map((item) => laneOf(status.project, item, status.typical_minutes, cards[at.get(item.run) ?? -1])))
    .sort((a, b) => place(a) - place(b));
}

export function closestToLimit(lanes: Lane[]): Lane | undefined {
  return lanes.filter((lane) => lane.past !== undefined && lane.left !== undefined).reduce<Lane | undefined>((best, lane) => (best === undefined || (lane.left ?? 0) < (best.left ?? 0) ? lane : best), undefined);
}

export function slow(cards: FlowCard[], statuses: Statuses): number {
  return cards.filter((card) => card.project !== undefined && card.run !== undefined && card.run.held === undefined && pastUsual(card.run.item.minutes_used, statuses?.[card.project]?.typical_minutes) !== undefined).length;
}
