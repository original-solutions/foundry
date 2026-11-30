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
  const client = useQueryClient();
  // The list as it was stays on screen while the next read is out.
  const list = useQuery({ queryKey: [...schedulesKey, seq], queryFn: listSchedules, retry: false, placeholderData: (previous) => previous });
  const reread = () => client.invalidateQueries({ queryKey: schedulesKey });
  const pause = useMutation({ mutationFn: ({ id, paused }: { id: string; paused: boolean }) => pauseSchedule(id, paused), onSuccess: reread });
  /** The schedule whose Remove was clicked once and waits to be confirmed. */
  const [confirming, setConfirming] = useState<string | null>(null);
  const remove = useMutation({ mutationFn: removeSchedule, onSuccess: reread, onSettled: () => setConfirming(null) });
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
          {list.data.map((s) => {
            const project = projects.find((p) => p.id === s.project);
            const error = pause.isError && pause.variables?.id === s.id ? pause.error : remove.isError && remove.variables === s.id ? remove.error : null;
            return (
              <Row
                key={s.id}
                schedule={s}
                project={project?.name}
                error={error?.message}
                busy={(pause.isPending && pause.variables?.id === s.id) || (remove.isPending && remove.variables === s.id)}
                confirming={confirming === s.id}
                onPause={(paused) => {
                  remove.reset();
                  pause.mutate({ id: s.id, paused });
                }}
                onRemove={() => {
                  pause.reset();
                  remove.reset();
                  setConfirming(s.id);
                }}
                onCancel={() => setConfirming(null)}
                onConfirm={() => remove.mutate(s.id)}
              />
            );
          })}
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

function Row({
  schedule: s,
  project,
  error,
  busy,
  confirming,
  onPause,
  onRemove,
  onCancel,
  onConfirm,
}: {
  schedule: ListedSchedule;
  /** The project's name; undefined when the project was removed. */
  project: string | undefined;
  error: string | undefined;
  busy: boolean;
  confirming: boolean;
  onPause: (paused: boolean) => void;
  onRemove: () => void;
  onCancel: () => void;
  onConfirm: () => void;
}) {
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
              <button type="button" onClick={onCancel} disabled={busy} className={button}>
                Cancel
              </button>
              <button type="button" onClick={onConfirm} disabled={busy} className={dangerButton}>
                Remove schedule
              </button>
            </>
          ) : (
            <>
              {!orphan && (
                <button type="button" onClick={() => onPause(!s.paused)} disabled={busy} className={button}>
                  {s.paused ? "Resume" : "Pause"}
                </button>
              )}
              <button type="button" onClick={onRemove} disabled={busy} className={button}>
                Remove
              </button>
            </>
          )}
        </div>
      </div>
      {error && (
        <p role="alert" className="mt-1 text-xs text-red-400">
          {error}
        </p>
      )}
    </li>
  );
}
