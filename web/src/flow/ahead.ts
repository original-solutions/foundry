import type { FactoryStatus } from "../api";
import { NO_RUN_SLOT } from "../generated/limits";
import { attemptOf, liveOf } from "./FlowCard";
import { pastUsual } from "./lanes";
import { ageText, type FlowBoard, type FlowCard, upNextGroups } from "./place";

export interface Pace {
  usual: number;
  left?: number;
}

export interface RunAhead {
  build?: Pace;
  ready?: Pace;
}

export interface Coming {
  card: FlowCard;
  left: number;
  starts?: FlowCard;
}

export interface Ahead {
  runs: Map<string, RunAhead>;
  starts: Map<string, number>;
  slots: Coming[];
  ready: Coming[];
}

const MINUTE = 60_000;

export function about(minutes: number): string {
  return ageText((minutes < 10 ? Math.max(1, Math.ceil(minutes)) : Math.round(minutes / 5) * 5) * MINUTE);
}

function runAhead(card: FlowCard, status: FactoryStatus | undefined, now: number): RunAhead | undefined {
  const live = liveOf(card);
  if (live?.claimed_at === undefined || card.dead || attemptOf(live) > 1) return undefined;
  const age = Math.max(0, now - live.claimed_at) / MINUTE;
  const building = card.column === "building";
  if (building && live.built_at !== undefined) return undefined;
  const slow = pastUsual(live.minutes_used, status?.typical_minutes) !== undefined;
  const pace = (usual: number | undefined): Pace | undefined => (usual === undefined || usual <= 0 ? undefined : { usual, ...(!slow && usual > age && { left: usual - age }) });
  const build = building ? pace(status?.typical_build_minutes) : undefined;
  const ready = build !== undefined && build.left === undefined ? undefined : pace(status?.typical_ready_minutes);
  return build === undefined && ready === undefined ? undefined : { ...(build && { build }), ...(ready && { ready }) };
}

const soonest = (a: Coming, b: Coming) => a.left - b.left;

export function aheadOf(board: FlowBoard, statuses: Record<string, FactoryStatus> | undefined, now: number, offline: (card: FlowCard) => boolean): Ahead {
  const runs = new Map<string, RunAhead>();
  const frees: Coming[] = [];
  const ready: Coming[] = [];
  for (const card of [...board.columns.building, ...board.columns.gate]) {
    const one = card.project === undefined || offline(card) ? undefined : runAhead(card, statuses?.[card.project], now);
    if (one === undefined) continue;
    runs.set(card.key, one);
    if (one.build?.left !== undefined && liveOf(card)?.holds_slot === true) frees.push({ card, left: one.build.left });
    if (one.ready?.left !== undefined) ready.push({ card, left: one.ready.left });
  }
  const queue = upNextGroups(board.columns.next).claimable.filter((card) => card.ready?.reason === NO_RUN_SLOT);
  const slots = frees.sort(soonest).map((one, at) => ({ ...one, ...(queue[at] && { starts: queue[at] }) }));
  const starts = new Map(slots.flatMap(({ left, starts: next }): [string, number][] => (next ? [[next.key, left]] : [])));
  return { runs, starts, slots, ready: ready.sort(soonest) };
}
