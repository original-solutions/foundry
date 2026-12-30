import { useEffect, useState, useSyncExternalStore, type ReactNode } from "react";
import { agentLabel } from "./accounts";
import { updateCli, type CliUpdate, type MachineHeld } from "./api";
import { mayHaveRunBetween } from "./cliRuns";
import { waitingCliUpdates, type MachineView } from "./fleet";
import { createListeners } from "./listeners";
import { button, primaryButton } from "./Modal";
import { callSays, outcomeOf, type SentCall } from "./sentCall";
import { Section } from "./SettingsRow";

type Held = Record<string, MachineHeld>;

interface Sent {
  turn: number;
  machine: string;
  before: CliUpdate;
  call: SentCall;
  sentOn: MachineHeld;
  moved: boolean;
  gone: boolean;
}

interface CliRow {
  key: string;
  machine: MachineView;
  update: CliUpdate;
  gone: boolean;
  offline: boolean;
  sent: Sent | undefined;
}

let sents: Record<string, Sent> = {};
let turns = 0;
export const UNSEEN_FOR = 15_000;
const { subscribe, tell } = createListeners();
function change(next: Record<string, Sent>) {
  sents = next;
  tell();
}
const read = () => sents;
function amend(key: string, turn: number, part: Partial<Sent>) {
  if (sents[key]?.turn === turn) change({ ...sents, [key]: { ...sents[key], ...part } });
}

export function forgetCliUpdates() {
  change({});
}

const keyOf = (machine: string, provider: string) => `${machine} ${provider}`;

const entryOf = (record: MachineHeld | undefined, provider: string) => record?.cli_updates?.find((u) => u.provider === provider);

const sameVersions = (a: CliUpdate, b: CliUpdate) => a.installed === b.installed && a.latest === b.latest;

const same = (a: CliUpdate, b: CliUpdate) => sameVersions(a, b) && !!a.running === !!b.running && a.failed === b.failed;

const started = ({ call }: Pick<Sent, "call">) => call.kind === "answered" && call.status === 202;

function observe(sent: Sent, record: MachineHeld | undefined): Sent {
  if (!record) return sent;
  const entry = entryOf(record, sent.before.provider);
  const gone = !entry;
  const failedUnseen = started(sent) && entry?.failed !== undefined && mayHaveRunBetween(sent.sentOn, record, entry.provider);
  const moved = sent.moved || !entry || !same(entry, sent.before) || failedUnseen;
  return gone === sent.gone && moved === sent.moved ? sent : { ...sent, gone, moved };
}

function rowsOf(machines: readonly MachineView[], held: Held, all: Record<string, Sent>): CliRow[] {
  return machines
    .filter((m) => m.listed)
    .flatMap((machine) => {
      const offline = machine.status === "offline";
      const waiting = waitingCliUpdates([machine], held).map(({ update }) => ({ update, gone: false }));
      const left = Object.values(all)
        .filter((s) => s.machine === machine.id && !waiting.some((w) => w.update.provider === s.before.provider))
        .map((s) => ({ update: s.before, gone: held[machine.id] !== undefined }));
      return [...waiting, ...left].map(({ update, gone }) => {
        const key = keyOf(machine.id, update.provider);
        const sent = all[key];
        return { key, machine, update, gone, offline, sent: sent && observe(sent, held[machine.id]) };
      });
    });
}

export function useCliRows(machines: readonly MachineView[], held: Held): CliRow[] {
  return rowsOf(machines, held, useSyncExternalStore(subscribe, read));
}

function useWatchedRows(machines: readonly MachineView[], held: Held): CliRow[] {
  useEffect(() => {
    const shown = machines.map((m) => m.id);
    const next = Object.fromEntries(Object.entries(sents).map(([key, s]) => [key, shown.includes(s.machine) ? observe(s, held[s.machine]) : s]));
    if (Object.keys(next).some((key) => next[key] !== sents[key])) change(next);
  }, [machines, held]);
  useEffect(() => () => change(Object.fromEntries(Object.entries(sents).filter(([, s]) => !s.gone))), []);
  return useCliRows(machines, held);
}

const freshFailure = ({ update, sent }: CliRow) => (!sent || sent.moved ? update.failed : undefined);

function busy(row: CliRow): boolean {
  if (row.update.running) return true;
  if (freshFailure(row) !== undefined) return false;
  return !!row.sent && (row.sent.call.kind === "out" || (started(row.sent) && !row.sent.moved));
}

const sendable = (row: CliRow) => !row.gone && !row.offline && !busy(row);

