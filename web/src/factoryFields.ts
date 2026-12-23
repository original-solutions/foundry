import type { FactorySettings, PoolMode } from "./api";
import type { MachineView } from "./fleet";
import { CODEX_OPEN, EFFORTS, FACTORY_DEFAULTS, POLL_SECONDS_MAX, POLL_SECONDS_MIN } from "./generated/limits";
import type { AgentHeldModel, AgentModel, MachineHeld } from "./generated/wire";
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

export function codexModels(held: Record<string, MachineHeld>, machines: Pick<MachineView, "id" | "listed">[]): Required<AgentHeldModel>[] {
  const someListed = machines.some((m) => m.listed);
  const left = new Set(someListed ? machines.filter((m) => !m.listed).map((m) => m.id) : []);
  const reported = new Map<string, Set<string>>();
  for (const [id, machine] of Object.entries(held)) {
    if (left.has(id)) continue;
    for (const { model, efforts } of machine.agents?.find((a) => a.provider === "codex")?.models ?? []) {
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

export const factoryDefaults = factoryTexts(FACTORY_DEFAULTS);

export const POOL_OPTIONS: { value: PoolMode; text: string }[] = [
  { value: "ignore", text: "Claim as usual" },
  { value: "defer_bulk", text: "Hold back issues without priority:high" },
];

export interface FactoryField extends Field<FactoryTexts> {
  name?: string;
  help: string;
  kind?: "switch" | "select" | "model" | "effort" | "agent" | "codex-model" | "codex-effort";
  required?: true;
  step?: number;
  reads?: "slots" | "every";
  also?: string;
  byDefault?: (value: FactoryTexts[keyof FactoryTexts]) => string;
}

export const everyFactoryField: FactoryField[] = [
  { key: "paused", label: "Claim new issues", help: "Off stops every project from claiming new issues. Runs already going carry on.", kind: "switch", show: (v) => (v ? "off" : "on"), byDefault: (v) => (v ? "Paused" : "Claiming"), also: "pause claims paused" },
  {
    key: "pool",
    label: "When the model pool is spent",
    help: "Hold back issues without priority:high leaves them unclaimed while the gateway reads every account cooling down, or none enabled. A gateway that cannot be read holds nothing back.",
    kind: "select",
    show: (v) => POOL_OPTIONS.find((o) => o.value === v)?.text ?? String(v),
  },
  { key: "model", label: "Model", help: "Factory runs build, review and gate on this model and effort. The Director always uses fable, at this effort. Manual sessions and schedules start with the defaults in Settings → AI accounts.", kind: "model" },
  { key: "effort", label: "Effort", help: "The effort a run's session starts with.", kind: "effort" },
  { key: "agent", label: "Build agent", help: "The agent a build session runs on. Review and gate sessions stay on Claude.", kind: "agent", show: agentText },
  { key: "codex_model", label: "Codex model", help: "The model a build starts with on Codex.", kind: "codex-model", required: true },
  { key: "codex_effort", label: "Codex effort", help: "The effort a build starts with on Codex.", kind: "codex-effort", required: true },
  { key: "max_runs", label: "Runs at once", help: "How many runs build at the same time.", numeric: true, step: 1, reads: "slots" },
  { key: "max_gates", label: "Gates at once", name: "Max gates", help: "How many runs check their work at the same time.", numeric: true, step: 1, reads: "slots" },
  { key: "poll_seconds", label: "Poll interval", name: "Poll seconds", help: `How often it looks for issues to claim, from ${POLL_SECONDS_MIN} to ${POLL_SECONDS_MAX} seconds.`, numeric: true, step: 5, reads: "every" },
  { key: "feedback_seconds", label: "Feedback interval", name: "Feedback seconds", help: "How long it waits between looks for feedback on a pull request, in seconds.", numeric: true, step: 60, reads: "every" },
];

const codexHelp: Partial<Record<keyof FactoryTexts, string>> = {
  model: "Review and gate sessions run on this model and effort. Builds run on Codex, with the model and effort set for it. The Director always uses fable, at this effort. Manual sessions and schedules start with the defaults in Settings → AI accounts.",
  effort: "The effort review and gate sessions start with. A build starts with the Codex effort.",
};

export const factorySpots = () => everyFactoryField.map((f) => f.key).filter((key) => CODEX_OPEN.builds || !(CODEX_KEYS as readonly string[]).includes(key));

export function factoryFields(saved: FactoryTexts | undefined, shown = saved): FactoryField[] {
  const spots = factorySpots();
  return everyFactoryField
    .filter((f) => spots.includes(f.key) && (!f.required || shown?.agent === "codex"))
    .map((f) => ({ ...f, help: (saved?.agent === "codex" && codexHelp[f.key]) || f.help }));
}

export function defaultText(def: FactoryField) {
  const value = factoryDefaults[def.key];
  return (def.byDefault ?? def.show ?? String)(value);
}
