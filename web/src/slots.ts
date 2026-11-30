import type { AnyRecord, FactoryStatus, LiveRun, SessionState } from "./api";

/** A run that holds a run slot or a gate slot, with the state of its newest session. */
export interface SlotRow {
  /** The project's name. */
  project: string;
  run: LiveRun;
  /** The last of the run's sessions. */
  session?: string;
  /** That session's state; absent when the page holds no record of it. */
  state?: SessionState;
  /** The factory owes the run a newer session, so the listed one is the old one and the run is not dead. */
  relaunching: boolean;
  /** The run holds a run slot and its session is gone: failed, finished, or (once the page is synced) not on any machine. */
  dead: boolean;
}

/**
 * Every run that holds a slot, in project order and then each status's run order. A row is dead when
 * it holds a run slot and lists a session whose record is `failed` or `finished`, or is missing from
 * a page that is `synced`. A row that holds only a gate is never dead: its build session may be over
 * while the gate runs. Nor is a run the factory is relaunching (its listed session is the old one),
 * nor, for a missing record, a run on a host (its session is the host's, not the fleet's).
 */
export function slotRows(projects: { name: string; status: FactoryStatus | undefined; onHost: boolean }[], records: AnyRecord[], synced: boolean): SlotRow[] {
  return projects.flatMap(({ name, status, onHost }) =>
    (status?.runs ?? [])
      .filter((run) => run.holds_slot === true || run.holds_gate === true)
      .map((run) => {
        const session = run.sessions.at(-1);
        const record = session === undefined ? undefined : records.find((r) => r.kind === "session" && r.body.id === session && !r.deleted);
        const state = record?.kind === "session" ? record.body.state : undefined;
        const relaunching = run.relaunching === true;
        const gone = state === undefined ? synced && !onHost && !run.host : state === "failed" || state === "finished";
        return { project: name, run, session, state, relaunching, dead: run.holds_slot === true && session !== undefined && !relaunching && gone };
      }),
  );
}

/** The run slots and gate slots the statuses' runs hold. */
export function slotCounts(statuses: (FactoryStatus | undefined)[]): { runs: number; gates: number } {
  const runs = statuses.flatMap((s) => s?.runs ?? []);
  return { runs: runs.filter((r) => r.holds_slot === true).length, gates: runs.filter((r) => r.holds_gate === true).length };
}
