import { post, refused, type MachineHeld } from "./api";
import { AGENT_PROVIDERS_SINCE, ANTIGRAVITY_ACCOUNTS_OPEN, ANTIGRAVITY_ACCOUNTS_SINCE, ANTIGRAVITY_OLDEST_VERSION, ANTIGRAVITY_SINCE, EFFORTS, GROK_OLDEST_VERSION, GROK_SINCE, INSTALL_CLI_SINCE, INSTALL_GROK_SINCE, KNOWN_MODELS } from "./generated/limits";
import type { SignInStarted } from "./generated/rest";
import type { AccountKind, AccountRecord, AccountSettings, AccountStatus, AgentHeld, AgentHeldModel, GatewayUrlSource, IdentityKey, Plan, Provider, SessionDefaults } from "./generated/wire";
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
    const identity = by.get(record.identity) ?? { identity: record.identity, kind: record.kind ?? "subscription", email: record.email, plan: capitalised(record.plan?.subscription), signins: [] };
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
  const all = [...by.values()].sort((a, b) => rank(a.identity) - rank(b.identity) || outsideOrder(a, b));
  return { enabled: all.filter((i) => !disabled.has(i.identity)), disabled: all.filter((i) => disabled.has(i.identity)) };
}

const heldGrok = (record: AccountRecord) => record.provider === "grok" && !record.removed;

const heldOn = (provider: Provider, records: AccountRecord[] | undefined, machine: string): AccountRecord[] =>
  (records ?? []).filter((record) => record.provider === provider && !record.removed && record.owner === machine).sort((a, b) => a.email.localeCompare(b.email) || (a.identity < b.identity ? -1 : 1));

const enabledOf = (provider: Provider, records: AccountRecord[] | undefined, settings: AccountSettings | undefined) => groupAccounts(records, settings, undefined, provider).enabled;

export function accountsSummary(records: AccountRecord[] | undefined, settings: AccountSettings | undefined, antigravity = false): string {
  const used: [Provider, boolean][] = [
    ["claude", enabledOf("claude", records, settings).length > 0],
    ["codex", enabledOf("codex", records, settings).length > 0],
    ["antigravity", antigravity],
    ["grok", (records ?? []).some(heldGrok)],
  ];
  const names = used.flatMap(([provider, held]) => (held ? [providerLabel(provider)] : []));
  return names.length === 0 ? "None" : names.join(" · ");
}

export const accountsAtLimit = (records: AccountRecord[] | undefined, settings: AccountSettings | undefined): number =>
  [...enabledOf("claude", records, settings), ...enabledOf("codex", records, settings)].filter((i) => i.signins.some((s) => s.record.status === "at_limit")).length;

export function sessionDefaults(settings: AccountSettings | undefined): SessionDefaults {
  return settings?.defaults ?? { provider: "claude", model: "opus", effort: "high" };
}

export const startEffort = (effort: string) => (EFFORTS.includes(effort) ? effort : "high");

const providerNames: Record<string, string> = { claude: "Claude", codex: "Codex", antigravity: "Antigravity", grok: "Grok" };

export const providerLabel = (provider: string) => providerNames[provider] ?? provider;

export const agentLabel = (provider = "claude") => (provider === "claude" ? "Claude Code" : providerLabel(provider));

const payLabels: Partial<Record<AccountKind, string>> = { subscription: "Subscription", api_key: "API key", endpoint: "Endpoint" };

export const payLabel = (kind: AccountKind): string | undefined => payLabels[kind];

export type SessionProvider = "claude" | "codex" | "antigravity" | "grok";

export interface AgentFleet {
  synced: boolean;
  held: Record<string, MachineHeld>;
  protocol?: number;
  protocols?: Record<string, number>;
}

const protocolOf = (fleet: AgentFleet | undefined, here: string | undefined, machine: string) =>
  machine === here ? fleet?.protocol : fleet?.protocols?.[machine];

const UNREAD_CODEX: AgentHeld = { provider: "codex" };

export function codexOn(fleet: AgentFleet | undefined, here: string | undefined, machine: string | undefined): AgentHeld | "missing" | undefined {
  if (!fleet?.synced || machine === undefined) return undefined;
  const held = fleet.held[machine];
  const speaks = protocolOf(fleet, here, machine);
  if (held === undefined || speaks === undefined || speaks < AGENT_PROVIDERS_SINCE) return undefined;
  const codex = held.agents?.find((agent) => agent.provider === "codex");
  return codex ?? (held.unread_agents?.includes("codex") ? UNREAD_CODEX : "missing");
}

type ProviderOn = AgentHeld | "missing" | "older" | undefined;

