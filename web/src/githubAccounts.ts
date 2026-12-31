import type { Capabilities, MachineHeld } from "./api";
import { rankedMachines, type MachineView } from "./fleet";
import { machineAccess } from "./machineAccess";
import { heldSpelling } from "./MachineKept";
import { loginKey } from "./projectApi";

export type Held = Record<string, MachineHeld>;
export type Lock = "Offline" | "Update needed";
interface Unsaved {
  kind: "failed" | "unconfirmed";
  text: string;
  login: string;
}
interface Storing {
  kind: "storing";
  held: string[];
  arrived: string[];
  complete: boolean;
}
export type Outcome = Storing | { kind: "saved"; seen: boolean } | (Unsaved & { held: boolean; awaited: string[] });
export type Answer = { kind: "saved" } | (Unsaved & { accepted: string[] });
export interface Login {
  login: string;
  isDefault: boolean;
}

export interface Transfer extends Login {
  outcomes: Record<string, Outcome>;
  run: string[];
  skipped: boolean;
}
export type Transfers = ReadonlyMap<string, Transfer>;

export interface Target {
  id: string;
  name: string;
  lock?: Lock;
}

export interface Account extends Login {
  key: string;
}

export function spellings(held: MachineHeld | undefined, { login, isDefault }: Login): string[] {
  const own = held?.default ?? "";
  if (loginKey(own) !== loginKey(login)) return [heldSpelling(held?.logins ?? [], null, login) ?? login];
  return isDefault && own !== login ? [login, own] : [own];
}
export function copies(held: MachineHeld | undefined, account: Login): string[] {
  const same = (held?.logins ?? []).filter((login) => loginKey(login) === loginKey(account.login));
  return [...new Set([...spellings(held, account), ...same])];
}
export const holds = (held: MachineHeld | undefined, account: Login) => held !== undefined && spellings(held, account).every((login) => held.logins.includes(login));

export function targetsOf(machines: MachineView[], capabilities: Record<string, Capabilities>, here: string | undefined): Target[] {
  return rankedMachines(machines).map((machine) => {
    const kept = machineAccess(machine, capabilities, here).kept;
    const offline = kept.reason === "offline" || (machine.id !== here && machine.status === "offline");
    return { id: machine.id, name: machine.name, lock: offline ? "Offline" : kept.editable ? undefined : "Update needed" };
  });
}

export function accountsOf(targets: Target[], held: Held, fallback: string, added: ReadonlyMap<string, string>): Account[] {
  const spelling = new Map<string, string>();
  const defaultKey = loginKey(fallback);
  if (defaultKey !== "") spelling.set(defaultKey, fallback.trim());
  const reported = targets.flatMap((target) => held[target.id]?.logins ?? []);
  for (const login of [...reported, ...added.values()]) if (!spelling.has(loginKey(login))) spelling.set(loginKey(login), login);
  return [...spelling]
    .map(([key, login]) => ({ key, login, isDefault: key === defaultKey }))
    .sort((a, b) => Number(b.isDefault) - Number(a.isDefault) || a.key.localeCompare(b.key));
}

function reported(outcome: Outcome, now: MachineHeld | undefined, account: Login): Outcome | undefined {
  const has = holds(now, account);
  const logins = now?.logins ?? [];
  if (outcome.kind === "storing") return { ...outcome, arrived: [...outcome.arrived, ...logins.filter((login) => !outcome.held.includes(login))], complete: outcome.complete || has };
  if (outcome.kind === "saved") return has ? { ...outcome, seen: true } : outcome.seen ? undefined : outcome;
  const shown = logins.includes(outcome.login);
  if (shown && !outcome.held) return undefined;
  const awaited = outcome.awaited.filter((login) => !logins.includes(login));
  if (outcome.kind === "unconfirmed" && awaited.length === outcome.awaited.length) return undefined;
  return { ...outcome, held: shown, awaited };
}

const sameHeld = (a: MachineHeld | undefined, b: MachineHeld | undefined) => a === b || JSON.stringify(a) === JSON.stringify(b);

export function afterReport(transfers: Transfers, was: Held, now: Held): Transfers {
  return new Map(
    [...transfers].map(([key, transfer]) => {
      const outcomes: Record<string, Outcome> = {};
      for (const [id, outcome] of Object.entries(transfer.outcomes)) {
        const next = sameHeld(was[id], now[id]) ? outcome : reported(outcome, now[id], transfer);
        if (next) outcomes[id] = next;
      }
      return [key, { ...transfer, outcomes }];
    }),
  );
}

export function begin(transfers: Transfers, { login, isDefault }: Login, run: string[], skipped: boolean): Transfers {
  const key = loginKey(login);
  const outcomes = { ...transfers.get(key)?.outcomes };
  for (const id of run) delete outcomes[id];
  return new Map(transfers).set(key, { login, isDefault, outcomes, run, skipped });
}

export function storing(transfers: Transfers, key: string, id: string, held: Held): Transfers {
  const transfer = transfers.get(key);
  return withOutcome(transfers, key, id, { kind: "storing", held: held[id]?.logins ?? [], arrived: [], complete: transfer !== undefined && holds(held[id], transfer) });
}

export function settle(transfers: Transfers, key: string, id: string, answer: Answer): Transfers {
  const before = transfers.get(key)?.outcomes[id];
  const { held, arrived, complete }: Omit<Storing, "kind"> = before?.kind === "storing" ? before : { held: [], arrived: [], complete: false };
  if (answer.kind === "saved") return withOutcome(transfers, key, id, { kind: "saved", seen: complete });
  const { kind, text, login, accepted } = answer;
  if (kind === "unconfirmed" && arrived.includes(login)) return withOutcome(transfers, key, id, undefined);
  const known = [...held, ...arrived];
  return withOutcome(transfers, key, id, { kind, text, login, held: known.includes(login), awaited: accepted.filter((one) => !known.includes(one)) });
}

function withOutcome(transfers: Transfers, key: string, id: string, outcome: Outcome | undefined): Transfers {
  const transfer = transfers.get(key);
  if (!transfer) return transfers;
  const outcomes = { ...transfer.outcomes };
  if (outcome) outcomes[id] = outcome;
  else delete outcomes[id];
  return new Map(transfers).set(key, { ...transfer, outcomes });
}
