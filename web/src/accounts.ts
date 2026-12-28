import { post, refused, type MachineHeld } from "./api";
import { AGENT_PROVIDERS_SINCE, ANTIGRAVITY_OPEN, ANTIGRAVITY_SINCE, CODEX_OPEN, EFFORTS, INSTALL_CLI_SINCE, KNOWN_MODELS } from "./generated/limits";
import type { AccountKind, AccountRecord, AccountSettings, AccountStatus, AgentHeld, AgentHeldModel, IdentityKey, Plan, Provider, SessionDefaults } from "./generated/wire";
import { plural } from "./labels";
import { Unconfirmed } from "./machineSecrets";

export interface SignIn {
  machine: string;
  name: string;
  record: AccountRecord;
}

export interface Identity {
  identity: string;
  kind: AccountKind;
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

export const isKey = (kind: AccountKind) => kind === "api_key" || kind === "endpoint";

const outsideOrder = (a: Identity, b: Identity) => Number(isKey(a.kind)) - Number(isKey(b.kind)) || (a.identity < b.identity ? -1 : 1);

export function groupAccounts(records: AccountRecord[] | undefined, settings: AccountSettings | undefined, nameOf: (machine: string) => string = (m) => m, provider: Provider = "claude"): AccountGroups {
  const shared = settings?.providers?.[provider] ?? {};
  const removed = new Set(shared.removed ?? []);
  const disabled = new Set(shared.disabled ?? []);
  const by = new Map<string, Identity>();
  for (const record of records ?? []) {
    if (record.provider !== provider || record.removed || removed.has(record.identity)) continue;
    const identity = by.get(record.identity) ?? { identity: record.identity, kind: CODEX_OPEN.sessions ? (record.kind ?? "subscription") : "subscription", email: record.email, plan: capitalised(record.plan?.subscription), signins: [] };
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
  const all = [...by.values()].sort((a, b) => rank(a.identity) - rank(b.identity) || (CODEX_OPEN.sessions ? outsideOrder(a, b) : 0));
  return { enabled: all.filter((i) => !disabled.has(i.identity)), disabled: all.filter((i) => disabled.has(i.identity)) };
}

export function accountsSummary(records: AccountRecord[] | undefined, settings: AccountSettings | undefined): string {
  const providers: Provider[] = CODEX_OPEN.sessions ? ["claude", "codex"] : ["claude"];
  const used = providers.map((provider) => ({ provider, enabled: groupAccounts(records, settings, undefined, provider).enabled })).filter((p) => p.enabled.length > 0);
  if (used.length === 0) return "None";
  const enabled = used.flatMap((p) => p.enabled);
  const atLimit = enabled.filter((i) => i.signins.some((s) => s.record.status === "at_limit")).length;
  const line = `${used.map((p) => providerLabel(p.provider)).join(" and ")} · ${plural(enabled.length, "account")}`;
  return atLimit > 0 ? `${line} · ${atLimit} at limit` : line;
}

export function sessionDefaults(settings: AccountSettings | undefined): SessionDefaults {
  return settings?.defaults ?? { provider: "claude", model: "opus", effort: "high" };
}

export const startEffort = (effort: string) => (EFFORTS.includes(effort) ? effort : "high");

const providerNames: Record<string, string> = { claude: "Claude", codex: "Codex", antigravity: "Antigravity" };

export const providerLabel = (provider: string) => providerNames[provider] ?? provider;

const payLabels: Partial<Record<AccountKind, string>> = { subscription: "Subscription", api_key: "API key", endpoint: "Endpoint" };

export const payLabel = (kind: AccountKind): string | undefined => payLabels[kind];

export type SessionProvider = "claude" | "codex" | "antigravity";

export interface AgentFleet {
  synced: boolean;
  held: Record<string, MachineHeld>;
  protocol?: number;
  protocols?: Record<string, number>;
}

const protocolOf = (fleet: AgentFleet | undefined, here: string | undefined, machine: string) =>
  machine === here ? fleet?.protocol : fleet?.protocols?.[machine];

export function codexOn(fleet: AgentFleet | undefined, here: string | undefined, machine: string | undefined): AgentHeld | "missing" | undefined {
  if (!CODEX_OPEN.sessions || !fleet?.synced || machine === undefined) return undefined;
  const held = fleet.held[machine];
  const speaks = protocolOf(fleet, here, machine);
  if (held === undefined || speaks === undefined || speaks < AGENT_PROVIDERS_SINCE) return undefined;
  const codex = held.agents?.find((agent) => agent.provider === "codex");
  return codex ?? (held.unread_agents?.includes("codex") ? undefined : "missing");
}

export function antigravityOn(fleet: AgentFleet | undefined, here: string | undefined, machine: string | undefined): AgentHeld | "missing" | "older" | undefined {
  if (!ANTIGRAVITY_OPEN || !fleet?.synced || machine === undefined) return undefined;
  const held = fleet.held[machine];
  const speaks = protocolOf(fleet, here, machine);
  if (speaks === undefined) return undefined;
  if (speaks < ANTIGRAVITY_SINCE) return "older";
  if (held === undefined) return undefined;
  return held.agents?.find((agent) => agent.provider === "antigravity") ?? "missing";
}

export function installsClis(fleet: AgentFleet | undefined, here: string | undefined, machine: string): boolean {
  const speaks = protocolOf(fleet, here, machine);
  return speaks !== undefined && speaks >= INSTALL_CLI_SINCE;
}

export interface CodexPick {
  models: string[];
  efforts: readonly string[];
  model: string;
  effort?: string;
}

export function codexPick(reported: AgentHeldModel[] | undefined, model: string | undefined, effort: string | undefined): CodexPick {
  const entry = reported?.find((m) => m.model === model) ?? reported?.[0];
  const efforts = entry ? (entry.efforts ?? []).filter((e) => EFFORTS.includes(e)) : EFFORTS;
  return {
    models: (reported ?? []).map((m) => m.model),
    efforts,
    model: entry ? entry.model : (model ?? ""),
    effort: effort !== undefined && efforts.includes(effort) ? effort : undefined,
  };
}

export const CODEX_SKILLS = "Codex reads its own skills folder, not this machine's skills hub.";
export const ANTIGRAVITY_SKILLS = "Antigravity reads its own skills folder, not this machine's skills hub.";

export const notInstalled = (provider: SessionProvider, machine: string) => `${providerLabel(provider)} is not installed on ${machine}.`;

export const olderForAntigravity = (machine: string) => `${machine} runs an older Foundry, which cannot run Antigravity. Update it first.`;

export interface AgentsOn {
  agents: { codex?: AgentHeld; antigravity?: AgentHeld };
  offered: SessionProvider[];
  missing: string[];
}

export function agentsOn(fleet: AgentFleet | undefined, here: string | undefined, machine: string | undefined, name: string): AgentsOn {
  const on: AgentsOn = { agents: {}, offered: [], missing: [] };
  const found = { codex: codexOn(fleet, here, machine), antigravity: antigravityOn(fleet, here, machine) };
  for (const provider of ["codex", "antigravity"] as const) {
    const agent = found[provider];
    if (agent === "missing") on.missing.push(notInstalled(provider, name));
    else if (agent === "older") on.missing.push(olderForAntigravity(name));
    else if (agent !== undefined) {
      on.agents[provider] = agent;
      on.offered.push(provider);
    }
  }
  if (on.offered.length > 0) on.offered.unshift("claude");
  return on;
}

export const providerOn = ({ agents }: AgentsOn, wanted: SessionProvider): SessionProvider => (wanted === "claude" || agents[wanted] === undefined ? "claude" : wanted);

export const antigravityPick = (reported: AgentHeldModel[] | undefined, model: string | undefined): CodexPick => ({ ...codexPick(reported, model, undefined), efforts: [] });

export const antigravityPays = (machine: string) => `Google account on ${machine}`;

const ANTIGRAVITY_LEAST = "1.6.4";

function olderThan(version: string, least: string): boolean {
  const parts = version.split(".").map((part) => Number.parseInt(part, 10));
  if (Number.isNaN(parts[0])) return false;
  for (const [at, wanted] of least.split(".").map(Number).entries()) {
    const part = parts[at] || 0;
    if (part !== wanted) return part < wanted;
  }
  return false;
}

export interface AntigravityRefusal {
  words: string;
  signIn?: true;
}

export function antigravityRefusal(agent: AgentHeld, machine: string): AntigravityRefusal | undefined {
  if (agent.version !== undefined && olderThan(agent.version, ANTIGRAVITY_LEAST)) {
    return { words: `Antigravity CLI on ${machine} is ${agent.version}. Foundry needs ${ANTIGRAVITY_LEAST} or later. Run \`agy update\` there.` };
  }
  return agent.signed_in === false ? { words: `Antigravity is not signed in on ${machine}.`, signIn: true } : undefined;
}

export { EFFORTS, KNOWN_MODELS };

export type AccountAction = "disable" | "enable" | "remove";

export function fullOrder(settings: AccountSettings | undefined, shown: IdentityKey[], provider: Provider = "claude"): IdentityKey[] {
  const order = settings?.providers?.[provider]?.order ?? [];
  return [...order, ...shown.filter((key) => !order.includes(key))];
}

export function moved(order: IdentityKey[], from: IdentityKey, to: IdentityKey): IdentityKey[] | undefined {
  const at = order.indexOf(to);
  if (from === to || at === -1 || !order.includes(from)) return undefined;
  const next = order.filter((key) => key !== from);
  next.splice(at, 0, from);
  return next;
}

export function withOrder(settings: AccountSettings | undefined, order: IdentityKey[], provider: Provider = "claude"): AccountSettings {
  const shared = settings?.providers?.[provider] ?? {};
  return { ...settings, providers: { ...settings?.providers, [provider]: { ...shared, order } } };
}

export function withAction(settings: AccountSettings | undefined, action: AccountAction, identity: IdentityKey, provider: Provider = "claude"): AccountSettings {
  const shared = settings?.providers?.[provider] ?? {};
  const disabled = (shared.disabled ?? []).filter((key) => key !== identity);
  const removed = shared.removed ?? [];
  const next =
    action === "disable"
      ? { ...shared, disabled: [...disabled, identity] }
      : action === "enable"
        ? { ...shared, disabled }
        : { ...shared, disabled, removed: removed.includes(identity) ? removed : [...removed, identity] };
  return { ...settings, providers: { ...settings?.providers, [provider]: next } };
}

export const withDefaults = (settings: AccountSettings | undefined, defaults: SessionDefaults): AccountSettings => ({ ...settings, defaults });

async function send(path: string, body: unknown): Promise<void> {
  await answer(path, body);
}

export const saveOrder = (order: IdentityKey[], provider: Provider = "claude") => send("/api/accounts/order", { provider, order });

export const sendAction = (action: AccountAction, identity: IdentityKey, provider: Provider = "claude") => send(`/api/accounts/${action}`, { provider, identity });

export const saveDefaults = (defaults: SessionDefaults) => send("/api/accounts/defaults", defaults);

export interface SignInStarted {
  sign_in: string;
  terminal: string;
}

export type SignInOutcome = { state: "pending" } | { state: "machine_signed_in" } | { state: "signed_in"; email: string; plan?: Plan } | { state: "duplicate"; email: string } | { state: "failed"; reason: string };

export type SignInRequest = { provider: "claude" } | { provider: "antigravity" } | { provider: "codex"; label: string; device_auth?: true };

export interface KeyRequest {
  provider: Provider;
  id: string;
  label: string;
  key: string;
  url?: string;
}

const accountsPath = (machine: string) => `/api/machines/${encodeURIComponent(machine)}/accounts`;

const signInPath = (machine: string) => `${accountsPath(machine)}/sign-in`;

async function answer<T>(path: string, body?: unknown): Promise<T> {
  const { status, json } = await post(path, body);
  if (status < 200 || status >= 300) throw refused(status, json);
  return json as T;
}

export const startSignIn = (machine: string, request: SignInRequest = { provider: "claude" }) => answer<SignInStarted>(signInPath(machine), request);

const keyAnswerWithin = 60_000;

export async function addKey(machine: string, request: KeyRequest): Promise<void> {
  const { status, json } = await post(`${accountsPath(machine)}/key`, request, { signal: AbortSignal.timeout(keyAnswerWithin) }).catch(() => {
    throw new Unconfirmed();
  });
  if (status === 504) throw new Unconfirmed();
  if (status < 200 || status >= 300) throw refused(status, json);
}

const oneSignIn = (machine: string, signIn: string) => `${signInPath(machine)}/${encodeURIComponent(signIn)}`;

export const signInOutcome = (machine: string, signIn: string) => answer<SignInOutcome>(oneSignIn(machine, signIn));

const cancelSettled = [200, 404, 409];

export async function cancelAt(path: string): Promise<void> {
  const { status, json } = await post(`${path}/cancel`);
  if (!cancelSettled.includes(status)) throw refused(status, json);
}

export const cancelSignIn = (machine: string, signIn: string) => cancelAt(oneSignIn(machine, signIn));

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
