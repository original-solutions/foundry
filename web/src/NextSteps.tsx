import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { changesQuery } from "./changesRead";
import type { Located } from "./fleet";
import { nextSteps, type NextStep } from "./next";
import { gone, pollEvery } from "./poll";
import { CHECKS_EVERY, shippingQuery } from "./shippingRead";

export function offersNext(located: Located | undefined, here: string | undefined): boolean {
  return !!located?.session && located.glyph === "ready" && here !== undefined && located.machine.id === here;
}

const looks = {
  header: {
    row: "flex shrink-0 items-center gap-1.5",
    chip: "h-7 rounded-full px-2.5 text-xs",
  },
  card: {
    row: "flex flex-wrap items-center gap-1.5",
    chip: "h-7 rounded-full px-2.5 text-xs",
  },
  keys: {
    row: "contents",
    chip: "h-9 shrink-0 rounded-md px-3 text-sm",
  },
};

export function NextSteps({ workspace, name, send, look }: { workspace: string; name: string; send: (prompt: string) => Promise<void> | void; look: keyof typeof looks }) {
  const client = useQueryClient();
  const kept = (queryKey: readonly unknown[]) => ({
    enabled: (query: { state: { error: Error | null } }) => !gone(query.state.error),
    ...(gone(client.getQueryState(queryKey)?.error) && { gcTime: Infinity }),
    notifyOnChangeProps: ["data", "error"] as ("data" | "error")[],
  });
  const { data: changes } = useQuery({ ...changesQuery(workspace), ...kept(changesQuery(workspace).queryKey), staleTime: 0, retry: false });
  const { data: shipping } = useQuery({
    ...shippingQuery(workspace),
    ...kept(shippingQuery(workspace).queryKey),
    staleTime: 0,
    retry: false,
    refetchInterval: (query) => pollEvery(CHECKS_EVERY, query.state.data?.pr?.state === "open" && query.state.data.pr.checks === "pending")(query),
  });
  const steps = changes ? nextSteps(changes, shipping) : [];
  return <StepChips steps={steps} name={name} send={send} look={look} />;
}

export function StepChips({ steps, name, send, look }: { steps: NextStep[]; name: string; send: (prompt: string) => Promise<void> | void; look: keyof typeof looks }) {
  const offered = steps.map((s) => `${s.label}\n${s.prompt}`).join("\0");
  const [press, setPress] = useState<{ label: string; offered: string } | null>(null);
  const sent = press !== null && press.offered === offered ? press.label : null;
  const [failed, setFailed] = useState(false);
  if (steps.length === 0) return null;
  const pick = async (step: NextStep) => {
    setPress({ label: step.label, offered });
    setFailed(false);
    try {
      await send(step.prompt);
    } catch {
      setPress(null);
      setFailed(true);
    }
  };
  const { row, chip } = looks[look];
  return (
    <div role="group" aria-label={`Next for ${name}`} className={row}>
      <span className="flex shrink-0 items-center gap-1 pr-0.5 text-[10px] font-medium tracking-wide text-emerald-400 uppercase">
        <svg viewBox="0 0 16 16" className="size-3" fill="currentColor" aria-hidden="true">
          <path d="M8 1.5 9.4 6.6 14.5 8 9.4 9.4 8 14.5 6.6 9.4 1.5 8 6.6 6.6Z" />
        </svg>
        Next
      </span>
      {steps.map((step) => (
        <button
          key={step.label}
          type="button"
          title={`Ask ${name}: ${step.prompt}`}
          disabled={sent !== null}
          onPointerDown={(e) => e.preventDefault()}
          onClick={() => void pick(step)}
          className={`${chip} font-medium whitespace-nowrap ring-1 transition-colors active:scale-95 disabled:opacity-50 ${
            step.urgent
              ? "bg-red-400/10 text-red-300 ring-red-400/40 hover:bg-red-400/20"
              : "bg-emerald-400/10 text-emerald-300 ring-emerald-400/40 hover:bg-emerald-400/20"
          } ${sent === step.label ? "animate-pulse" : ""}`}
        >
          {step.label}
        </button>
      ))}
      {failed && (
        <span role="alert" title={`Could not reach ${name}`} className="shrink-0 text-xs text-amber-400">
          Not sent
        </span>
      )}
    </div>
  );
}
