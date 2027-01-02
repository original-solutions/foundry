import { providerLabel } from "./accounts";
import type { CouncilVote } from "./generated/wire";

export const voterOf = ({ provider, model }: Pick<CouncilVote, "provider" | "model">) => `${providerLabel(provider)} · ${model}`;

export const choiceOf = (choices: string[], choice: number | undefined) => (choice === undefined ? "The person" : `${choice}. ${choices[choice - 1] ?? "a choice that was not offered"}`);
