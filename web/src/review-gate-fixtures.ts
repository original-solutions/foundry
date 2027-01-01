import type { PromptView, ReviewGateView } from "./generated/rest";
import prompts from "./generated/review-prompts.json";

const prompted = (default_prompt: string, prompt = default_prompt): PromptView => ({ default_prompt, prompt, edited: prompt !== default_prompt });

export function gateView({ off = ["test-integrity"], edited = {}, built_in = false }: { off?: string[]; edited?: Record<string, string>; built_in?: boolean } = {}): ReviewGateView {
  return {
    built_in,
    personas: Object.entries(prompts.personas).map(([id, { name, prompt }]) => ({ id, name, on: !off.includes(id), ...prompted(prompt, edited[id]) })),
    shared: prompted(prompts.shared, edited.shared),
    checker: prompted(prompts.checker, edited.checker),
  };
}
