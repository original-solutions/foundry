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
  /** The run holds a run slot and its session is gone: failed, finished, or (once the page is synced) not on any machine. */
  dead: boolean;
}

/**
 * Every run that holds a slot, in project order and then each status's run order. A row is dead when
 * it holds a run slot and lists a session whose record is `failed` or `finished`, or is missing from
 * a page that is `synced`. A row that holds only a gate is never dead: its build session may be over
 * while the gate runs.
 */
export function slotRows(projects: { name: string; status: FactoryStatus | undefined }[], records: AnyRecord[], synced: boolean): SlotRow[] {
  return projects.flatMap(({ name, status }) =>
    (status?.runs ?? [])
      .filter((run) => run.holds_slot === true || run.holds_gate === true)
      .map((run) => {
        const session = run.sessions.at(-1);
        const record = session === undefined ? undefined : records.find((r) => r.kind === "session" && r.body.id === session && !r.deleted);
        const state = record?.kind === "session" ? record.body.state : undefined;
        const gone = state === undefined ? synced : state === "failed" || state === "finished";
        return { project: name, run, session, state, dead: run.holds_slot === true && session !== undefined && gone };
      }),
  );
}

/** The run slots and gate slots the statuses' runs hold. */
export function slotCounts(statuses: (FactoryStatus | undefined)[]): { runs: number; gates: number } {
  const runs = statuses.flatMap((s) => s?.runs ?? []);
  return { runs: runs.filter((r) => r.holds_slot === true).length, gates: runs.filter((r) => r.holds_gate === true).length };
}
