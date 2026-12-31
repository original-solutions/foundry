import type { Capabilities, MachineHeld } from "./api";
import { rankedMachines, type MachineView } from "./fleet";
import { machineAccess } from "./machineAccess";

export type Held = Record<string, MachineHeld>;
export type Lock = "Offline" | "Update needed";
export type Outcome = { kind: "storing"; held: boolean; arrived: boolean } | { kind: "saved"; seen: boolean } | { kind: "failed" | "unconfirmed"; text: string };
export type Answer = { kind: "saved" } | { kind: "failed" | "unconfirmed"; text: string };
export interface Transfer {
  outcomes: Record<string, Outcome>;
  run: string[];
  skipped: boolean;
}
export type Transfers = Record<string, Transfer>;

export interface Target {
  id: string;
  name: string;
  lock?: Lock;
}

export interface Account {
  key: string;
  login: string;
  isDefault: boolean;
}

export const keyOf = (login: string) => login.trim().toLowerCase();

export const holds = (held: MachineHeld | undefined, key: string) => (held?.logins ?? []).some((login) => login.toLowerCase() === key);

export function targetsOf(machines: MachineView[], capabilities: Record<string, Capabilities>, here: string | undefined): Target[] {
  return rankedMachines(machines).map((machine) => {
    const kept = machineAccess(machine, capabilities, here).kept;
    const offline = kept.reason === "offline" || (machine.id !== here && machine.status === "offline");
    return { id: machine.id, name: machine.name, lock: offline ? "Offline" : kept.editable ? undefined : "Update needed" };
  });
}

export function accountsOf(targets: Target[], held: Held, fallback: string, added: Record<string, string>): Account[] {
  const spelling = new Map<string, string>();
  const defaultKey = keyOf(fallback);
  if (defaultKey !== "") spelling.set(defaultKey, fallback.trim());
  const reported = targets.flatMap((target) => held[target.id]?.logins ?? []);
  for (const login of [...reported, ...Object.values(added)]) if (!spelling.has(keyOf(login))) spelling.set(keyOf(login), login);
  return [...spelling]
    .map(([key, login]) => ({ key, login, isDefault: key === defaultKey }))
    .sort((a, b) => Number(b.isDefault) - Number(a.isDefault) || a.key.localeCompare(b.key));
}

function reported(outcome: Outcome, was: MachineHeld | undefined, now: MachineHeld | undefined, key: string): Outcome | undefined {
  const has = holds(now, key);
  if (outcome.kind === "storing") return { ...outcome, arrived: outcome.arrived || (has && !outcome.held) };
  if (outcome.kind === "saved") return has ? { ...outcome, seen: true } : outcome.seen ? undefined : outcome;
  if (outcome.kind === "failed") return has && !holds(was, key) ? undefined : outcome;
  return undefined;
}

export function afterReport(transfers: Transfers, was: Held, now: Held): Transfers {
  return Object.fromEntries(
    Object.entries(transfers).map(([key, transfer]) => {
      const outcomes: Record<string, Outcome> = {};
      for (const [id, outcome] of Object.entries(transfer.outcomes)) {
        const next = was[id] === now[id] ? outcome : reported(outcome, was[id], now[id], key);
        if (next) outcomes[id] = next;
      }
      return [key, { ...transfer, outcomes }];
    }),
  );
}

export function begin(transfers: Transfers, key: string, run: string[], skipped: boolean): Transfers {
  const outcomes = { ...transfers[key]?.outcomes };
  for (const id of run) delete outcomes[id];
  return { ...transfers, [key]: { outcomes, run, skipped } };
}

export function storing(transfers: Transfers, key: string, id: string, held: Held): Transfers {
  return withOutcome(transfers, key, id, { kind: "storing", held: holds(held[id], key), arrived: false });
}

export function settle(transfers: Transfers, key: string, id: string, answer: Answer): Transfers {
  const before = transfers[key]?.outcomes[id];
  const sent = before?.kind === "storing" ? before : { held: false, arrived: false };
  if (answer.kind === "saved") return withOutcome(transfers, key, id, { kind: "saved", seen: sent.held || sent.arrived });
  return withOutcome(transfers, key, id, answer.kind === "unconfirmed" && sent.arrived ? undefined : answer);
}

function withOutcome(transfers: Transfers, key: string, id: string, outcome: Outcome | undefined): Transfers {
  const transfer = transfers[key];
  if (!transfer) return transfers;
  const outcomes = { ...transfer.outcomes };
  if (outcome) outcomes[id] = outcome;
  else delete outcomes[id];
  return { ...transfers, [key]: { ...transfer, outcomes } };
}
