import { antigravityAccounts, antigravityOn, codexOn, groupAccounts, installsClis, isKey, MACHINE_LOGIN, olderForAntigravity, payLabel, usesGateway, type Identity } from "./accounts";
import { cellState, startAccount, type CellState } from "./accountMatrix";
import type { AnyRecord } from "./api";
import type { FleetState, MachineView } from "./fleet";
import { ANTIGRAVITY_ACCOUNTS_OPEN } from "./generated/limits";
import type { AccountRecord, AccountSettings, AgentHeld, IdentityKey } from "./generated/wire";

export const stateWords: Record<CellState, string> = {
  first: "First choice",
  not_in_use: "Not in use",
  sign_in: "Sign in",
  signed_out: "Signed out",
  at_limit: "At limit",
  failed: "Failed",
  unknown: "Not known yet",
  not_installed: "Not installed",
};

export type TableProvider = "claude" | "codex" | "antigravity";

export interface AccountCell {
  machine: MachineView;
  state: CellState;
  label: string;
  title: string;
  dim: boolean;
  offline: boolean;
  record?: AccountRecord;
}

export interface TableRow {
  key: string;
  provider: TableProvider;
  identity?: Identity;
  record?: AccountRecord;
  name: string;
  second?: string;
  cells: AccountCell[];
}

export interface FleetFacts {
  state: FleetState;
  machines: MachineView[];
  here: string | undefined;
  shown: AccountSettings | undefined;
}

export function columnsOf(machines: MachineView[]): MachineView[] {
  const listed = machines.filter((m) => m.listed);
  return listed.length > 0 ? listed : machines;
}

const throughGateway = (machine: string) => `Claude sessions on ${machine} run through its gateway, not on an account here.`;

function cell(name: string, machine: MachineView, state: CellState, why: string | undefined, record?: AccountRecord, said = stateWords[state]): AccountCell {
  const offline = machine.status === "offline";
  const label = `${name} on ${machine.name}: ${said}`;
  return { machine, state, label, title: [label, offline ? `${machine.name} is offline. This is its last report.` : undefined, why].filter(Boolean).join(". ").replaceAll("..", "."), dim: offline || why !== undefined || state === "unknown", offline, ...(record && { record }) };
}

export function secondLine(identity: Identity): string | undefined {
  return isKey(identity.kind) ? payLabel(identity.kind) : identity.plan;
}

export function accountRows({ state, machines, here, shown }: FleetFacts, provider: "claude" | "codex"): { enabled: TableRow[]; disabled: Identity[] } {
  const { enabled, disabled } = groupAccounts(state.accounts, shown, (id) => machines.find((m) => m.id === id)?.name ?? id, provider);
  const columns = columnsOf(machines).map((machine) => {
    const gateway = provider === "claude" && usesGateway(state.held[machine.id]?.gateway?.url);
    return {
      machine,
      gateway: gateway ? throughGateway(machine.name) : undefined,
      chosen: gateway ? undefined : startAccount(state.accounts, shown, machine.id, provider),
      missing: provider === "codex" && codexOn(state, here, machine.id) === "missing" && !installsClis(state, here, machine.id),
    };
  });
  return {
    disabled,
    enabled: enabled.map((identity) => ({
      key: identity.identity,
      provider,
      identity,
      name: identity.email,
      second: secondLine(identity),
      cells: columns.map(({ machine, gateway, chosen, missing }) => {
        const record = identity.signins.find((s) => s.machine === machine.id)?.record;
        return cell(identity.email, machine, cellState(record, chosen, missing), gateway, record);
      }),
    })),
  };
}

export interface AgyMachine {
  machine: MachineView;
  agent: AgentHeld | "missing" | undefined;
  installs: boolean;
  older: boolean;
}

export function antigravityMachines({ state, machines, here }: Omit<FleetFacts, "shown">): AgyMachine[] {
  return machines.map((machine) => {
    const on = antigravityOn(state, here, machine.id);
    const installs = on === "missing" && installsClis(state, here, machine.id);
    const held = state.held[machine.id]?.agents?.find((agent) => agent.provider === "antigravity");
    return { machine, agent: held ?? (typeof on === "object" ? on : on === "missing" ? "missing" : undefined), installs, older: on === "older" };
  });
}

