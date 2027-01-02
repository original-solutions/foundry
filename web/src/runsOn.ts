import { groupAccounts, olderThan, providerLabel, signedIn, type SessionProvider } from "./accounts";
import type { FleetState, MachineView } from "./fleet";
import { CLAUDE_OLDEST_VERSION } from "./generated/limits";
import type { MachineHeld } from "./generated/wire";

function hasGateway({ gateway, session_keys }: Partial<MachineHeld>): boolean {
  if (!gateway || gateway.url === "none") return false;
  return gateway.key || gateway.management || session_keys?.mode === "issued" || session_keys?.mode === "issued_or_static";
}

function runsClaude({ claude }: Partial<MachineHeld>): boolean {
  if (!claude) return true;
  return /^\d+\.\d+\.\d+/.test(claude.version ?? "") && !olderThan(claude.version!, CLAUDE_OLDEST_VERSION);
}

function canRun(provider: SessionProvider, state: FleetState, machine: string): boolean {
  const held = state.held[machine];
  if (!held?.sandbox) return false;
  const signed = () => groupAccounts(state.accounts, state.settings.accounts, undefined, provider).enabled.some((i) => i.signins.some((s) => s.machine === machine && signedIn(s.record)));
  if (provider === "claude") return runsClaude(held) && (hasGateway(held) || held.claude_unnamed === true || signed());
  const seat = held.agents?.find((agent) => agent.provider === provider)?.seat;
  if (!seat?.can && !seat?.account_only) return false;
  return provider === "antigravity" || signed();
}

export function runsOn(provider: SessionProvider, state: FleetState, machines: MachineView[]): string {
  const names = machines.filter((m) => m.listed && canRun(provider, state, m.id)).map((m) => m.name);
  return names.length === 0 ? `No machine can run ${providerLabel(provider)} now.` : `Runs on ${names.join(", ")}.`;
}
