import type { PromptView, ReviewGateView } from "./generated/rest";
import prompts from "./generated/review-prompts.json" with { type: "json" };

type PersonaId = keyof typeof prompts.personas;

const ORDER: PersonaId[] = [
  "bug-analyst",
  "blind-reader",
  "test-coverage",
  "test-integrity",
  "design-system",
  "spec-traceability",
  "technical-quality",
  "security",
  "reliability",
  "api-contract",
  "adversarial",
];

const prompted = (default_prompt: string, prompt = default_prompt): PromptView => ({ default_prompt, prompt, edited: prompt !== default_prompt });

export function gateView({ off = ["test-integrity"], edited = {}, built_in = false, built_in_refused }: { off?: string[]; edited?: Record<string, string>; built_in?: boolean; built_in_refused?: string } = {}): ReviewGateView {
  return {
    built_in,
    ...(built_in_refused && { built_in_refused }),
    personas: ORDER.map((id) => ({ id, name: prompts.personas[id].name, on: !off.includes(id), ...prompted(prompts.personas[id].prompt, edited[id]) })),
    shared: prompted(prompts.shared, edited.shared),
    checker: prompted(prompts.checker, edited.checker),
  };
}
