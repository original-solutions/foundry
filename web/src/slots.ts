import type { AnyRecord, FactoryStatus, LiveRun } from "./api";
import { readyBlocked, upNext } from "./factory";
import { sessionEnded } from "./labels";

export function runDead(run: LiveRun, records: AnyRecord[], synced: boolean, onHost: boolean): boolean {
  const session = run.sessions.at(-1);
  const record = session === undefined ? undefined : records.find((r) => r.kind === "session" && r.body.id === session && !r.deleted);
  const state = record?.kind === "session" ? record.body.state : undefined;
  const gone = state === undefined ? synced && !onHost && !run.host : sessionEnded(state);
  return run.holds_slot === true && session !== undefined && run.relaunching !== true && gone;
}

export function slotCounts(statuses: (FactoryStatus | undefined)[]): { runs: number; gates: number } {
  const runs = statuses.flatMap((s) => s?.runs ?? []);
  return { runs: runs.filter((r) => r.holds_slot === true).length, gates: runs.filter((r) => r.holds_gate === true).length };
}

export interface RightNow {
  runs: number;
  gates: number;
  building: number;
  buildMinutes: number | undefined;
  waiting: number;
  blocked: number;
}

export function rightNow(statuses: (FactoryStatus | undefined)[]): RightNow {
  const building = statuses.flatMap((s) => s?.runs ?? []).filter((r) => r.holds_slot === true && r.holds_gate !== true);
  const ready = statuses.flatMap((s) => (s ? upNext(s) : []));
  const blocked = ready.filter(readyBlocked).length;
  const minutes = building.reduce((sum, r) => sum + r.minutes_used, 0);
  return {
    ...slotCounts(statuses),
    building: building.length,
    buildMinutes: building.length > 0 ? Math.round(minutes / building.length) : undefined,
    waiting: ready.length - blocked,
    blocked,
  };
}
