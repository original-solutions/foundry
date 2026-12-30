import { refused } from "./api";

export type Answered = { kind: "answered"; status: number; json: Record<string, unknown> };

export type Outcome = Answered | { kind: "dropped" };

export type SentCall = { kind: "out" } | Outcome;

export const outcomeOf = (call: Promise<{ status: number; json: Record<string, unknown> }>): Promise<Outcome> =>
  call.then(
    ({ status, json }) => ({ kind: "answered", status, json }),
    () => ({ kind: "dropped" }),
  );

export const knownOutcome = (call: { kind: string }): call is Answered => call.kind === "answered" && (call as Answered).status !== 504;

export function callSays(call: SentCall): { text: string; tone: string } {
  if (call.kind === "out") return { text: "Sending…", tone: "text-neutral-400" };
  if (!knownOutcome(call)) return { text: "Sent, outcome unknown", tone: "text-amber-300" };
  const error = refused(call.status, call.json).message;
  if (call.status === 503) return { text: `Not sent: ${error}`, tone: "text-amber-300" };
  return { text: `Failed: ${error}`, tone: "text-red-300" };
}
