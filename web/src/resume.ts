import { useMutation } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { ApiError, type AnyRecord, unsettleSession } from "./api";
import { useFleetView } from "./FleetView";
import { rows, settledUntil, workspaceIn } from "./fleet";
import { couldNot } from "./labels";

function workspaceOf(records: AnyRecord[], session: string): string | undefined {
  for (const r of records) if (r.kind === "session" && r.body.id === session) return r.body.workspace;
  return undefined;
}

export const gone = (error: unknown) => error instanceof ApiError && error.status === 404;

export function useResume(session: string, leaveWhenGone: boolean) {
  const navigate = useNavigate();
  const { state, machines } = useFleetView();
  const workspace = workspaceOf(state.records, session);
  const leave = () => {
    const found = workspace === undefined ? undefined : workspaceIn(machines, workspace)?.workspace;
    const next = found ? rows(found)[0]?.terminal : undefined;
    void navigate(next ? { to: "/terminals/$terminalId", params: { terminalId: next } } : { to: "/" });
  };
  const resume = useMutation({
    mutationFn: () => unsettleSession(session),
    onSuccess: (terminalId) => void navigate({ to: "/terminals/$terminalId", params: { terminalId } }),
    onError: (error) => {
      if (leaveWhenGone && gone(error)) leave();
    },
  });
  const failed = resume.isError && !(leaveWhenGone && gone(resume.error)) ? resume.error : undefined;
  return { resume, failed, leave };
}

export function reasonOf(error: unknown, what = "resume"): string {
  return error instanceof ApiError ? error.message : couldNot(what, error);
}

export function resumableOn(records: AnyRecord[], terminal: string, now: number): string | undefined {
  for (const r of records) {
    if (r.kind !== "session" || r.deleted || r.body.terminal !== terminal || !r.body.conversation || r.body.run) continue;
    const until = settledUntil({ state: r.body.state, since: r.body.since ?? undefined });
    if (until === undefined || until <= now) continue;
    return r.body.id;
  }
  return undefined;
}