export const GOOGLE_ACCOUNT = "Google account";

function antigravityState({ agent, installs }: AgyMachine): CellState {
  if (agent === undefined) return "unknown";
  if (agent === "missing") return installs ? "sign_in" : "not_installed";
  if (agent.signed_in === undefined) return "unknown";
  return agent.signed_in ? "first" : "sign_in";
}

function addedRow(record: AccountRecord, columns: AgyMachine[]): TableRow {
  const state = record.status === "ready" ? "first" : record.status;
  return {
    key: record.id,
    provider: "antigravity",
    record,
    name: record.email,
    cells: columns.map(({ machine }) =>
      machine.id === record.owner ? cell(record.email, machine, state, undefined, record, state === "first" ? "Signed in" : undefined) : cell(record.email, machine, "not_installed", undefined, undefined, "Not added here"),
    ),
  };
}

export function antigravityRows(facts: Omit<FleetFacts, "shown">): TableRow[] {
  const columns = antigravityMachines({ ...facts, machines: columnsOf(facts.machines) });
  const name = ANTIGRAVITY_ACCOUNTS_OPEN ? MACHINE_LOGIN : GOOGLE_ACCOUNT;
  const own: TableRow = {
    key: "antigravity",
    provider: "antigravity",
    name,
    cells: columns.map((on) => {
      const state = antigravityState(on);
      return cell(name, on.machine, state, on.older ? olderForAntigravity(on.machine.name) : undefined, undefined, ANTIGRAVITY_ACCOUNTS_OPEN && state === "first" ? "Signed in" : undefined);
    }),
  };
  const added = columns.flatMap(({ machine, agent }) => antigravityAccounts(facts.state.accounts, agent === "missing" ? undefined : agent, machine.id));
  return [own, ...added.map((record) => addedRow(record, columns))];
}

export function terminalOfSession(records: AnyRecord[], machine: string, session: string): string | undefined {
  for (const record of records) {
    if (record.kind === "session" && !record.deleted && record.owner === machine && record.body.id === session) return record.body.terminal;
  }
  return undefined;
}

export function lastTerminalOn(records: AnyRecord[], machine: string, identity: IdentityKey): string | undefined {
  let last: { version: number; terminal: string } | undefined;
  for (const record of records) {
    if (record.kind !== "session" || record.deleted || record.owner !== machine || record.body.account?.identity !== identity) continue;
    if (!last || record.version > last.version) last = { version: record.version, terminal: record.body.terminal };
  }
  return last?.terminal;
}

export type Problem = { text: string; tone: "warn" | "err"; action?: { kind: "sign_in" } | { kind: "retry"; terminal: string } };

export function problemOf(records: AnyRecord[], row: TableRow, { record, machine }: AccountCell): Problem | undefined {
  const identity = row.identity;
  if (row.record && record?.status === "signed_out") return { text: `Signed out on ${machine.name}.`, tone: "err", action: { kind: "sign_in" } };
  if (!identity || !record) return undefined;
  if (record.status === "signed_out") return { text: `Signed out on ${machine.name}.`, tone: "err", ...(!isKey(identity.kind) && { action: { kind: "sign_in" } }) };
  if (record.status === "at_limit") {
    const terminal = record.at_limit && terminalOfSession(records, machine.id, record.at_limit.session);
    const during = record.at_limit?.name ? ` during session ${record.at_limit.name}` : "";
    return { text: `Hit its usage limit on ${machine.name}${during}. Starts on ${machine.name} stop until a model turn completes.`, tone: "warn", ...(terminal && { action: { kind: "retry", terminal } }) };
  }
  if (record.status !== "failed") return undefined;
  if (row.provider === "codex" && !isKey(identity.kind)) return { text: `Failed on ${machine.name}.`, tone: "err", action: { kind: "sign_in" } };
  const terminal = lastTerminalOn(records, machine.id, identity.identity);
  return { text: `Failed on ${machine.name}.`, tone: "err", ...(terminal && { action: { kind: "retry", terminal } }) };
}
