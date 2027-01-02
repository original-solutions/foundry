import { EFFORTS, groupAccounts, providerLabel, type SessionProvider } from "./accounts";
import { codexEfforts, reportedModels } from "./factoryFields";
import type { FleetState, MachineView } from "./fleet";
import type { AccountRecord, AgentHeldModel, CouncilSeat } from "./generated/wire";
import { seatAgents, seatNamed } from "./settingSpots";

export interface MemberTexts {
  provider: SessionProvider;
  account: string;
  model: string;
  effort: string;
}

export interface Choice {
  value: string;
  label: string;
}

export const ordinal = (at: number) => String(at + 1).padStart(2, "0");

export const NEW_MEMBER: MemberTexts = { provider: "claude", account: "", model: "", effort: "" };

export function memberTexts(member: CouncilSeat): MemberTexts {
  const { provider = "claude", model = "", effort = "" } = seatNamed(member) ?? { model: member.model, effort: member.effort };
  return { provider: provider as SessionProvider, account: member.account ?? "", model, effort };
}

export function memberSent({ provider, account, model, effort }: MemberTexts): CouncilSeat {
  if (provider === "claude") return { account, ...(model && { model }), ...(effort && { effort }) };
  if (provider === "codex") return { account, codex: { model, effort } };
  return { account, agent: { provider, model, ...(effort && { effort }) } };
}

export function memberMissing({ provider, model, effort }: MemberTexts, noun: "member" | "seat" = "member"): string | undefined {
  if (provider === "claude") return undefined;
  if (provider === "antigravity") return model ? undefined : `Choose an Antigravity model for this ${noun}.`;
  return model && effort ? undefined : `Choose a ${providerLabel(provider)} model and an effort for this ${noun}.`;
}

export function memberName({ provider, account }: Pick<MemberTexts, "provider" | "account">, records: AccountRecord[] | undefined): string {
  if (!account) return providerLabel(provider);
  const email = records?.find((r) => r.provider === provider && r.identity === account)?.email;
  return `${providerLabel(provider)} · ${email || account}`;
}

export const agentValue = ({ provider, account }: Pick<MemberTexts, "provider" | "account">) => `${provider}|${account}`;

export function agentChoices(state: FleetState, held: MemberTexts): Choice[] {
  const choices = seatAgents().flatMap((provider) =>
    ["", ...groupAccounts(state.accounts, state.settings.accounts, undefined, provider).enabled.map((i) => i.identity)].map((account) => ({
      value: agentValue({ provider, account }),
      label: memberName({ provider, account }, state.accounts),
    })),
  );
  return choices.some((c) => c.value === agentValue(held)) ? choices : [...choices, { value: agentValue(held), label: memberName(held, state.accounts) }];
}

export type Offered = Required<AgentHeldModel>[];

export function offeredModels({ provider, account }: Pick<MemberTexts, "provider" | "account">, state: FleetState, machines: MachineView[]): Offered {
  if (provider === "claude") return [];
  const owners = new Set((state.accounts ?? []).filter((r) => r.provider === provider && r.identity === account && !r.removed).map((r) => r.owner));
  const held = account ? Object.fromEntries(Object.entries(state.held).filter(([id]) => owners.has(id))) : state.held;
  return reportedModels(provider, held, machines);
}

export const readinessFacts = ({ held, accounts }: FleetState) => [
  Object.entries(held).map(([id, { sandbox, sandbox_reason, claude, claude_unnamed, gateway, session_keys, agents }]) => [id, sandbox, sandbox_reason, claude, claude_unnamed, gateway, session_keys, agents?.map(({ provider, seat }) => [provider, seat])]),
  accounts?.map(({ owner, provider, kind, identity, email, status, removed }) => [owner, provider, kind, identity, email, status, removed]),
];

export const offeredEfforts = (texts: MemberTexts, offered: Offered): readonly string[] => (texts.provider === "claude" ? EFFORTS : codexEfforts(offered, texts.model));

export function withAgent(texts: MemberTexts, value: string, offers: (on: Pick<MemberTexts, "provider" | "account">) => Offered): MemberTexts {
  const at = value.indexOf("|");
  const provider = value.slice(0, at) as SessionProvider;
  const account = value.slice(at + 1);
  if (provider !== texts.provider) return { provider, account, model: "", effort: "" };
  const offered = offers({ provider, account });
  const gone = offered.length > 0 && !offered.some((m) => m.model === texts.model);
  return gone ? { ...texts, account, model: "", effort: "" } : withModel({ ...texts, account }, texts.model, offered);
}

export function withModel(texts: MemberTexts, model: string, offered: Offered): MemberTexts {
  const next = { ...texts, model };
  return texts.provider === "antigravity" || offeredEfforts(next, offered).includes(texts.effort) ? next : { ...next, effort: "" };
}
