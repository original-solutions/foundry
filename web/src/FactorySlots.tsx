import { useState } from "react";
import { stopRun } from "./api";
import { issueUrl, parseRun } from "./factory";
import { Stop } from "./FactoryStop";
import { integrationOf } from "./integrations";
import { button, dangerButton } from "./Modal";
import type { SlotRow } from "./slots";

/** The slots taken against the fleet's limits. The run count is drawn in the warning colour once it reaches the limit. */
export function SlotCounts({ runs, gates, maxRuns, maxGates }: { runs: number; gates: number; maxRuns: number; maxGates: number }) {
  return (
    <p data-testid="slot-counts" className="text-sm text-neutral-400">
      <span data-testid="run-slots" className={runs >= maxRuns ? "text-amber-300" : undefined}>{`Run slots ${runs} of ${maxRuns}`}</span>
      {` · Gate slots ${gates} of ${maxGates}`}
    </p>
  );
}

const sessionText = (row: SlotRow) => (row.session === undefined ? "no session" : row.state === undefined ? "no session record" : `session ${row.state.replace(/_/g, " ")}`);
const stateText = (row: SlotRow) => (row.relaunching ? `${sessionText(row)} \u00b7 relaunching` : sessionText(row));

interface Answer {
  run: string;
  label: string;
  text: string;
  error: boolean;
}

/** Stops every dead building run, one at a time after one question, and shows each run's answer. */
function StopDead({ rows }: { rows: SlotRow[] }) {
  const [asking, setAsking] = useState(false);
  const [running, setRunning] = useState(false);
  const [answers, setAnswers] = useState<Answer[]>([]);
  const send = async () => {
    setAsking(false);
    setRunning(true);
    setAnswers([]);
    for (const row of rows) {
      const label = `${row.project} #${parseRun(row.run.run)?.issue ?? row.run.run}`;
      let answer: Answer;
      try {
        answer = { run: row.run.run, label, text: await stopRun(row.run.run), error: false };
      } catch (e) {
        answer = { run: row.run.run, label, text: e instanceof Error ? e.message : "The stop was not sent.", error: true };
      }
      setAnswers((all) => [...all, answer]);
    }
    setRunning(false);
  };
  const label = rows.length === 1 ? "Stop 1 dead run" : `Stop ${rows.length} dead runs`;
  return (
    <div className="mt-2 flex flex-wrap items-center gap-2 text-xs">
      {rows.length === 0 ? null : asking ? (
        <>
          <span className="text-amber-200">{label}? Each goes stuck on its holder&apos;s next pass.</span>
          <button type="button" onClick={() => setAsking(false)} className={button}>
            Cancel
          </button>
          <button type="button" onClick={() => void send()} className={dangerButton}>
            Stop the dead runs
          </button>
        </>
      ) : (
        <button type="button" disabled={running} onClick={() => setAsking(true)} className={button}>
          {label}
        </button>
      )}
      {answers.length > 0 && (
        <ul aria-label="Stop answers" className="w-full space-y-0.5">
          {answers.map((a) => (
            <li key={a.run} role={a.error ? "alert" : undefined} className={a.error ? "text-red-400" : "text-emerald-300"}>
              {a.label}: {a.text}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** Every run that holds a run or gate slot, with its newest session's state; a run whose session is dead is marked, and can be stopped from here. */
export function Slots({ rows, name }: { rows: SlotRow[]; name: (id: string) => string }) {
  const deadBuilding = rows.filter((r) => r.dead && r.run.step === "building");
  return (
    <section aria-label="Slots" className="mt-5 rounded-lg border border-neutral-800 p-3">
      <h2 className="font-medium text-neutral-100">Slots</h2>
      {rows.length === 0 ? (
        <p className="mt-2 text-sm text-neutral-500">No slots held</p>
      ) : (
        <ul aria-label="Slot holders" className="mt-2 space-y-1.5 text-sm text-neutral-300">
          {rows.map((row) => {
            const parts = parseRun(row.run.run);
            return (
              <li key={row.run.run} className="rounded-md border border-neutral-800 bg-neutral-950 px-2 py-1.5">
                <p>
                  <span className="text-neutral-500">{row.project}</span>{" "}
                  {parts ? (
                    <a href={issueUrl(parts)} target="_blank" rel="noreferrer" className="text-sky-300 hover:underline">
                      #{parts.issue}
                    </a>
                  ) : (
                    row.run.run
                  )}{" "}
                  {row.run.title}
                  {row.dead && <span className="ml-2 rounded-full border border-red-400/40 px-1.5 text-[0.6875rem] text-red-300">dead</span>}
                </p>
                <p className="mt-0.5 flex flex-wrap gap-x-2 text-xs text-neutral-400">
                  <span className="text-sky-300">{row.run.step}</span>
                  {row.run.host ? <span>{integrationOf(row.run.host.kind)?.label ?? row.run.host.kind}</span> : <span>{name(row.run.machine)}</span>}
                  <span>{row.run.minutes_used} min</span>
                  <span>{stateText(row)}</span>
                  {row.run.holds_slot === true && <span>run slot</span>}
                  {row.run.holds_gate === true && <span>gate slot</span>}
                </p>
                {row.run.step === "building" && parts && (
                  <div className="mt-1 text-xs">
                    <Stop run={row.run.run} issue={parts.issue} />
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      )}
      <StopDead rows={deadBuilding} />
    </section>
  );
}
