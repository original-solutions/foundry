import { providerLabel } from "./accounts";
import type { CouncilAbsent, CouncilVote } from "./generated/wire";

export const voterOf = ({ provider, model }: Pick<CouncilVote, "provider" | "model">) => `${providerLabel(provider)} · ${model}`;

export const choiceOf = (choices: string[], choice: number | undefined) => (choice === undefined ? "The person" : `${choice}. ${choices[choice - 1] ?? "a choice that was not offered"}`);

export function ranLine(ran: number, missing: CouncilAbsent[] | undefined, called: "members" | "seats"): string | undefined {
  if (!missing || missing.length === 0) return undefined;
  const reasons = new Set(missing.map(({ provider, reason }) => `${providerLabel(provider)}: ${reason}.`));
  return [`${ran} of ${ran + missing.length} ${called} ran.`, ...reasons].join(" ");
}
