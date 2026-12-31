import { useMutation } from "@tanstack/react-query";
import { useState } from "react";
import { type IssueKey, stopRun } from "./api";
import { issueShown } from "./factory";
import { button, dangerButton } from "./Modal";

export function Stop({ run, issue, label, onCancel }: { run: string; issue: IssueKey; label?: string; onCancel?: () => void }) {
  const [asking, setAsking] = useState(onCancel !== undefined);
  const stop = useMutation({
    mutationFn: stopRun,
    onSettled: () => setAsking(false),
  });
  return (
    <span className="inline-flex flex-wrap items-center gap-2">
      {stop.isSuccess ? (
        <span className="rounded-full border border-amber-400/40 px-1.5 text-[0.6875rem] text-amber-200">Stop pending</span>
      ) : asking ? (
        <>
          <span className="text-xs text-amber-200">Stop run {issueShown(issue)}? It goes stuck on the holder&apos;s next pass.</span>
          <button type="button" onClick={onCancel ?? (() => setAsking(false))} className={button}>
            Cancel
          </button>
          <button type="button" onClick={() => stop.mutate(run)} disabled={stop.isPending} className={dangerButton}>
            Stop the run
          </button>
        </>
      ) : (
        <button
          type="button"
          aria-label={label === undefined ? `Stop ${issueShown(issue)}` : undefined}
          onClick={() => {
            stop.reset();
            setAsking(true);
          }}
          className={button}
        >
          {label ?? "Stop"}
        </button>
      )}
      {stop.isSuccess && <span className="text-xs text-emerald-300">{stop.data}</span>}
      {stop.isError && (
        <span role="alert" className="text-xs text-red-400">
          {stop.error.message}
        </span>
      )}
    </span>
  );
}
