import { useQuery } from "@tanstack/react-query";
import { get } from "./api";
import type { CouncilMembers, CouncilReviewSeats } from "./generated/rest";
import { readinessFacts } from "./memberFields";
import type { Fleet } from "./memberParts";

export interface Check {
  state: "checking" | "failed" | "ready" | "missing";
  title: string;
  detail?: string;
}

export const useCouncilCheck = (kind: "members" | "seats", state: Fleet["state"], held: unknown) =>
  useQuery({
    queryKey: [`council-${kind}`, state.settings.seq, held, readinessFacts(state)],
    queryFn: async () => (await get(`/api/council/${kind}`)) as CouncilMembers | CouncilReviewSeats,
    retry: false,
    placeholderData: (previous) => previous,
  });

function readAnswer(said: string): Pick<Check, "title" | "detail"> {
  const at = said.indexOf(": ");
  if (at < 0) return { title: said };
  const detail = said.slice(at + 2);
  return { title: `${said.slice(0, at)}.`, detail: `${detail.charAt(0).toUpperCase()}${detail.slice(1)}` };
}

export function useReadiness(kind: "members" | "seats", state: Fleet["state"], held: unknown): Check {
  const asked = useCouncilCheck(kind, state, held);
  if (asked.isError) return { state: "failed", title: `Foundry could not check the ${kind}.` };
  if (!asked.isSuccess) return { state: "checking", title: `Checking the ${kind}…` };
  return asked.data.missing ? { state: "missing", ...readAnswer(asked.data.missing) } : { state: "ready", title: "" };
}
