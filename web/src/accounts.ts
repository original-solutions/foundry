import type { AccountRecord, AccountSettings, SessionDefaults } from "./generated/wire";
import { plural } from "./labels";

export interface SignIn {
  machine: string;
  name: string;
  record: AccountRecord;
}

export interface Identity {
  identity: string;
  email: string;
  plan: string | undefined;
  signins: SignIn[];
}

export interface AccountGroups {
  enabled: Identity[];
  disabled: Identity[];
}

const capitalised = (text: string | undefined) => (text ? text.charAt(0).toUpperCase() + text.slice(1) : undefined);

export function groupAccounts(records: AccountRecord[] | undefined, settings: AccountSettings | undefined, nameOf: (machine: string) => string = (m) => m): AccountGroups {
  const shared = settings?.providers?.claude ?? {};
  const removed = new Set(shared.removed ?? []);
  const disabled = new Set(shared.disabled ?? []);
  const by = new Map<string, Identity>();
  for (const record of records ?? []) {
    if (record.provider !== "claude" || record.removed || removed.has(record.identity)) continue;
    const identity = by.get(record.identity) ?? { identity: record.identity, email: record.email, plan: capitalised(record.plan?.subscription), signins: [] };
    identity.plan ??= capitalised(record.plan?.subscription);
    identity.signins.push({ machine: record.owner, name: nameOf(record.owner), record });
    by.set(record.identity, identity);
  }
  for (const identity of by.values()) identity.signins.sort((a, b) => a.name.localeCompare(b.name) || a.machine.localeCompare(b.machine));
  const order = shared.order ?? [];
  const rank = (key: string) => {
    const at = order.indexOf(key);
    return at === -1 ? order.length : at;
  };
  const all = [...by.values()].sort((a, b) => rank(a.identity) - rank(b.identity));
  return { enabled: all.filter((i) => !disabled.has(i.identity)), disabled: all.filter((i) => disabled.has(i.identity)) };
}

export function accountsSummary(records: AccountRecord[] | undefined, settings: AccountSettings | undefined): string {
  const { enabled } = groupAccounts(records, settings);
  if (enabled.length === 0) return "None";
  const atLimit = enabled.filter((i) => i.signins.some((s) => s.record.status === "at_limit")).length;
  const line = `Claude · ${plural(enabled.length, "account")}`;
  return atLimit > 0 ? `${line} · ${atLimit} at limit` : line;
}

export function sessionDefaults(settings: AccountSettings | undefined): SessionDefaults {
  return settings?.defaults ?? { provider: "claude", model: "opus", effort: "high" };
}

export const providerLabel = (provider: string) => (provider === "claude" ? "Claude" : provider);
