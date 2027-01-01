import { groupAccounts } from "./accounts";
import type { AccountRecord, AccountSettings, Provider } from "./generated/wire";

export type CellState = "first" | "not_in_use" | "sign_in" | "signed_out" | "at_limit" | "failed" | "unknown" | "not_installed";

export function startAccount(records: AccountRecord[] | undefined, settings: AccountSettings | undefined, machine: string, provider: Provider): AccountRecord | undefined {
  return groupAccounts(records, settings, undefined, provider)
    .enabled.flatMap((identity) => identity.signins)
    .find((signin) => signin.machine === machine && signin.record.kind !== "unknown")?.record;
}

export function firstChoice(records: AccountRecord[] | undefined, settings: AccountSettings | undefined, machine: string, provider: Provider): AccountRecord | undefined {
  const chosen = startAccount(records, settings, machine, provider);
  return chosen?.status === "ready" ? chosen : undefined;
}

export function cellState(record: AccountRecord | undefined, chosen: AccountRecord | undefined, missing: boolean): CellState {
  if (record === undefined) return missing ? "not_installed" : "sign_in";
  if (record.status !== "ready") return record.status;
  return record === chosen ? "first" : "not_in_use";
}
