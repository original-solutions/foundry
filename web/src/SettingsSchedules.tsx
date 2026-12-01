import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { button, dangerButton } from "./Modal";
import { firstLine, listSchedules, pauseSchedule, removeSchedule, slotText, whenText, type ListedSchedule } from "./scheduleApi";
import { Page, type PageProps } from "./SettingsPage";

const schedulesKey = ["schedules"];

export function SettingsSchedules({ state }: PageProps) {
  const seq = state.settings.seq;
  const list = useQuery({ queryKey: [...schedulesKey, seq], queryFn: listSchedules, retry: false, placeholderData: (previous) => previous });
  const projects = state.settings.projects;

  return (
    <Page title="Schedules">
      <p className="text-sm text-neutral-400">Tasks that start on their own at set times, each in a fresh workspace on any machine with room. A fired run may still be waiting for room.</p>
      {list.isError && (
        <p role="alert" className="mt-3 text-sm text-red-400">
          Could not read the schedules: {list.error.message}
        </p>
      )}
      {list.data && list.data.length === 0 && <p className="mt-4 text-sm text-neutral-400">No schedules. Choose Repeat in New task to add one.</p>}
      {list.data && list.data.length > 0 && (
        <ul className="mt-3">
          {list.data.map((s) => (
            <Row key={s.id} schedule={s} project={projects.find((p) => p.id === s.project)?.name} />
          ))}
        </ul>
      )}
    </Page>
  );
}

function nextText(s: ListedSchedule, orphan: boolean): string {
  if (orphan) return "—";
  if (s.paused) return "Paused";
  return s.next === null ? "—" : `Next run ${slotText(s.next, s.zone)}`;
}

function Row({
  schedule: s,
  project,
}: {
  schedule: ListedSchedule;
  project: string | undefined;
}) {
  const client = useQueryClient();
  const reread = () => client.invalidateQueries({ queryKey: schedulesKey });
  const pause = useMutation({ mutationFn: (paused: boolean) => pauseSchedule(s.id, paused), onSuccess: reread });
  const [confirming, setConfirming] = useState(false);
  const remove = useMutation({ mutationFn: () => removeSchedule(s.id), onSuccess: reread, onSettled: () => setConfirming(false) });
  const busy = pause.isPending || remove.isPending;
  const error = pause.error ?? remove.error;
  const name = firstLine(s.prompt);
  const orphan = project === undefined;
  return (
    <li aria-label={name} className="border-b border-neutral-800 py-3.5">
      <div className="flex flex-wrap items-start gap-x-4 gap-y-2">
        <div className="min-w-0 flex-1 space-y-0.5">
          <p className="truncate text-sm font-medium text-neutral-100" title={name}>
            {name}
          </p>
          <p className="text-xs text-neutral-400">
            {orphan ? <span className="text-amber-300">project removed</span> : project} · {whenText(s.when)} · {s.zone}
          </p>
          <p className="text-xs text-neutral-500">
            <span className={s.paused && !orphan ? "text-amber-300" : undefined}>{nextText(s, orphan)}</span> · {s.fired === null ? "Never fired" : `Last fired ${slotText(s.fired, s.zone)}`}
          </p>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          {confirming ? (
            <>
              <button type="button" onClick={() => setConfirming(false)} disabled={busy} className={button}>
                Cancel
              </button>
              <button type="button" onClick={() => remove.mutate()} disabled={busy} className={dangerButton}>
                Remove schedule
              </button>
            </>
          ) : (
            <>
              {!orphan && (
                <button
                  type="button"
                  onClick={() => {
                    remove.reset();
                    pause.mutate(!s.paused);
                  }}
                  disabled={busy}
                  aria-label={`${s.paused ? "Resume" : "Pause"} ${name}`}
                  className={button}
                >
                  {s.paused ? "Resume" : "Pause"}
                </button>
              )}
              <button
                type="button"
                onClick={() => {
                  pause.reset();
                  remove.reset();
                  setConfirming(true);
                }}
                disabled={busy}
                aria-label={`Remove ${name}`}
                className={button}
              >
                Remove
              </button>
            </>
          )}
        </div>
      </div>
      {error && (
        <p role="alert" className="mt-1 text-xs text-red-400">
          {error.message}
        </p>
      )}
    </li>
  );
}
