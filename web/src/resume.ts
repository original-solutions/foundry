import { useMutation, useMutationState, useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { ApiError, type AnyRecord, unsettleSession } from "./api";
import { useFleetView } from "./FleetView";
import { forgetNow, keepRefused } from "./flow/forgetRefused";
import { rows, settledUntil, workspaceIn } from "./fleet";
import { couldNot } from "./labels";

function workspaceOf(records: AnyRecord[], session: string): string | undefined {
  for (const r of records) if (r.kind === "session" && r.body.id === session) return r.body.workspace;
  return undefined;
}

export const gone = (error: unknown) => error instanceof ApiError && error.status === 404;

const resumeKey = (session: string) => ["session-resume", session];

export function useResume(session: string, leaveWhenGone: boolean) {
  const navigate = useNavigate();
  const { state, machines } = useFleetView();
  const workspace = workspaceOf(state.records, session);
  const leave = () => {
    const found = workspace === undefined ? undefined : workspaceIn(machines, workspace)?.workspace;
    const next = found ? rows(found)[0]?.terminal : undefined;
    void navigate(next ? { to: "/terminals/$terminalId", params: { terminalId: next } } : { to: "/" });
  };
  const client = useQueryClient();
  const mutationKey = resumeKey(session);
  const resume = useMutation({
    mutationKey,
    mutationFn: () => unsettleSession(session),
    onMutate: () => forgetNow(client, mutationKey),
    onSuccess: (terminalId) => void navigate({ to: "/terminals/$terminalId", params: { terminalId } }),
    onError: (error) => {
      keepRefused(client, mutationKey);
      if (leaveWhenGone && gone(error)) leave();
    },
  });
  const failed = resume.isError && !(leaveWhenGone && gone(resume.error)) ? resume.error : undefined;
  return { resume, failed, leave };
}

export function useResumeAsked(session: string): { pending: boolean; failed: Error | undefined } {
  const last = useMutationState({ filters: { mutationKey: resumeKey(session), exact: true }, select: (m) => m.state }).at(-1);
  return { pending: last?.status === "pending", failed: last?.error ?? undefined };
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
