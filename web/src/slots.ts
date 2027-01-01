import type { AnyRecord, FactoryStatus, LiveRun } from "./api";
import { readyBlocked, upNext } from "./factory";
import type { MachineView } from "./fleet";
import { NO_MAX_SESSIONS } from "./generated/limits";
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
  freeing: number;
  waiting: number;
  blocked: number;
}

export function rightNow(statuses: (FactoryStatus | undefined)[]): RightNow {
  const held = statuses.flatMap((s) => s?.runs ?? []).filter((r) => r.holds_slot === true && r.holds_gate !== true);
  const staying = held.filter((r) => r.stop_requested !== true);
  const ready = statuses.flatMap((s) => (s ? upNext(s) : []));
  const blocked = ready.filter(readyBlocked).length;
  const minutes = staying.reduce((sum, r) => sum + r.minutes_used, 0);
  return {
    ...slotCounts(statuses),
    building: staying.length,
    buildMinutes: staying.length > 0 ? Math.round(minutes / staying.length) : undefined,
    freeing: held.length - staying.length,
    waiting: ready.length - blocked,
    blocked,
  };
}

export function slotRoom(maxRuns: number, machines: Pick<MachineView, "id" | "listed" | "status" | "limits" | "paused">[], statuses: (FactoryStatus | undefined)[], hosted: boolean): number {
  const online = machines.flatMap((m) => (m.listed && m.status !== "offline" ? [{ id: m.id, cap: m.paused ? 0 : (m.limits?.max_sessions ?? NO_MAX_SESSIONS) }] : []));
  if (hosted || online.length === 0 || online.some((m) => m.cap === NO_MAX_SESSIONS)) return maxRuns;
  const held = statuses.flatMap((s) => s?.runs ?? []).filter((r) => r.holds_slot === true);
  const heldOn = (id: string) => held.filter((r) => r.host === undefined && r.machine === id).length;
  const heldElsewhere = held.filter((r) => r.host !== undefined || !online.some((m) => m.id === r.machine)).length;
  return Math.min(maxRuns, online.reduce((sum, m) => sum + Math.max(m.cap, heldOn(m.id)), heldElsewhere));
}