function agentSince(provider: Provider, since: number, unread: AgentHeld | undefined, fleet: AgentFleet | undefined, here: string | undefined, machine: string | undefined): ProviderOn {
  if (!fleet?.synced || machine === undefined) return undefined;
  const held = fleet.held[machine];
  const speaks = protocolOf(fleet, here, machine);
  if (speaks === undefined) return undefined;
  if (speaks < since) return "older";
  if (held === undefined) return undefined;
  return held.agents?.find((agent) => agent.provider === provider) ?? (held.unread_agents?.includes(provider) ? unread : "missing");
}

const UNREAD_ANTIGRAVITY: AgentHeld = { provider: "antigravity" };

export const antigravityOn = (fleet: AgentFleet | undefined, here: string | undefined, machine: string | undefined): ProviderOn =>
  agentSince("antigravity", ANTIGRAVITY_SINCE, UNREAD_ANTIGRAVITY, fleet, here, machine);

export const antigravityInUse = (fleet: AgentFleet & { accounts?: AccountRecord[] }, here: string | undefined, machines: readonly { id: string }[]): boolean =>
  machines.some((m) => {
    const on = antigravityOn(fleet, here, m.id);
    return typeof on === "object" && (on.signed_in === true || antigravityAccounts(fleet.accounts, on, m.id).some((account) => account.status === "ready"));
  });

export const grokOn = (fleet: AgentFleet | undefined, here: string | undefined, machine: string | undefined): ProviderOn =>
  agentSince("grok", GROK_SINCE, undefined, fleet, here, machine);

function speaksSince(since: number, fleet: AgentFleet | undefined, here: string | undefined, machine: string): boolean {
  const speaks = protocolOf(fleet, here, machine);
  return speaks !== undefined && speaks >= since;
}

export const installsClis = (fleet: AgentFleet | undefined, here: string | undefined, machine: string) => speaksSince(INSTALL_CLI_SINCE, fleet, here, machine);

export const installsGrok = (fleet: AgentFleet | undefined, here: string | undefined, machine: string) => speaksSince(INSTALL_GROK_SINCE, fleet, here, machine);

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

export const GROK_DEFAULT_MODEL = "Grok's own default";

export const GROK_SKILLS = "Grok reads its own skills folders, not this machine's skills hub.";

export const notInstalled = (provider: SessionProvider, machine: string) => `${providerLabel(provider)} is not installed on ${machine}.`;

const olderFor = (provider: SessionProvider, machine: string) => `${machine} runs an older Foundry, which cannot run ${providerLabel(provider)}. Update it first.`;

export const olderForAntigravity = (machine: string) => olderFor("antigravity", machine);

export const olderForGrok = (machine: string) => olderFor("grok", machine);

export interface AgentsOn {
  agents: { codex?: AgentHeld; antigravity?: AgentHeld; grok?: AgentHeld };
  offered: SessionProvider[];
  missing: string[];
}

