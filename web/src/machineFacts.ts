import { antigravityOn, codexOn, grokAccounts, grokOn, groupAccounts, installsClis, providerLabel, type Identity, type SessionProvider } from "./accounts";
import type { AnyRecord, MachineSample } from "./api";
import type { FleetState, MachineView } from "./fleet";
import { ANTIGRAVITY_OPEN, CODEX_OPEN, GROK_OPEN } from "./generated/limits";
import type { AccountStatus } from "./generated/wire";
import { isPaused } from "./machineApi";

export function newestSample(records: AnyRecord[], machine: string): MachineSample | undefined {
  let newest: Extract<AnyRecord, { kind: "machine_sample" }> | undefined;
  for (const record of records) {
    if (record.kind !== "machine_sample" || record.deleted || record.owner !== machine) continue;
    if (!newest || record.version > newest.version) newest = record;
  }
  return newest?.body;
}

export function standing(machine: MachineView): { word: string; dot: string } {
  if (machine.status === "offline") return { word: "Offline", dot: "bg-(--set-err)" };
  if (isPaused(machine)) return { word: machine.acting ? "Coordinator, paused" : "Paused", dot: "bg-(--set-warn)" };
  if (machine.status === "unknown") return { word: "Unknown", dot: "bg-(--set-dim)" };
  return { word: machine.acting ? "Coordinator" : "Online", dot: "bg-(--set-ok)" };
}

export function ordinal(n: number): string {
  const tens = n % 100;
  const suffix = tens >= 11 && tens <= 13 ? "th" : (["th", "st", "nd", "rd"][n % 10] ?? "th");
  return `${n}${suffix}`;
}

export interface MachineProvider {
  provider: SessionProvider;
  label: string;
  account: string;
  signedIn: boolean;
  word: string;
  dot: string;
  missing: boolean;
  older: boolean;
  again: { identity: string; email: string }[];
}

const DIM = "bg-(--set-dim)";

const accountWords: Record<AccountStatus, { word: string; dot: string }> = {
  ready: { word: "Signed in", dot: "bg-(--set-ok)" },
  at_limit: { word: "At limit", dot: "bg-(--set-warn)" },
  signed_out: { word: "Signed out", dot: DIM },
  failed: { word: "Failed", dot: "bg-(--set-err)" },
  unknown: { word: "Not known yet", dot: DIM },
};

const best: AccountStatus[] = ["ready", "at_limit", "unknown", "failed", "signed_out"];

type Row = Omit<MachineProvider, "provider" | "label">;

function ofAccounts(accounts: { identity: string; email: string; name: string; status: AccountStatus }[], on: "missing" | "older" | "here"): Row {
  const status = best.find((s) => accounts.some((a) => a.status === s));
  const missing = on === "missing";
  const says = status !== undefined ? accountWords[status] : { word: missing ? "Not installed" : "No account", dot: DIM };
  return {
    ...says,
    account: [...new Set(accounts.map((a) => a.name))].join(", "),
    signedIn: status === "ready" || status === "at_limit",
    missing,
    older: on === "older",
    again: accounts.filter((a) => a.status === "signed_out" || a.status === "failed").map(({ identity, email }) => ({ identity, email })),
  };
}

const place = (on: unknown) => (on === "missing" || on === "older" ? on : "here");

export function machineProviders(state: FleetState, here: string | undefined, machine: string): MachineProvider[] {
  const own = (state.accounts ?? []).filter((a) => a.owner === machine);
  const enabled = (provider: "claude" | "codex") =>
    groupAccounts(own, state.settings.accounts, undefined, provider).enabled.map((i: Identity) => ({
      identity: i.identity,
      email: i.email,
      name: provider === "claude" ? (i.plan ?? i.email) : i.email,
      status: i.signins[0].record.status,
    }));
  const rows: MachineProvider[] = [{ provider: "claude", label: providerLabel("claude"), ...ofAccounts(enabled("claude"), "here") }];
  if (CODEX_OPEN.sessions) rows.push({ provider: "codex", label: providerLabel("codex"), ...ofAccounts(enabled("codex"), place(codexOn(state, here, machine))) });
  if (ANTIGRAVITY_OPEN) {
    const on = antigravityOn(state, here, machine);
    const agent = typeof on === "object" ? on : undefined;
    const signedIn = agent?.signed_in === true;
    const missing = on === "missing";
    const says = missing ? "Not installed" : agent?.signed_in === undefined ? "Not known yet" : signedIn ? "Signed in" : "Signed out";
    rows.push({ provider: "antigravity", label: providerLabel("antigravity"), account: "Google account", signedIn, word: says, dot: signedIn ? "bg-(--set-ok)" : DIM, missing, older: on === "older" || (missing && !installsClis(state, here, machine)), again: [] });
  }
  if (GROK_OPEN) {
    const accounts = grokAccounts(state.accounts, machine).map((a) => ({ identity: a.identity, email: a.email, name: a.email, status: a.status }));
    rows.push({ provider: "grok", label: providerLabel("grok"), ...ofAccounts(accounts, place(grokOn(state, here, machine))) });
  }
  return rows;
}
