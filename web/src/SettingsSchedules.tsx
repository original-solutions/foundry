import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { button, dangerButton } from "./Modal";
import { firstLine, listSchedules, pauseSchedule, removeSchedule, slotText, whenText, type ListedSchedule } from "./scheduleApi";
import { Page, type PageProps } from "./SettingsPage";

/** The query the list is read under; the settings' seq is added to it, so a change to the settings reads it again. */
const schedulesKey = ["schedules"];

/**
 * Settings → Schedules: every scheduled task in the fleet, in the order the daemon lists them,
 * each with its project, its time in words and zone, its next run and when it last fired, and
 * Pause or Resume and Remove. A schedule whose project was removed stays until it is removed; it
 * runs no more, so it shows no next run and cannot be paused. The list is read from
 * `GET /api/schedules` and read again whenever the shared settings change. "Fired" is the honest
 * word: a fired run may still be waiting for a machine with room.
 */
export function SettingsSchedules({ state }: PageProps) {
  const seq = state.settings.seq;
  // The list as it was stays on screen while the next read is out.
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

/** When a schedule runs next: its next run, `Paused`, or `—` when it will not run (its project is gone, or its zone does not load). */
function nextText(s: ListedSchedule, orphan: boolean): string {
  if (orphan) return "—";
  if (s.paused) return "Paused";
  return s.next === null ? "—" : `Next run ${slotText(s.next, s.zone)}`;
}

/**
 * One schedule, with its own pause and remove, so a request in flight on one row is never cut
 * short by an action on another. A pause or remove that lands reads the list again.
 */
function Row({
  schedule: s,
  project,
}: {
  schedule: ListedSchedule;
  /** The project's name; undefined when the project was removed. */
  project: string | undefined;
}) {
  const client = useQueryClient();
  const reread = () => client.invalidateQueries({ queryKey: schedulesKey });
  const pause = useMutation({ mutationFn: (paused: boolean) => pauseSchedule(s.id, paused), onSuccess: reread });
  /** Whether Remove was clicked once and waits to be confirmed. */
  const [confirming, setConfirming] = useState(false);
  const remove = useMutation({ mutationFn: () => removeSchedule(s.id), onSuccess: reread, onSettled: () => setConfirming(false) });
  const busy = pause.isPending || remove.isPending;
  const error = pause.error ?? remove.error;
  const name = firstLine(s.prompt);
  // Settings mounts only under `state.synced` (App.tsx), so the projects looked in are never an empty list still
  // loading. Until the daemon's first state they are the fleet this browser remembers, greyed as stale, so a project
  // made elsewhere since it was remembered reads as removed until then; otherwise a missing project was removed.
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
