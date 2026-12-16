import { Link } from "@tanstack/react-router";
import { useId } from "react";
import type { MachineHeld } from "./api";
import type { MachineView } from "./fleet";
import { sideBySide, type Cell, type Line, type Mark } from "./sideBySide";

const markTone: Record<Mark, string> = {
  coordinator: "border-(--set-ok)/40 text-(--set-ok)",
  offline: "border-(--set-err)/40 text-(--set-err)",
  paused: "border-(--set-warn)/40 text-(--set-warn)",
};

const dot = "before:mr-1.5 before:inline-block before:size-1.5 before:rounded-full before:bg-current before:align-middle before:content-['']";

const cellTone: Record<Cell["tone"], string> = {
  yes: `text-(--set-ok) ${dot}`,
  warn: `text-(--set-warn) ${dot}`,
  no: "text-(--set-dim)",
  unknown: "text-(--set-dim) italic",
  plain: "font-flow-mono text-(--set-text)",
};

const opens =
  "block px-3 py-2 outline-none hover:underline hover:decoration-dotted hover:underline-offset-4 focus-visible:underline focus-visible:decoration-dotted focus-visible:underline-offset-4 focus-visible:ring-2 focus-visible:ring-(--set-accent) focus-visible:ring-inset after:ml-1.5 after:inline-block after:text-(--set-accent-text) after:opacity-0 after:content-['→'] hover:after:opacity-100 focus-visible:after:opacity-100";

function Count({ held }: { held: NonNullable<Line["held"]> }) {
  const tone = held.count === held.of ? "text-(--set-dim)" : held.count === 0 ? "text-(--set-dim)" : "text-(--set-warn)";
  return (
    <span title={`Held on ${held.count} of ${held.of} machines`} className={`shrink-0 font-flow-mono text-[10px] tabular-nums ${tone}`}>
      {held.count}/{held.of}
    </span>
  );
}

export function MachinesSideBySide({ machines, held }: { machines: MachineView[]; held: Record<string, MachineHeld> }) {
  const id = useId();
  const { columns, groups } = sideBySide(machines, held);
  const offline = columns.map((c) => c.marks.includes("offline"));
  const span = columns.length + 1;
  return (
    <section aria-labelledby={id}>
      <h3 id={id} className="text-sm font-semibold text-neutral-100">
        Side by side
      </h3>
      <p className="mt-0.5 text-xs text-neutral-500">What each machine reports, in coordinator order. An offline machine shows what it last reported. Pick a cell to change it on that machine's page.</p>
      <div className="mt-3 overflow-x-auto rounded-lg border border-(--set-border)">
        <table aria-label="Machines side by side" className="w-full border-collapse font-flow text-xs">
          <thead>
            <tr className="border-b border-(--set-border)">
              <th scope="col" className="sticky left-0 z-10 w-32 bg-(--set-bg) px-3 py-2.5 text-left sm:w-auto sm:min-w-40">
                <span className="sr-only">Setting</span>
              </th>
              {columns.map((c) => (
                <th key={c.id} scope="col" className="min-w-24 px-3 py-2.5 text-left align-top font-normal sm:min-w-28">
                  <Link to="/settings/machines/$machine" params={{ machine: c.id }} className="block truncate text-[13px] font-semibold text-(--set-text) hover:underline">
                    {c.name}
                  </Link>
                  {c.marks.length > 0 && (
                    <span className="mt-1 flex flex-wrap gap-1">
                      {c.marks.map((m) => (
                        <span key={m} className={`rounded-full border px-1.5 text-[10px] leading-[14px] ${markTone[m]}`}>
                          {m}
                        </span>
                      ))}
                    </span>
                  )}
                </th>
              ))}
            </tr>
          </thead>
          {groups.map((g) => (
            <tbody key={g.title}>
              <tr>
                <th scope="colgroup" colSpan={span} className="bg-(--set-raised)/50 px-3 pt-2.5 pb-1.5 text-left font-flow-mono text-[10px] font-normal tracking-[1.5px] text-(--set-dim) uppercase">
                  <span className="sticky left-3">{g.title}</span>
                </th>
              </tr>
              {g.lines.length === 0 ? (
                <tr className="border-t border-(--set-border)/60">
                  <td colSpan={span} className="px-3 py-2 text-(--set-dim)">
                    No machine reports a GitHub login.
                  </td>
                </tr>
              ) : (
                g.lines.map((line) => (
                  <tr key={line.label} className="group border-t border-(--set-border)/60">
                    <th scope="row" className="sticky left-0 z-10 bg-(--set-bg) px-3 py-2 text-left font-medium text-(--set-muted) group-hover:bg-(--set-raised)">
                      <span className="flex flex-wrap items-baseline justify-between gap-x-2">
                        <span className={`min-w-0 sm:truncate ${g.title === "GitHub logins" ? "font-flow-mono whitespace-nowrap" : ""}`} title={line.label}>
                          {line.label}
                        </span>
                        {line.held && <Count held={line.held} />}
                      </span>
                    </th>
                    {line.cells.map((cell, i) => (
                      <td key={columns[i].id} className={`whitespace-nowrap group-hover:bg-(--set-raised) ${cell.spot ? "p-0" : "px-3 py-2"} ${offline[i] ? "opacity-60" : ""}`}>
                        {cell.spot ? (
                          <Link to="/settings/machines/$machine" params={{ machine: columns[i].id }} hash={cell.spot} aria-label={`${line.label} on ${columns[i].name}: ${cell.text}`} className={opens}>
                            <span className={cellTone[cell.tone]}>{cell.text}</span>
                          </Link>
                        ) : (
                          <span className={cellTone[cell.tone]}>{cell.text}</span>
                        )}
                      </td>
                    ))}
                  </tr>
                ))
              )}
            </tbody>
          ))}
        </table>
      </div>
    </section>
  );
}
