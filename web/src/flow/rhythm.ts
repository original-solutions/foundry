import type { Mark } from "../api";
import { bars, placed } from "../spans";
import { kindOf, type StepKind } from "../trail";
import { pathOf } from "../touched";

export type StepLane = "read" | "edit" | "run" | "other";

export interface Step {
  key: string;
  mark: Mark;
  lane?: StepLane;
  text: string;
  left: number;
  lasted?: number;
  next?: "step" | "end" | "now";
  nth: number;
  of: number;
}

export interface Rhythm {
  from: number;
  to: number;
  steps: Step[];
  bands: { left: number; width: number }[];
  lanes: { key: StepLane; name: string; count?: number }[];
  count: number;
  longest?: Step;
}

const LANE: Record<StepKind, StepLane> = { read: "read", search: "read", web: "read", edit: "edit", command: "run", agent: "other", ask: "other", other: "other" };

export const LANE_NAMES: Record<StepLane, string> = { read: "Read", edit: "Edit", run: "Run", other: "Other" };

const LANES: StepLane[] = ["read", "edit", "run", "other"];

const LONG = 5 * 60_000;

const laneOf = (mark: Mark): StepLane | undefined => (mark.kind === "prompt" ? undefined : LANE[kindOf(mark)]);

const textOf = (mark: Mark): string => (kindOf(mark) === "command" ? mark.text.replace(/^\$ /, "") : (pathOf(mark) ?? mark.text));

const repeats = (step: Step) => (step.lane === "run" || step.lane === "edit") && !step.text.endsWith("…");

export const sameStep = (a: Step, b: Step) => repeats(a) && a.lane === b.lane && a.text === b.text;

export function rhythmOf(trail: Mark[], busy: boolean, now: number): Rhythm | undefined {
  const turns = bars(trail, busy, now);
  const first = trail.find((m) => m.kind !== "done");
  if (first === undefined) return undefined;
  const from = first.at;
  const to = Math.max(from + 1, ...trail.map((m) => m.at), ...turns.map((t) => t.end));
  const share = (at: number) => placed({ start: at, end: at }, from, to)?.left ?? 0;
  const keys = new Map<string, number>();
  const steps: Step[] = [];
  trail.forEach((mark, i) => {
    if (mark.kind === "done") return;
    const after = trail[i + 1];
    const same = after !== undefined && after.kind !== "prompt";
    const next = same ? (after.kind === "done" ? "end" : "step") : after === undefined && busy ? "now" : undefined;
    const until = same ? after.at : now;
    const name = `${mark.at} ${mark.kind} ${mark.text}`;
    const seen = keys.get(name) ?? 0;
    keys.set(name, seen + 1);
    steps.push({ key: `${name} ${seen}`, mark, lane: laneOf(mark), text: textOf(mark), left: share(mark.at), ...(next && { next, lasted: Math.max(0, until - mark.at) }), nth: 1, of: 1 });
  });
  const groups = new Map<string, Step[]>();
  for (const step of steps) {
    if (!repeats(step)) continue;
    const name = `${step.lane} ${step.text}`;
    groups.set(name, [...(groups.get(name) ?? []), step]);
  }
  for (const group of groups.values()) group.forEach((step, i) => Object.assign(step, { nth: i + 1, of: group.length }));
  const longest = steps.reduce<Step | undefined>((best, step) => (step.lane !== undefined && (step.lasted ?? 0) >= LONG && (step.lasted ?? 0) > (best?.lasted ?? 0) ? step : best), undefined);
  return {
    from,
    to,
    steps,
    bands: turns.flatMap((t) => placed(t, from, to) ?? []),
    lanes: LANES.map((key) => ({ key, name: LANE_NAMES[key], count: steps.filter((s) => s.lane === key).length })).filter((l) => l.key !== "other" || l.count > 0),
    count: steps.filter((s) => s.lane !== undefined).length,
    ...(longest && { longest }),
  };
}

export const nearest = (steps: Step[], left: number): number => steps.reduce((best, step, i) => (Math.abs(step.left - left) <= Math.abs(steps[best].left - left) ? i : best), 0);
