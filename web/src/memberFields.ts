import { EFFORTS, providerLabel, type SessionProvider } from "./accounts";
import { codexEfforts, reportedModels } from "./factoryFields";
import type { FleetState, MachineView } from "./fleet";
import type { AgentHeldModel, CouncilSeat } from "./generated/wire";
import { seatAgents, seatNamed } from "./settingSpots";

export interface MemberTexts {
  provider: SessionProvider;
  model: string;
  effort: string;
}

export interface Choice {
  value: string;
  label: string;
}

export const ordinal = (at: number) => String(at + 1).padStart(2, "0");

export const NEW_MEMBER: MemberTexts = { provider: "claude", model: "", effort: "" };

export function memberTexts(member: CouncilSeat): MemberTexts {
  const { provider = "claude", model = "", effort = "" } = seatNamed(member) ?? { model: member.model, effort: member.effort };
  return { provider: provider as SessionProvider, model, effort };
}

export function memberSent({ provider, model, effort }: MemberTexts): CouncilSeat {
  if (provider === "claude") return { ...(model && { model }), ...(effort && { effort }) };
  if (provider === "codex") return { codex: { model, effort } };
  return { agent: { provider, model, ...(effort && { effort }) } };
}

export function memberMissing({ provider, model, effort }: MemberTexts, noun: "member" | "seat" = "member"): string | undefined {
  if (provider === "claude") return undefined;
  if (provider === "antigravity") return model ? undefined : `Choose an Antigravity model for this ${noun}.`;
  return model && effort ? undefined : `Choose a ${providerLabel(provider)} model and an effort for this ${noun}.`;
}

export function agentChoices({ provider }: MemberTexts): Choice[] {
  return [...new Set([...seatAgents(), provider])].map((agent) => ({ value: agent, label: providerLabel(agent) }));
}

export type Offered = Required<AgentHeldModel>[];

export function offeredModels({ provider }: Pick<MemberTexts, "provider">, state: FleetState, machines: MachineView[]): Offered {
  return provider === "claude" ? [] : reportedModels(provider, state.held, machines);
}

export const readinessFacts = ({ held, accounts }: FleetState) => [
  Object.entries(held).map(([id, { sandbox, sandbox_reason, claude, claude_unnamed, gateway, session_keys, agents }]) => [id, sandbox, sandbox_reason, claude, claude_unnamed, gateway, session_keys, agents?.map(({ provider, seat }) => [provider, seat])]),
  accounts?.map(({ owner, provider, kind, identity, email, status, removed }) => [owner, provider, kind, identity, email, status, removed]),
];

export const offeredEfforts = (texts: MemberTexts, offered: Offered): readonly string[] => (texts.provider === "claude" ? EFFORTS : codexEfforts(offered, texts.model));

export const withAgent = (texts: MemberTexts, provider: SessionProvider): MemberTexts => (provider === texts.provider ? texts : { provider, model: "", effort: "" });

export function withModel(texts: MemberTexts, model: string, offered: Offered): MemberTexts {
  const next = { ...texts, model };
  return texts.provider === "antigravity" || offeredEfforts(next, offered).includes(texts.effort) ? next : { ...next, effort: "" };
}
