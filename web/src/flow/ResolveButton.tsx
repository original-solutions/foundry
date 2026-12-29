import { useMutation, useMutationState, useQueryClient } from "@tanstack/react-query";
import { resolveConflictsRun } from "../api";
import { forgetNow, forgetUnheld, settled, useForgetRefused } from "./forgetRefused";
import { LucideGitPullRequestArrow } from "./icons";
import { look } from "./look";
import { TONE } from "./needText";

const keyOf = (run: string) => ["flow-resolve-conflicts", run];

function useResolveState(run: string) {
  const states = useMutationState({ filters: { mutationKey: keyOf(run) }, select: (m) => m.state });
  const last = states.at(-1);
  return {
    asked: states.some((s) => s.status === "success"),
    resolving: last?.status === "pending",
    failed: last?.status === "error" ? last.error : null,
  };
}

export function ResolveButton({ run }: { run: string }) {
  const client = useQueryClient();
  const mutationKey = keyOf(run);
  const resolve = useMutation({ mutationKey, mutationFn: resolveConflictsRun, onSettled: () => forgetUnheld(client, mutationKey) });
  useForgetRefused(mutationKey, settled);
  const { asked, resolving } = useResolveState(run);
  return (
    <button
      type="button"
      disabled={asked || resolving}
      onClick={() => {
        forgetNow(client, mutationKey);
        resolve.reset();
        resolve.mutate(run);
      }}
      className={`${look(true)} gap-1.5 disabled:opacity-60`}
    >
      <LucideGitPullRequestArrow className="size-3.5 shrink-0 max-md:size-4" />
      {asked ? "Session asked" : resolving ? "Resolving…" : "Resolve conflicts"}
    </button>
  );
}

export function ResolveRefusal({ run }: { run: string }) {
  const { failed } = useResolveState(run);
  if (!failed) return null;
  return (
    <p role="alert" className={`min-w-0 text-xs wrap-anywhere ${TONE.err}`}>
      {failed.message}
    </p>
  );
}
