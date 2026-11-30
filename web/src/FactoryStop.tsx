import { useMutation } from "@tanstack/react-query";
import { useState } from "react";
import { stopRun } from "./api";
import { button, dangerButton } from "./Modal";

/**
 * A Stop button that asks once more before it sends, then says what the daemon answered. `label`
 * names the button where "Stop" alone would not say what it stops, as in the archive dialog's
 * "Stop the run instead".
 */
export function Stop({ run, issue, label }: { run: string; issue: number; label?: string }) {
  const [asking, setAsking] = useState(false);
  const stop = useMutation({
    mutationFn: stopRun,
    onSettled: () => setAsking(false),
  });
  return (
    <span className="inline-flex flex-wrap items-center gap-2">
      {stop.isSuccess ? (
        // Accepted, not done: the run is still listed until it ends, and a run that leaves the list is the completion.
        <span className="rounded-full border border-amber-400/40 px-1.5 text-[0.6875rem] text-amber-200">Stop pending</span>
      ) : asking ? (
        <>
          <span className="text-xs text-amber-200">Stop run #{issue}? It goes stuck on the holder&apos;s next pass.</span>
          <button type="button" onClick={() => setAsking(false)} className={button}>
            Cancel
          </button>
          <button type="button" onClick={() => stop.mutate(run)} disabled={stop.isPending} className={dangerButton}>
            Stop the run
          </button>
        </>
      ) : (
        <button
          type="button"
          aria-label={label === undefined ? `Stop #${issue}` : undefined}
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
