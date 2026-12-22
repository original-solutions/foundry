import type { FactoryStatus } from "../api";
import { NO_RUN_SLOT } from "../generated/limits";
import { ageText, type FlowBoard, type FlowCard, upNextGroups } from "./place";

export interface Pace {
  usual: number;
  left?: number;
}

export interface RunAhead {
  age: number;
  build?: Pace;
  ready?: Pace;
}

export interface Coming {
  kind: "slot" | "ready";
  card: FlowCard;
  left: number;
  starts?: FlowCard;
}

export interface Ahead {
  runs: Map<string, RunAhead>;
  starts: Map<string, { left: number; after: FlowCard }>;
  events: Coming[];
  late: FlowCard[];
}

const MINUTE = 60_000;

export function about(minutes: number): string {
  return ageText((minutes < 10 ? Math.max(1, Math.ceil(minutes)) : Math.round(minutes / 5) * 5) * MINUTE);
}

function pace(usual: number | undefined, age: number): Pace | undefined {
  if (usual === undefined || usual <= 0) return undefined;
  return { usual, ...(usual > age && { left: usual - age }) };
}

function runAhead(card: FlowCard, status: FactoryStatus | undefined, now: number): RunAhead | undefined {
  const live = card.run?.held === undefined ? card.run?.item : undefined;
  if (live?.claimed_at === undefined || card.dead || live.gate_retries_used > 0) return undefined;
  const age = Math.max(0, now - live.claimed_at) / MINUTE;
  const building = card.column === "building";
  if (building && live.built_at !== undefined) return undefined;
  const build = building ? pace(status?.typical_build_minutes, age) : undefined;
  const ready = build !== undefined && build.left === undefined ? undefined : pace(status?.typical_ready_minutes, age);
  return build === undefined && ready === undefined ? undefined : { age, ...(build && { build }), ...(ready && { ready }) };
}

export function aheadOf(board: FlowBoard, statuses: Record<string, FactoryStatus> | undefined, now: number, offline: (card: FlowCard) => boolean): Ahead {
  const runs = new Map<string, RunAhead>();
  const slots: Coming[] = [];
  const ready: Coming[] = [];
  const late: FlowCard[] = [];
  for (const card of [...board.columns.building, ...board.columns.gate]) {
    const one = card.project === undefined || offline(card) ? undefined : runAhead(card, statuses?.[card.project], now);
    if (one === undefined) continue;
    runs.set(card.key, one);
    const holds = card.run?.held === undefined && card.run?.item.holds_slot === true;
    if (one.build !== undefined && holds) {
      if (one.build.left === undefined) late.push(card);
      else slots.push({ kind: "slot", card, left: one.build.left });
    }
    if (one.ready?.left !== undefined) ready.push({ kind: "ready", card, left: one.ready.left });
  }
  slots.sort((a, b) => a.left - b.left);
  const queue = upNextGroups(board.columns.next).claimable.filter((card) => card.ready?.reason === NO_RUN_SLOT);
  const starts = new Map(slots.slice(0, queue.length).map(({ card, left }, at) => [queue[at].key, { left, after: card }]));
  const events = [...slots.map((slot, at) => ({ ...slot, ...(queue[at] && { starts: queue[at] }) })), ...ready].sort((a, b) => a.left - b.left);
  return { runs, starts, events, late };
}
