import { Link } from "@tanstack/react-router";
import { leaseHolder } from "./factory";
import type { Shown } from "./factoryReadout";
import { projectSpot } from "./landing";
import { Defined } from "./Term";

export function Dotted({ lines, className = "", tabStop }: { lines: string[]; className?: string; tabStop?: boolean }) {
  return (
    <p className={`flex flex-wrap gap-x-1.5 text-xs text-(--set-dim) ${className}`}>
      {lines.map((line, i) => (
        <span key={line} className="flex gap-x-1.5">
          {i > 0 && <span aria-hidden>·</span>}
          <span>
            <Defined text={line} tabStop={tabStop} />
          </span>
        </span>
      ))}
    </p>
  );
}

type Names = { name: (id: string) => string; known: (id: string) => boolean };

interface Holder {
  id: string | null;
  shown: Shown[];
}

function byHolder(running: Shown[]): Holder[] {
  const holders: Holder[] = [];
  for (const s of running) {
    const id = (s.status && leaseHolder(s.entry, s.status)) || null;
    const at = holders.find((h) => h.id === id);
    if (at) at.shown.push(s);
    else holders.push({ id, shown: [s] });
  }
  return holders;
}

const extras = (s: Shown) => s.facts.routine.slice(1);

export function sharedLines(running: Shown[]): string[] {
  const [first] = running;
  return first ? extras(first).filter((line) => running.every((s) => extras(s).includes(line))) : [];
}

function HolderLabel({ id, count, name, known }: { id: string | null; count: number } & Names) {
  const label = id === null ? "Lease holder not known" : name(id);
  return (
    <p className="flex items-baseline gap-1.5 text-xs text-(--set-dim)">
      {id !== null && known(id) ? (
        <Link to="/settings/machines/$machine" params={{ machine: id }} className="font-medium text-(--set-muted) hover:text-(--set-text) hover:underline">
          {label}
        </Link>
      ) : (
        <span title={id ?? undefined} className="font-medium text-(--set-muted)">
          {label}
        </span>
      )}
      <span>{`· ${count}`}</span>
    </p>
  );
}

export function RunningMap({ running, name, known }: { running: Shown[] } & Names) {
  const shared = sharedLines(running);
  const holders = byHolder(running);
  const first = holders[0]?.shown[0];
  return holders.map((holder) => (
    <div key={holder.id ?? ""} className="border-t border-(--set-border) px-3 pt-2 pb-1.5 first:border-t-0">
      <HolderLabel id={holder.id} count={holder.shown.length} name={name} known={known} />
      <div className="mt-1 grid gap-x-8 sm:grid-cols-2">
        {holder.shown.map((s) => (
          <section key={s.entry.id} aria-label={s.entry.name} data-land={projectSpot(s.entry.id)} className="flex min-w-0 flex-wrap items-center gap-x-2.5 py-1 text-sm">
            <span aria-hidden className="size-2 shrink-0 rounded-full bg-(--set-ok)" />
            <h5 className="min-w-0 truncate text-(--set-text)">{s.entry.name}</h5>
            <Dotted lines={[`generation ${s.status?.generation ?? ""}`, ...extras(s).filter((line) => !shared.includes(line))]} className="ml-auto justify-end" tabStop={s === first} />
          </section>
        ))}
      </div>
    </div>
  ));
}

export function OffNames({ off }: { off: Shown[] }) {
  return (
    <ul aria-label="Factory off" className="flex flex-wrap gap-x-5 gap-y-1.5 px-3 py-2 text-sm">
      {off.map((s) => (
        <li key={s.entry.id} className="min-w-0">
          <section aria-label={s.entry.name} data-land={projectSpot(s.entry.id)} className="flex items-center gap-2">
            <span aria-hidden className="size-2 shrink-0 rounded-full border border-(--set-dim)" />
            <h5 className="min-w-0 truncate text-(--set-muted)">{s.entry.name}</h5>
            <span className="sr-only">{s.facts.routine[0]}</span>
            {extras(s).map((line) => (
              <span key={line} className="text-xs text-(--set-dim)">
                {line}
              </span>
            ))}
          </section>
        </li>
      ))}
    </ul>
  );
}
