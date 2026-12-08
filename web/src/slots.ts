import type { AnyRecord, FactoryStatus, LiveRun, SessionState } from "./api";
import { sessionEnded } from "./labels";

export interface SlotRow {
  project: string;
  run: LiveRun;
  session?: string;
  state?: SessionState;
  relaunching: boolean;
  dead: boolean;
}

export function slotRows(projects: { name: string; status: FactoryStatus | undefined; onHost: boolean }[], records: AnyRecord[], synced: boolean): SlotRow[] {
  return projects.flatMap(({ name, status, onHost }) =>
    (status?.runs ?? [])
      .filter((run) => run.holds_slot === true || run.holds_gate === true)
      .map((run) => {
        const session = run.sessions.at(-1);
        const record = session === undefined ? undefined : records.find((r) => r.kind === "session" && r.body.id === session && !r.deleted);
        const state = record?.kind === "session" ? record.body.state : undefined;
        const relaunching = run.relaunching === true;
        const gone = state === undefined ? synced && !onHost && !run.host : sessionEnded(state);
        return { project: name, run, session, state, relaunching, dead: run.holds_slot === true && session !== undefined && !relaunching && gone };
      }),
  );
}

export function slotCounts(statuses: (FactoryStatus | undefined)[]): { runs: number; gates: number } {
  const runs = statuses.flatMap((s) => s?.runs ?? []);
  return { runs: runs.filter((r) => r.holds_slot === true).length, gates: runs.filter((r) => r.holds_gate === true).length };
}
