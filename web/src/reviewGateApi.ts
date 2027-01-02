import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { get, post, refused } from "./api";
import type { FleetState } from "./fleet";
import type { PromptView, ReviewGateView } from "./generated/rest";
import type { Change } from "./reviewDiff";

const path = "/api/review-gate/settings";

export const reviewGateKey = ["review-gate"];

const isPrompt = (value: unknown): value is PromptView => typeof value === "object" && value !== null && typeof (value as PromptView).prompt === "string" && typeof (value as PromptView).default_prompt === "string";

function viewOf(json: Record<string, unknown>): ReviewGateView {
  if (!Array.isArray(json.personas) || !isPrompt(json.shared) || !isPrompt(json.checker)) throw new Error("This daemon gives no review gate settings.");
  return json as unknown as ReviewGateView;
}

export const readReviewGate = async (): Promise<ReviewGateView> => viewOf(await get(path));

export function useReviewGate({ settings, protocols }: Pick<FleetState, "settings" | "protocols">) {
  const { data, error, isPlaceholderData, refetch } = useQuery({ queryKey: [...reviewGateKey, settings.seq, protocols], queryFn: readReviewGate, retry: false, placeholderData: (previous) => previous });
  const [last, setLast] = useState(data);
  if (data && data !== last) setLast(data);
  return { view: data ?? last, behind: error !== null || data === undefined || isPlaceholderData, error, refetch };
}

export const personasOn = (view: ReviewGateView) => view.personas.filter((one) => one.on).length;

export const reviewGateSummary = (view: ReviewGateView | undefined) => view && `${personasOn(view)} of ${view.personas.length} personas`;

export type GateValues = Record<string, boolean | string>;

export const onKey = (id: string) => `personas.${id}.on`;
export const promptKey = (id: string) => `personas.${id}.prompt`;

export const gateValues = (view: ReviewGateView): GateValues => ({
  built_in: view.built_in,
  ...Object.fromEntries(
    view.personas.flatMap(({ id, on, prompt }): [string, boolean | string][] => [
      [onKey(id), on],
      [promptKey(id), prompt],
    ]),
  ),
  shared: view.shared.prompt,
  checker: view.checker.prompt,
});

export const sameText = (a: string, b: string) => a.trim() === b.trim();

const length = (text: string) => `edited, ${text.trim().length.toLocaleString("en-US")} characters`;

const textSays = (text: string, standard: string) => (text.trim() === "" ? "empty" : sameText(text, standard) ? "default" : length(text));

export function gateChanges(view: ReviewGateView, saved: GateValues, draft: GateValues): Change[] {
  const onOff = (key: string, label: string): Change[] => (saved[key] === draft[key] ? [] : [{ key, label, before: saved[key] ? "on" : "off", after: draft[key] ? "on" : "off" }]);
  const text = (key: string, label: string, standard: string): Change[] => {
    const [before, after] = [String(saved[key]), String(draft[key])];
    return sameText(before, after) ? [] : [{ key, label, before: textSays(before, standard), after: textSays(after, standard) }];
  };
  return [
    ...onOff("built_in", "Built-in review"),
    ...view.personas.flatMap(({ id, name, default_prompt }) => [...onOff(onKey(id), name), ...text(promptKey(id), `${name} prompt`, default_prompt)]),
    ...text("shared", "Shared rules", view.shared.default_prompt),
    ...text("checker", "Checker", view.checker.default_prompt),
  ];
}

interface GatePatch {
  built_in?: boolean;
  personas?: Record<string, { on?: boolean; prompt?: string | null }>;
  shared?: string | null;
  checker?: string | null;
}

export function gatePatch(view: ReviewGateView, draft: GateValues, changed: string[]): GatePatch {
  const patch: GatePatch = {};
  const orDefault = (text: string, standard: string) => (sameText(text, standard) ? null : text);
  if (changed.includes("built_in")) patch.built_in = draft.built_in === true;
  for (const { id, default_prompt } of view.personas) {
    const one = {
      ...(changed.includes(onKey(id)) && { on: draft[onKey(id)] === true }),
      ...(changed.includes(promptKey(id)) && { prompt: orDefault(String(draft[promptKey(id)]), default_prompt) }),
    };
    if (Object.keys(one).length > 0) patch.personas = { ...patch.personas, [id]: one };
  }
  for (const key of ["shared", "checker"] as const) if (changed.includes(key)) patch[key] = orDefault(String(draft[key]), view[key].default_prompt);
  return patch;
}

export async function saveReviewGate(patch: GatePatch): Promise<ReviewGateView> {
  const { status, json } = await post(path, patch);
  if (status !== 200) throw refused(status, json);
  return viewOf(json);
}

export function questionOf(prompt: string): string {
  const lines = prompt
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line !== "");
  const bold = lines.map((line) => /^\*\*(.+)\*\*$/.exec(line)?.[1]).find((line) => line !== undefined);
  return bold ?? lines[0] ?? "";
}