function says(row: CliRow): { text: string; tone: string } | undefined {
  const { sent } = row;
  if (row.gone) return { text: "Up to date", tone: "text-emerald-300" };
  if (row.offline) return { text: "Offline", tone: "text-neutral-400" };
  if (row.update.running) return { text: "Updating…", tone: "text-sky-300" };
  const failure = freshFailure(row);
  if (failure !== undefined) return { text: failure, tone: "text-red-300" };
  if (!sent) return undefined;
  if (started(sent)) return sent.moved ? undefined : { text: "Updating…", tone: "text-sky-300" };
  if (sent.call.kind !== "out" && !sameVersions(row.update, sent.before)) return undefined;
  return callSays(sent.call);
}

function send(rows: CliRow[], held: Held) {
  const out = rows.map(({ key, machine, update }) => ({
    key,
    sent: { turn: ++turns, machine: machine.id, before: update, call: { kind: "out" }, sentOn: held[machine.id], moved: false, gone: false } satisfies Sent,
  }));
  change({ ...sents, ...Object.fromEntries(out.map(({ key, sent }) => [key, sent])) });
  for (const { key, sent } of out) {
    void outcomeOf(updateCli(sent.machine, sent.before.provider)).then((call) => {
      amend(key, sent.turn, { call });
      if (started({ call }) && sent.before.failed !== undefined) setTimeout(() => amend(key, sent.turn, { moved: true }), UNSEEN_FOR);
    });
  }
}

const nameOf = ({ machine, update }: CliRow) => `${machine.name} ${agentLabel(update.provider)}`;

const line = "flex flex-wrap items-center gap-x-3 gap-y-1 py-2";

function Words({ row }: { row: CliRow }) {
  const said = says(row);
  return (
    <>
      <span className="flex min-w-0 flex-1 gap-x-2 font-medium text-neutral-100">
        <span className="min-w-0 truncate">{row.machine.name}</span>
        <span className="shrink-0 font-normal text-neutral-300">{agentLabel(row.update.provider)}</span>
      </span>
      <span className="font-mono text-xs text-neutral-400">
        {row.update.installed} → {row.update.latest}
      </span>
      {said && <span className={`w-full text-xs wrap-anywhere ${said.tone}`}>{said.text}</span>}
    </>
  );
}

function Rows({ rows, children }: { rows: CliRow[]; children: (row: CliRow) => ReactNode }) {
  return rows.map((row) => (
    <li key={row.key} aria-label={nameOf(row)}>
      {children(row)}
    </li>
  ));
}

export function CliUpdates({ machines, held }: { machines: readonly MachineView[]; held: Held }) {
  const [unticked, setUnticked] = useState<Set<string>>(new Set());
  const rows = useWatchedRows(machines, held);
  const waiting = rows.filter((r) => !r.gone);
  const ticked = (row: CliRow) => !row.offline && !unticked.has(row.key);
  const picked = waiting.filter((r) => ticked(r) && sendable(r));

  const tick = (key: string, on: boolean) => {
    const next = new Set(unticked);
    if (on) next.delete(key);
    else next.add(key);
    setUnticked(next);
  };

  return (
    <Section title="Update agent CLIs" sub="Each CLI picked runs its own update command on its machine. Foundry does not restart, and running sessions keep going.">
      <ul aria-label="Agent CLIs with an update waiting" className="mt-3 flex flex-col gap-1">
        <Rows rows={rows}>
          {(row) =>
            row.gone ? (
              <div className={`${line} px-3`}>
                <Words row={row} />
              </div>
            ) : (
              <label className={`${line} rounded-md px-3 hover:bg-neutral-800/60`}>
                <input type="checkbox" aria-label={nameOf(row)} checked={ticked(row)} disabled={!sendable(row)} onChange={(event) => tick(row.key, event.target.checked)} />
                <Words row={row} />
              </label>
            )
          }
        </Rows>
        {waiting.length === 0 && <li className="px-3 py-2 text-xs text-neutral-500">Every agent CLI is up to date, as far as each machine has checked.</li>}
      </ul>
      {waiting.length > 0 && (
        <div className="mt-3 flex justify-end gap-2">
          <button type="button" className={primaryButton} disabled={picked.length === 0} onClick={() => send(picked, held)}>
            Update
          </button>
        </div>
      )}
    </Section>
  );
}

export function MachineCliUpdates({ machine, held }: { machine: MachineView; held: Held }) {
  const rows = useWatchedRows([machine], held);
  return (
    <ul aria-label="Agent CLIs with an update waiting" className="mt-2 flex flex-col gap-1">
      <Rows rows={rows}>
        {(row) => (
          <div className="flex items-center gap-3">
            <div className={`${line} min-w-0 flex-1`}>
              <Words row={row} />
            </div>
            {!row.gone && (
              <button type="button" aria-label={`Update ${agentLabel(row.update.provider)}`} className={button} disabled={!sendable(row)} onClick={() => send([row], held)}>
                Update
              </button>
            )}
          </div>
        )}
      </Rows>
    </ul>
  );
}