export function agentsOn(fleet: AgentFleet | undefined, here: string | undefined, machine: string | undefined, name: string): AgentsOn {
  const on: AgentsOn = { agents: {}, offered: [], missing: [] };
  const found = { codex: codexOn(fleet, here, machine), antigravity: antigravityOn(fleet, here, machine), grok: grokOn(fleet, here, machine) };
  for (const provider of ["codex", "antigravity", "grok"] as const) {
    const agent = found[provider];
    if (agent === "missing") on.missing.push(notInstalled(provider, name));
    else if (agent === "older") on.missing.push(olderFor(provider, name));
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

export const grokPick = (reported: AgentHeldModel[] | undefined, model: string | undefined, effort: string | undefined): CodexPick => ({ ...codexPick(undefined, model, effort), models: (reported ?? []).map((m) => m.model) });

export const antigravityPays = (machine: string) => `Google account on ${machine}`;

export function olderThan(version: string, least: string): boolean {
  const [release = ""] = version.split("+");
  const [dotted = "", ...early] = release.split("-");
  const parts = dotted.split(".").map((part) => Number.parseInt(part, 10));
  if (Number.isNaN(parts[0])) return false;
  for (const [at, wanted] of least.split(".").map(Number).entries()) {
    const part = parts[at] || 0;
    if (part !== wanted) return part < wanted;
  }
  return early.length > 0;
}

export interface AntigravityRefusal {
  words: string;
  signIn?: true;
}

export const MACHINE_LOGIN = "Machine login";

export const ANTIGRAVITY_OWN_SETTINGS = "This account has its own Antigravity settings and skills.";

export const takesAntigravityAccounts = (agent: AgentHeld | undefined): boolean => ANTIGRAVITY_ACCOUNTS_OPEN && agent?.accounts === true;

export const antigravityAccounts = (records: AccountRecord[] | undefined, agent: AgentHeld | undefined, machine: string): AccountRecord[] =>
  takesAntigravityAccounts(agent) ? heldOn("antigravity", records, machine) : [];

export type AntigravityLogin = Pick<AccountRecord, "identity" | "email" | "status">;

const machineLogin = ({ signed_in }: AgentHeld): AntigravityLogin => ({
  identity: MACHINE_LOGIN,
  email: MACHINE_LOGIN,
  status: signed_in === undefined ? "unknown" : signed_in ? "ready" : "signed_out",
});

export const antigravityLogins = (records: AccountRecord[] | undefined, agent: AgentHeld, machine: string): AntigravityLogin[] => [machineLogin(agent), ...antigravityAccounts(records, agent, machine)];

export function antigravityLogin(logins: AntigravityLogin[], picked: IdentityKey | undefined): AntigravityLogin | null {
  if (picked !== undefined) return logins.find((login) => login.identity === picked) ?? null;
  const [own = null, ...added] = logins;
  return own?.status === "signed_out" ? (added.find((login) => login.status === "ready") ?? own) : own;
}

export const addedLogin = (login: AntigravityLogin | null | undefined): AntigravityLogin | undefined => (login && login.identity !== MACHINE_LOGIN ? login : undefined);

export function antigravityRefusal(agent: AgentHeld, machine: string, login: AntigravityLogin | null = machineLogin(agent)): AntigravityRefusal | undefined {
  if (agent.version !== undefined && olderThan(agent.version, ANTIGRAVITY_OLDEST_VERSION)) {
    return { words: `Antigravity CLI on ${machine} is ${agent.version}. Foundry needs ${ANTIGRAVITY_OLDEST_VERSION} or later. Run \`agy update\` there.` };
  }
  if (login === null) return { words: `No Antigravity account on ${machine}.` };
  if (login.status !== "signed_out") return undefined;
  return { words: addedLogin(login) ? `${login.email} is signed out on ${machine}.` : `Antigravity is not signed in on ${machine}.`, signIn: true };
}

export const GROK_HELP = "A Grok plan runs the sessions you start on this machine, and council seats set to Grok, which start on their own. Use your own plan: xAI does not allow an account to be shared.";

export const grokAccounts = (records: AccountRecord[] | undefined, machine: string): AccountRecord[] => heldOn("grok", records, machine);

export interface GrokRefusal {
  words: string;
  button?: keyof typeof GROK_BUTTONS;
}

export const GROK_BUTTONS = { add: "Add account", sign_in: "Sign in again", try_again: "Try again" } as const;

export function grokRefusal(agent: AgentHeld, machine: string, account: AccountRecord | undefined): GrokRefusal | undefined {
  if (agent.version !== undefined && olderThan(agent.version, GROK_OLDEST_VERSION)) {
    return { words: `Grok on ${machine} is ${agent.version}. Foundry needs ${GROK_OLDEST_VERSION} or later. Run \`grok update\` there.` };
  }
  if (account === undefined) return { words: `No Grok account on ${machine}.`, button: "add" };
  if (account.status === "signed_out") return { words: `${account.email} is signed out on ${machine}.`, button: "sign_in" };
  if (account.status === "failed") {
    return { words: `${account.email} has completed no turn on ${machine} since it was added or since the vendor refused it. Try again, or check the account with its vendor.`, button: "try_again" };
  }
  return undefined;
}

export const enabledOn = (records: AccountRecord[] | undefined, settings: AccountSettings | undefined, machine: string, provider: Provider): AccountRecord[] =>
  groupAccounts(records, settings, undefined, provider).enabled.flatMap((identity) => identity.signins.filter((s) => s.machine === machine).map((s) => s.record));

export const codexAccounts = (machine: string, records: AccountRecord[] | undefined, settings: AccountSettings | undefined): AccountRecord[] => enabledOn(records, settings, machine, "codex");

export const signedIn = ({ status }: AccountRecord): boolean => status !== "signed_out" && status !== "failed";

export const startableCodex = (machine: string, records: AccountRecord[] | undefined, settings: AccountSettings | undefined): AccountRecord[] =>
  codexAccounts(machine, records, settings).filter(signedIn);

function startableGrok(agent: AgentHeld, machine: string, name: string, records: AccountRecord[] | undefined, settings: AccountSettings | undefined): AccountRecord | undefined {
  const enabled = enabledOn(records, settings, machine, "grok");
  return grokAccounts(records, machine).find((record) => enabled.includes(record) && grokRefusal(agent, name, record) === undefined);
}

export const defaultGrokAccount = (agent: AgentHeld, machine: string, name: string, records: AccountRecord[] | undefined, settings: AccountSettings | undefined): AccountRecord | undefined =>
  startableGrok(agent, machine, name, records, settings) ?? grokAccounts(records, machine)[0];

interface LoggedOutItem {
  kind: string;
  machine: string | null;
  no_account?: boolean;
}

export const claudeLoggedOut = <T extends LoggedOutItem>(attention: T[] | undefined, machine: string | undefined): T | undefined =>
  attention?.find((item) => item.kind === "claude_logged_out" && item.machine === machine);

export const noClaudeAccount = (attention: LoggedOutItem[] | undefined, machine: string | undefined): boolean => claudeLoggedOut(attention, machine)?.no_account === true;

export const accountsRead = (fleet: { synced: boolean; accounts?: AccountRecord[] } | undefined): AccountRecord[] | undefined =>
  fleet?.synced ? (fleet.accounts ?? []) : undefined;

export function recordsHoldNoClaude(accounts: AccountRecord[] | undefined, settings: AccountSettings | undefined, machine: string): boolean {
  if (accounts === undefined) return false;
  const { disabled = [], removed = [] } = settings?.providers?.claude ?? {};
  const held = accounts.filter((record) => record.owner === machine && record.provider === "claude" && !record.removed);
  const loginIsIn = held.some((record) => record.default_login && record.status !== "signed_out");
  const oneCanStart = held.some((record) => record.kind !== "unknown" && !removed.includes(record.identity) && !disabled.includes(record.identity) && signedIn(record));
  return !loginIsIn && !oneCanStart;
}

export const usesGateway = (gateway: GatewayUrlSource | undefined): boolean => gateway === "stored" || gateway === "install";

export interface StartsOn {
  on: AgentsOn;
  here: string | undefined;
  machine: string | undefined;
  name: string;
  accounts: AccountRecord[] | undefined;
  settings: AccountSettings | undefined;
  gateway: GatewayUrlSource | undefined;
  attention: LoggedOutItem[] | undefined;
}

export function defaultProvider({ on: { agents }, here, machine, name, accounts, settings, gateway, attention }: StartsOn): SessionProvider {
  if (machine === undefined || here === undefined || usesGateway(gateway)) return "claude";
  const noClaude = machine === here ? noClaudeAccount(attention, machine) : recordsHoldNoClaude(accounts, settings, machine);
  if (!noClaude) return "claude";
  const { codex, antigravity, grok } = agents;
  const namesModel = (agent: AgentHeld) => (agent.models ?? []).length > 0;
  if (codex && namesModel(codex) && startableCodex(machine, accounts, settings).length > 0) return "codex";
  if (antigravity && namesModel(antigravity) && antigravityRefusal(antigravity, name, antigravityLogin(antigravityLogins(accounts, antigravity, machine), undefined)) === undefined) return "antigravity";
  return grok && startableGrok(grok, machine, name, accounts, settings) ? "grok" : "claude";
}

export function defaultAccount(provider: SessionProvider, unpicked: SessionProvider, { on, machine, name, accounts, settings }: StartsOn): AccountRecord | undefined {
  if (machine === undefined) return undefined;
  const ruled = unpicked !== "claude";
  if (provider === "codex") return ruled ? startableCodex(machine, accounts, settings)[0] : undefined;
  const grok = provider === "grok" ? on.agents.grok : undefined;
  if (grok === undefined) return undefined;
  return ruled ? defaultGrokAccount(grok, machine, name, accounts, settings) : grokAccounts(accounts, machine)[0];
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

export type AntigravityAccountsOn = "older" | "missing" | "closed" | "open";

export function antigravityAccountsOn(fleet: AgentFleet | undefined, here: string | undefined, machine: string): AntigravityAccountsOn {
  if (!speaksSince(ANTIGRAVITY_ACCOUNTS_SINCE, fleet, here, machine)) return "older";
  const on = antigravityOn(fleet, here, machine);
  if (on === "missing") return "missing";
  return typeof on === "object" && takesAntigravityAccounts(on) ? "open" : "closed";
}

export const ANTIGRAVITY_ACCOUNT_HELP = "Use accounts that are your own. Foundry does not switch accounts when one reaches its limit.";

export const olderForAntigravityAccounts = (machine: string) => `${machine} runs an older Foundry, which has one Antigravity login. Update it first.`;

export const machineLoginTaken = (label: string): string | undefined =>
  label.trim().toLowerCase() === MACHINE_LOGIN.toLowerCase() ? `${MACHINE_LOGIN} is the name of this machine's own sign-in. Type another name.` : undefined;

export const saveDefaults = (defaults: SessionDefaults) => send("/api/accounts/defaults", defaults);

export type { SignInStarted };

export type SignInOutcome = { state: "pending" } | { state: "machine_signed_in" } | { state: "signed_in"; email: string; plan?: Plan } | { state: "duplicate"; email: string } | { state: "failed"; reason: string };

export type SignInRequest = { provider: "claude" } | { provider: "antigravity"; label?: string } | { provider: "codex" | "grok"; label: string; device_auth?: true };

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

export const removeAccount = (machine: string, id: string) => answer<unknown>(`${accountsPath(machine)}/${encodeURIComponent(id)}/remove`);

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
