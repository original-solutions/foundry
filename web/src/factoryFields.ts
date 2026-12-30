import type { FactorySettings, PoolMode } from "./api";
import { inUnits } from "./dial";
import type { MachineView } from "./fleet";
import { CODEX_OPEN, EFFORTS, POLL_SECONDS_MAX, POLL_SECONDS_MIN } from "./generated/limits";
import type { AgentHeldModel, AgentModel, MachineHeld, Provider } from "./generated/wire";
import type { Field } from "./reviewDiff";

export type AgentChoice = "claude" | "codex";

export const AGENT_OPTIONS: { value: AgentChoice; text: string }[] = [
  { value: "claude", text: "Claude" },
  { value: "codex", text: "Codex" },
];

export const agentText = (agent: unknown) => AGENT_OPTIONS.find((o) => o.value === agent)?.text ?? String(agent);

export const CODEX_KEYS = ["agent", "codex_model", "codex_effort"] as const;

export interface CodexTexts {
  agent: AgentChoice;
  codex_model: string;
  codex_effort: string;
}

export const codexTexts = (codex: AgentModel | undefined): CodexTexts => ({
  agent: codex ? "codex" : "claude",
  codex_model: codex?.model ?? "",
  codex_effort: codex?.effort ?? "",
});

export function codexMissing(texts: CodexTexts): "codex_model" | "codex_effort" | undefined {
  if (texts.agent !== "codex") return undefined;
  if (!texts.codex_model.trim()) return "codex_model";
  return texts.codex_effort.trim() ? undefined : "codex_effort";
}

export function codexSent(open: boolean, texts: CodexTexts, chosen: boolean): { codex?: AgentModel | null } {
  if (!open) return {};
  if (texts.agent === "codex") return { codex: { model: texts.codex_model.trim(), effort: texts.codex_effort.trim() } };
  return chosen ? { codex: null } : {};
}

export function reportedModels(provider: Provider, held: Record<string, MachineHeld>, machines: Pick<MachineView, "id" | "listed">[]): Required<AgentHeldModel>[] {
  const someListed = machines.some((m) => m.listed);
  const left = new Set(someListed ? machines.filter((m) => !m.listed).map((m) => m.id) : []);
  const reported = new Map<string, Set<string>>();
  for (const [id, machine] of Object.entries(held)) {
    if (left.has(id)) continue;
    for (const { model, efforts } of machine.agents?.find((a) => a.provider === provider)?.models ?? []) {
      const known = reported.get(model) ?? new Set<string>();
      for (const effort of efforts?.length ? efforts : EFFORTS) known.add(effort);
      reported.set(model, known);
    }
  }
  return [...reported].map(([model, efforts]) => ({ model, efforts: EFFORTS.filter((e) => efforts.has(e)) }));
}

export const codexEfforts = (models: Required<AgentHeldModel>[], model: string): readonly string[] => models.find((m) => m.model === model)?.efforts ?? EFFORTS;

export function factoryTexts(s: FactorySettings) {
  return {
    paused: s.paused,
    pool: (s.pool ?? "ignore") as PoolMode,
    model: s.model,
    effort: s.effort,
    max_runs: String(s.max_runs),
    max_gates: String(s.max_gates),
    poll_seconds: String(s.poll_seconds),
    feedback_seconds: String(s.feedback_seconds),
    ...codexTexts(s.codex),
  };
}
export type FactoryTexts = ReturnType<typeof factoryTexts>;


export const POOL_OPTIONS: { value: PoolMode; text: string }[] = [
  { value: "ignore", text: "Nothing" },
  { value: "defer_bulk", text: "Issues without priority:high" },
];

export type FactoryGroup = "runs" | "pool" | "timing";

export interface FactoryField extends Field<FactoryTexts> {
  name?: string;
  help: string;
  kind?: "switch" | "select" | "model" | "effort";
  group?: FactoryGroup;
  required?: true;
  step?: number;
  unit?: string;
  scale?: number;
  uses?: "runs" | "gates";
  also?: string;
}

const blankOr = (show: (v: unknown) => string) => (v: unknown) => (String(v).trim() === "" ? "" : show(v));
const inMinutes = blankOr((v) => `${inUnits(Number(v), 60)} min`);

export const everyFactoryField: FactoryField[] = [
  { key: "paused", label: "Claim new issues", help: "Runs already going carry on.", kind: "switch", show: (v) => (v ? "off" : "on"), also: "pause claims paused" },
  { key: "model", label: "Model", help: "The model a run's session starts with. The Director always uses fable.", kind: "model", group: "runs" },
  { key: "effort", label: "Effort", help: "The effort a run's session starts with.", kind: "effort", group: "runs" },
  { key: "agent", label: "Build agent", help: "The agent a build session runs on. Review and gate sessions stay on Claude.", show: agentText, group: "runs" },
  { key: "codex_model", label: "Codex model", help: "The model a build starts with on Codex.", required: true, group: "runs" },
  { key: "codex_effort", label: "Codex effort", help: "The effort a build starts with on Codex.", required: true, group: "runs" },
  { key: "max_runs", label: "Runs at once", help: "How many runs build at the same time across the fleet.", numeric: true, step: 1, uses: "runs", group: "runs" },
  { key: "max_gates", label: "Gates at once", name: "Max gates", help: "How many runs check their work at the same time.", numeric: true, step: 1, uses: "gates", group: "runs" },
  {
    key: "pool",
    label: "Hold back",
    help: "Leaves matching issues unclaimed while every account is cooling down, or none is enabled. A gateway that can't be read holds nothing back.",
    kind: "select",
    show: (v) => POOL_OPTIONS.find((o) => o.value === v)?.text ?? String(v),
    group: "pool",
    also: "when the model pool is spent",
  },
  { key: "poll_seconds", label: "Look for issues every", name: "Poll seconds", help: `From ${POLL_SECONDS_MIN} to ${POLL_SECONDS_MAX} seconds.`, numeric: true, step: 5, unit: "s", show: blankOr((v) => `${String(v)} s`), group: "timing", also: "poll interval" },
  { key: "feedback_seconds", label: "Check PRs for feedback every", name: "Feedback minutes", help: "How long it waits between looks at a pull request.", numeric: true, step: 60, unit: "min", scale: 60, show: inMinutes, group: "timing", also: "feedback interval" },
];

const codexHelp: Partial<Record<keyof FactoryTexts, string>> = {
  model: "Review and gate sessions start with this model. Builds run on Codex, with the model and effort set for it. The Director always uses fable.",
  effort: "The effort review and gate sessions start with. A build starts with the Codex effort.",
};

export const factorySpots = () => everyFactoryField.map((f) => f.key).filter((key) => CODEX_OPEN.builds || !(CODEX_KEYS as readonly string[]).includes(key));

export function factoryFields(saved: FactoryTexts | undefined, shown = saved): FactoryField[] {
  const spots = factorySpots();
  return everyFactoryField
    .filter((f) => spots.includes(f.key) && (!f.required || shown?.agent === "codex"))
    .map((f) => ({ ...f, help: (saved?.agent === "codex" && codexHelp[f.key]) || f.help }));
}
