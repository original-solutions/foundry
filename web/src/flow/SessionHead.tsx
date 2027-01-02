import type { ReactNode } from "react";
import { resumesHere } from "../fleet";
import { useFleetView } from "../FleetView";
import { reasonOf, resumableOn, useResume } from "../resume";
import { useTerminalActions } from "../TerminalMenu";
import { TONE } from "./needText";

const NONE_RESUMING: ReadonlyMap<string, string> = new Map();

export function SessionHead({ session, terminal, now, look, children }: { session: string; terminal: string; now: number; look: string; children: ReactNode }) {
  const { state, machines, link } = useFleetView();
  const resuming = useTerminalActions()?.resuming ?? NONE_RESUMING;
  const { start, pending, failed } = useResume(session, false);
  const resumable = resumableOn(state.records, terminal, now) === session;
  const owner = state.records.find((r) => r.kind === "session" && r.body.id === session)?.owner;
  const unreachable = machines.find((m) => m.id === owner)?.status === "offline";
  return (
    <>
      <div className={`flex items-center ${resumable ? "pr-3" : ""}`}>
        {children}
        {resumable && (
          <button
            type="button"
            onClick={start}
            disabled={pending || link.lostAt !== undefined || !resumesHere({ id: session }, unreachable, resuming)}
            title={unreachable ? "Its machine is unreachable" : undefined}
            className={look}
          >
            {pending ? "Resuming…" : "Resume"}
          </button>
        )}
      </div>
      {failed !== undefined && (
        <p role="alert" className={`px-3 pb-2.5 text-xs ${TONE.err}`}>
          {reasonOf(failed)}
        </p>
      )}
    </>
  );
}
