import { type MutationState, useMutation, useMutationState, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useEffect, useState } from "react";
import { type QueueAct, queueRun } from "../api";
import type { QueueHold, RunQueue } from "../generated/wire";
import { button, Modal, primaryButton } from "../Modal";
import { ChecksButtons, ChecksRefusals } from "./ChecksButtons";
import { forgetNow, settled, useForgetRefused } from "./forgetRefused";
import { LucideGitMerge } from "./icons";
import { BUTTON, look } from "./look";
import { TONE } from "./needText";
import { ResolveButton, ResolveRefusal } from "./ResolveButton";

type Do = QueueAct["do"];
type Sent = { act: QueueAct; seen: string };

const OFFERED: Record<Do, RunQueue["state"][]> = { add: ["person"], next: ["waiting"], "take-out": ["testing", "waiting"] };

const RESOLVES: RunQueue["state"][] = ["out", "person"];

const placed = (place: number | undefined) => (place === undefined ? undefined : `${place} in the queue`);

const withReason = (words: string, why: string | undefined, by: string) => (why ? `${words}${by}${why}` : words);

const besidePress = (holds: QueueHold[]) => holds.filter((hold) => hold.key !== "press");

const textOf = (holds: QueueHold[]) => holds.map((hold) => hold.text).join(" ");

function personLine(holds: QueueHold[]): string {
  const others = besidePress(holds);
  return holds.length > 0 && others.length === 0 ? textOf(holds) : withReason("Waits for you", textOf(others), ": ");
}

function lineOf(queue: RunQueue): string {
  switch (queue.state) {
    case "testing":
      return ["Testing", placed(queue.place)].filter(Boolean).join(" · ");
    case "waiting":
      return withReason(placed(queue.place) ?? "In the queue", queue.why, " · ");
    case "person":
      return personLine(queue.holds ?? []);
    case "out":
      return withReason("Not in the queue", queue.why, ": ");
    case "unknown":
      return "A newer Foundry set this card's place in the queue, and this one cannot read it.";
  }
}

const over = (state: Pick<MutationState<unknown, Error, Sent>, "status" | "variables">, queue: RunQueue, seen: string) => {
  if (!state.variables) return false;
  if (state.status === "success") return state.variables.seen !== seen;
  return state.status === "error" && !OFFERED[state.variables.act.do].includes(queue.state);
};

export function QueueActions({ run, queue, url, pr, title, peek, conflict = false, check }: { run: string; queue: RunQueue; url: string; pr: number | undefined; title: string; peek: boolean; conflict?: boolean; check: ReactNode }) {
  const [asking, setAsking] = useState<{ head: string; holds: QueueHold[] }>();
  const client = useQueryClient();
  const mutationKey = ["flow-queue", run];
  const send = useMutation({ mutationKey, mutationFn: ({ act }: Sent) => queueRun(run, act) });
  useForgetRefused(mutationKey, settled);
  const seen = JSON.stringify(queue);
  const all = useMutationState({ filters: { mutationKey }, select: (m) => m.state as MutationState<unknown, Error, Sent> });
  const states = all.filter((state) => !over(state, queue, seen));
  const left = all.length > states.length;
  useEffect(() => {
    if (!left) return;
    const cache = client.getMutationCache();
    for (const m of cache.findAll({ mutationKey: ["flow-queue", run], predicate: (m) => over(m.state as MutationState<unknown, Error, Sent>, queue, seen) })) cache.remove(m);
  }, [client, run, queue, seen, left]);
  if (asking && queue.state !== "person") setAsking(undefined);
  const pending = states.find((state) => state.status === "pending")?.variables?.act.do;
  const did = (what: Do) => states.some((state) => state.status === "success" && state.variables?.act.do === what);
  const last = states.at(-1);
  const failed = last?.status === "error" ? last.error : null;
  const offers = (what: Do) => OFFERED[what].includes(queue.state);
  const resolves = conflict && RESOLVES.includes(queue.state);
  const repairs = queue.checks_failed === true && !conflict;
  const press = (act: QueueAct) => {
    forgetNow(client, mutationKey);
    send.mutate({ act, seen });
  };
  const through = besidePress(asking?.holds ?? []);
  const marked = queue.next === true || did("next");
  return (
    <div className="flex flex-col gap-1 pt-1">
      <p data-queue-line className={`text-xs leading-[17px] break-words ${queue.state === "person" ? TONE.warn : "text-(--flow-muted)"}`}>
        {lineOf(queue)}
      </p>
      <div data-actions className="flex flex-wrap gap-1.5 max-md:gap-2">
        {offers("add") && (
          <button
            type="button"
            disabled={did("add") || pending !== undefined}
            onClick={() => {
              forgetNow(client, mutationKey);
              setAsking({ head: queue.head, holds: queue.holds ?? [] });
            }}
            className={`${BUTTON} gap-1.5 bg-(--flow-ok) text-(--flow-on-accent) disabled:opacity-60 max-md:flex-1`}
          >
            <LucideGitMerge className="size-3.5 shrink-0 max-md:size-4" />
            {pending === "add" ? "Adding…" : did("add") ? "Added" : "Add to queue"}
          </button>
        )}
        {resolves && <ResolveButton run={run} />}
        {offers("next") && (
          <button type="button" disabled={marked || pending !== undefined} onClick={() => press({ do: "next" })} className={`${look(true)} disabled:opacity-60`}>
            {pending === "next" ? "Marking…" : marked ? "Marked to merge next" : "Merge next"}
          </button>
        )}
        {peek && offers("take-out") && (
          <button type="button" disabled={did("take-out") || pending !== undefined} onClick={() => press({ do: "take-out" })} className={`${look(false)} disabled:opacity-60`}>
            {pending === "take-out" ? "Taking out…" : did("take-out") ? "Taken out" : "Take out of the queue"}
          </button>
        )}
        {repairs && <ChecksButtons run={run} />}
        <a href={url} target="_blank" rel="noreferrer" className={look(false)}>
          Open PR
        </a>
      </div>
      {failed && (
        <p role="alert" className={`min-w-0 text-xs wrap-anywhere ${TONE.err}`}>
          {failed.message}
        </p>
      )}
      {resolves && <ResolveRefusal run={run} />}
      {repairs && <ChecksRefusals run={run} />}
      {asking && (
        <Modal open onOpenChange={(open) => !open && setAsking(undefined)} title={`Add PR #${pr} to the queue?`} description={title} wide>
          {through.length > 0 && (
            <ul aria-label="What this lets through" className="mt-3 flex list-disc flex-col gap-1 pl-5 text-sm wrap-anywhere text-neutral-200">
              {through.map((hold) => (
                <li key={hold.key}>{hold.text}</li>
              ))}
            </ul>
          )}
          {check}
          <div className="mt-3 flex justify-end gap-2">
            <button type="button" onClick={() => setAsking(undefined)} className={button}>
              Cancel
            </button>
            <button
              type="button"
              onClick={() => {
                setAsking(undefined);
                press({ do: "add", head: asking.head, waives: asking.holds.map((hold) => hold.key) });
              }}
              className={primaryButton}
            >
              Add to queue
            </button>
          </div>
        </Modal>
      )}
    </div>
  );
}
