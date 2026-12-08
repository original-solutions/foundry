import type { ReactNode } from "react";
import type { DesktopStatus } from "./AlertsBell";
import type { FleetState, MachineView } from "./fleet";
import type { Notify } from "./notify";

export interface PageProps {
  state: FleetState;
  machines: MachineView[];
  here: string | undefined;
  notify: { notify: Notify; desktop: DesktopStatus; onChoose: (change: Partial<Notify>) => void };
}

export function Page({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section aria-label={title}>
      <h2 className="text-lg font-semibold text-neutral-100">{title}</h2>
      <div className="mt-3">{children}</div>
    </section>
  );
}

export function Row({
  label,
  help,
  htmlFor,
  changed = false,
  stale = false,
  note,
  children,
}: {
  label: string;
  help?: ReactNode;
  htmlFor?: string;
  changed?: boolean;
  stale?: boolean;
  note?: ReactNode;
  children: ReactNode;
}) {
  const mark = stale ? "border-l-amber-400" : changed ? "border-l-sky-400" : "border-l-transparent";
  return (
    <div data-row="" data-changed={changed || undefined} data-stale={stale || undefined} className={`grid gap-x-8 gap-y-2 border-b border-l-2 border-b-neutral-800 py-3.5 pl-3 sm:grid-cols-[minmax(0,1fr)_minmax(0,1.2fr)] ${mark}`}>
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
