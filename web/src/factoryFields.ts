import type { FactorySettings, PoolMode } from "./api";
import { FACTORY_DEFAULTS, POLL_SECONDS_MAX, POLL_SECONDS_MIN } from "./generated/limits";
import type { Field } from "./reviewDiff";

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
  kind?: "switch" | "select" | "model" | "effort";
  step?: number;
  reads?: "slots" | "every";
  also?: string;
  byDefault?: (value: FactoryTexts[keyof FactoryTexts]) => string;
}

export const factoryFields: FactoryField[] = [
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
  { key: "max_runs", label: "Runs at once", help: "How many runs build at the same time.", numeric: true, step: 1, reads: "slots" },
  { key: "max_gates", label: "Gates at once", name: "Max gates", help: "How many runs check their work at the same time.", numeric: true, step: 1, reads: "slots" },
  { key: "poll_seconds", label: "Poll interval", name: "Poll seconds", help: `How often it looks for issues to claim, from ${POLL_SECONDS_MIN} to ${POLL_SECONDS_MAX} seconds.`, numeric: true, step: 5, reads: "every" },
  { key: "feedback_seconds", label: "Feedback interval", name: "Feedback seconds", help: "How long it waits between looks for feedback on a pull request, in seconds.", numeric: true, step: 60, reads: "every" },
];

export function defaultText(def: FactoryField) {
  const value = factoryDefaults[def.key];
  return (def.byDefault ?? def.show ?? String)(value);
}
