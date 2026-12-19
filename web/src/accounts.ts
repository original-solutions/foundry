import { post, refused } from "./api";
import { EFFORTS, KNOWN_MODELS } from "./generated/limits";
import type { AccountRecord, AccountSettings, AccountStatus, IdentityKey, Plan, SessionDefaults } from "./generated/wire";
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

export const planName = (plan: Plan | undefined) => capitalised(plan?.subscription);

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

export const startEffort = (effort: string) => (EFFORTS.includes(effort) ? effort : "high");

export const providerLabel = (provider: string) => (provider === "claude" ? "Claude" : provider);

export { EFFORTS, KNOWN_MODELS };

export type AccountAction = "disable" | "enable" | "remove";

export function fullOrder(settings: AccountSettings | undefined, shown: IdentityKey[]): IdentityKey[] {
  const order = settings?.providers?.claude?.order ?? [];
  return [...order, ...shown.filter((key) => !order.includes(key))];
}

export function moved(order: IdentityKey[], from: IdentityKey, to: IdentityKey): IdentityKey[] | undefined {
  const at = order.indexOf(to);
  if (from === to || at === -1 || !order.includes(from)) return undefined;
  const next = order.filter((key) => key !== from);
  next.splice(at, 0, from);
  return next;
}

export function withOrder(settings: AccountSettings | undefined, order: IdentityKey[]): AccountSettings {
  const claude = settings?.providers?.claude ?? {};
  return { ...settings, providers: { ...settings?.providers, claude: { ...claude, order } } };
}

export function withAction(settings: AccountSettings | undefined, action: AccountAction, identity: IdentityKey): AccountSettings {
  const claude = settings?.providers?.claude ?? {};
  const disabled = (claude.disabled ?? []).filter((key) => key !== identity);
  const removed = claude.removed ?? [];
  const next =
    action === "disable"
      ? { ...claude, disabled: [...disabled, identity] }
      : action === "enable"
        ? { ...claude, disabled }
        : { ...claude, disabled, removed: removed.includes(identity) ? removed : [...removed, identity] };
  return { ...settings, providers: { ...settings?.providers, claude: next } };
}

export const withDefaults = (settings: AccountSettings | undefined, defaults: SessionDefaults): AccountSettings => ({ ...settings, defaults });

async function send(path: string, body: unknown): Promise<void> {
  await answer(path, body);
}

export const saveOrder = (order: IdentityKey[]) => send("/api/accounts/order", { provider: "claude", order });

export const sendAction = (action: AccountAction, identity: IdentityKey) => send(`/api/accounts/${action}`, { provider: "claude", identity });

export const saveDefaults = (defaults: SessionDefaults) => send("/api/accounts/defaults", defaults);

export interface SignInStarted {
  sign_in: string;
  terminal: string;
}

export type SignInOutcome = { state: "pending" } | { state: "signed_in"; email: string; plan?: Plan } | { state: "duplicate"; email: string } | { state: "failed"; reason: string };

const signInPath = (machine: string) => `/api/machines/${encodeURIComponent(machine)}/accounts/sign-in`;

async function answer<T>(path: string, body?: unknown): Promise<T> {
  const { status, json } = await post(path, body);
  if (status < 200 || status >= 300) throw refused(status, json);
  return json as T;
}

export const startSignIn = (machine: string) => answer<SignInStarted>(signInPath(machine), { provider: "claude" });

export const signInOutcome = (machine: string, signIn: string) => answer<SignInOutcome>(`${signInPath(machine)}/${encodeURIComponent(signIn)}`);

export const words: Record<AccountStatus, string> = {
  ready: "Ready",
  at_limit: "At limit",
  signed_out: "Signed out",
  failed: "Failed",
  unknown: "Unknown",
};

export const dots: Record<AccountStatus, string> = {
  ready: "bg-(--set-ok)",
  at_limit: "bg-(--set-warn)",
  signed_out: "bg-(--set-err)",
  failed: "bg-(--set-err)",
  unknown: "bg-(--set-dim)",
};

export const tones: Record<AccountStatus, string> = {
  ready: "text-(--set-muted)",
  at_limit: "text-(--set-warn)",
  signed_out: "text-(--set-err)",
  failed: "text-(--set-err)",
  unknown: "text-(--set-muted)",
};
