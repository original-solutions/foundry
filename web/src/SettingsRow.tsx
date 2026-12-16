import type { ReactNode } from "react";
import type { DesktopStatus } from "./AlertsBell";
import type { When } from "./api";
import type { FleetState, MachineView } from "./fleet";
import type { Notify } from "./notify";

export interface PageProps {
  state: FleetState;
  machines: MachineView[];
  here: string | undefined;
  notify: { notify: Notify; desktop: DesktopStatus; onChoose: (change: Partial<Notify>) => void };
  onSchedule?: (when: When) => void;
}

export function Page({ title, action, children }: { title: string; action?: ReactNode; children: ReactNode }) {
  const heading = <h2 className="text-lg font-semibold text-neutral-100">{title}</h2>;
  return (
    <section aria-label={title}>
      {action ? (
        <div className="flex items-center justify-between gap-3">
          {heading}
          {action}
        </div>
      ) : (
        heading
      )}
      <div className="mt-3">{children}</div>
    </section>
  );
}

export function changeMark({ changed = false, stale = false }: { changed?: boolean; stale?: boolean }) {
  return {
    className: `border-l-2 ${stale ? "border-l-amber-400" : changed ? "border-l-sky-400" : "border-l-transparent"}`,
    attributes: { "data-row": "", "data-changed": changed || undefined, "data-stale": stale || undefined },
  };
}

export function Row({
  label,
  help,
  htmlFor,
  changed = false,
  stale = false,
  note,
  stacked = false,
  land,
  children,
}: {
  label: string;
  help?: ReactNode;
  htmlFor?: string;
  changed?: boolean;
  stale?: boolean;
  note?: ReactNode;
  stacked?: boolean;
  land?: string;
  children: ReactNode;
}) {
  const mark = changeMark({ changed, stale });
  const columns = stacked ? "gap-y-3" : "gap-y-2 sm:grid-cols-[minmax(0,1fr)_minmax(0,1.2fr)]";
  return (
    <div {...mark.attributes} data-land={land} className={`grid gap-x-8 border-b border-b-neutral-800 py-3.5 pl-3 ${columns} ${mark.className}`}>
      <div className="min-w-0">
        {htmlFor ? (
          <label htmlFor={htmlFor} className="block text-sm font-medium text-neutral-200">
            {label}
          </label>
        ) : (
          <div className="text-sm font-medium text-neutral-200">{label}</div>
        )}
        {help && <p className="mt-0.5 text-xs leading-4 text-neutral-500">{help}</p>}
      </div>
      <div className="min-w-0 self-center">
        {children}
        {note}
      </div>
    </div>
  );
}
