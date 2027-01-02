import { enabledOn, isKey, olderThan, providerLabel, type SessionProvider } from "./accounts";
import type { FleetState, MachineView } from "./fleet";
import { CLAUDE_OLDEST_VERSION, CODEX_PLANS_SINCE } from "./generated/limits";
import type { AccountRecord, MachineHeld } from "./generated/wire";

function hasGateway({ gateway, session_keys }: Partial<MachineHeld>): boolean {
  if (!gateway || gateway.url === "none") return false;
  return gateway.key || gateway.management || session_keys?.mode === "issued" || session_keys?.mode === "issued_or_static";
}

function runsClaude({ claude }: Partial<MachineHeld>): boolean {
  if (!claude) return true;
  return /^\d+\.\d+\.\d+/.test(claude.version ?? "") && !olderThan(claude.version!, CLAUDE_OLDEST_VERSION);
}

const startableOn = (state: FleetState, machine: string, provider: SessionProvider) => enabledOn(state.accounts, state.settings.accounts, machine, provider).filter((account) => account.kind !== "unknown");

const readyOrAtLimit = ({ status }: AccountRecord) => status === "ready" || status === "at_limit";

const takesKind = ({ kind }: AccountRecord, state: FleetState, machine: string) =>
  (kind ?? "subscription") !== "subscription" || (state.protocols?.[machine] ?? CODEX_PLANS_SINCE) >= CODEX_PLANS_SINCE;

function canRun(provider: SessionProvider, state: FleetState, machine: string): boolean {
  const held = state.held[machine];
  if (!held?.sandbox) return false;
  const accounts = startableOn(state, machine, provider);
  const first = accounts[0];
  if (provider === "claude") {
    const lastResort = !first || (isKey(first.kind ?? "subscription") && !state.settings.accounts?.providers?.claude?.order?.includes(first.identity));
    return runsClaude(held) && (hasGateway(held) || (held.claude_unnamed === true && lastResort) || (!!first && readyOrAtLimit(first)));
  }
  const seat = held.agents?.find((agent) => agent.provider === provider)?.seat;
  if (!seat?.can && !seat?.account_only) return false;
  if (provider === "antigravity") return true;
  return provider === "grok" ? accounts.some(readyOrAtLimit) : !!first && readyOrAtLimit(first) && takesKind(first, state, machine);
}

export function runsOn(provider: SessionProvider, state: FleetState, machines: MachineView[]): string {
  const names = machines.filter((m) => m.listed && canRun(provider, state, m.id)).map((m) => m.name);
  return names.length === 0 ? `No machine can run ${providerLabel(provider)} now.` : `Runs on ${names.join(", ")}.`;
}
