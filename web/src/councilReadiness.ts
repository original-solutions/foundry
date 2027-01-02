import { useQuery } from "@tanstack/react-query";
import { get } from "./api";
import type { CouncilMembers, CouncilReviewSeats } from "./generated/rest";
import { readinessFacts } from "./memberFields";
import type { Fleet } from "./memberParts";
import { pollEvery } from "./poll";

export interface Check {
  state: "checking" | "failed" | "ready" | "missing";
  title: string;
  detail?: string;
  notice?: Pick<Check, "title" | "detail">;
}

interface Answers {
  members: CouncilMembers;
  seats: CouncilReviewSeats;
}

export const useCouncilCheck = <Kind extends keyof Answers>(kind: Kind, state: Fleet["state"], held: unknown, every?: number) =>
  useQuery({
    queryKey: [`council-${kind}`, state.settings.seq, held, readinessFacts(state)],
    queryFn: async () => (await get(`/api/council/${kind}`)) as Answers[Kind],
    retry: false,
    placeholderData: (previous) => previous,
    refetchInterval: every !== undefined && pollEvery(every, true),
  });

function readAnswer(said: string): Pick<Check, "title" | "detail"> {
  const at = said.indexOf(": ");
  if (at < 0) return { title: said };
  const detail = said.slice(at + 2);
  return { title: `${said.slice(0, at)}.`, detail: `${detail.charAt(0).toUpperCase()}${detail.slice(1)}` };
}

export function readNotice(said: string): NonNullable<Check["notice"]> {
  const at = said.indexOf(". ");
  return at < 0 ? { title: said } : { title: said.slice(0, at + 1), detail: said.slice(at + 2) };
}

export function useReadiness(kind: keyof Answers, state: Fleet["state"], held: unknown): Check {
  const asked = useCouncilCheck(kind, state, held);
  if (asked.isError) return { state: "failed", title: `Foundry could not check the ${kind}.` };
  if (!asked.isSuccess) return { state: "checking", title: `Checking the ${kind}…` };
  if (asked.data.missing) return { state: "missing", ...readAnswer(asked.data.missing) };
  return { state: "ready", title: "", notice: asked.data.notice ? readNotice(asked.data.notice) : undefined };
}
