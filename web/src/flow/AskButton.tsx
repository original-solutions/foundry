import { useMutation, useMutationState, useQueryClient } from "@tanstack/react-query";
import type { ComponentType } from "react";
import { forgetNow, forgetUnheld, settled, useForgetRefused } from "./forgetRefused";
import { look } from "./look";
import { TONE } from "./needText";

export type Ask = {
  key: string;
  send: (run: string) => Promise<void>;
  Icon?: ComponentType<{ className?: string }>;
  words: { idle: string; sending: string; sent: string };
};

const keyOf = (ask: Ask, run: string) => [ask.key, run];

function useAskState(ask: Ask, run: string) {
  const states = useMutationState({ filters: { mutationKey: keyOf(ask, run) }, select: (m) => m.state });
  const last = states.at(-1);
  return {
    sent: states.some((s) => s.status === "success"),
    sending: last?.status === "pending",
    failed: last?.status === "error" ? last.error : null,
  };
}

export function AskButton({ ask, run }: { ask: Ask; run: string }) {
  const client = useQueryClient();
  const mutationKey = keyOf(ask, run);
  const press = useMutation({ mutationKey, mutationFn: ask.send, onSettled: () => forgetUnheld(client, mutationKey) });
  useForgetRefused(mutationKey, settled);
  const { sent, sending } = useAskState(ask, run);
  return (
    <button
      type="button"
      disabled={sent || sending}
      onClick={() => {
        forgetNow(client, mutationKey);
        press.reset();
        press.mutate(run);
      }}
      className={`${look(true)} gap-1.5 disabled:opacity-60`}
    >
      {ask.Icon && <ask.Icon className="size-3.5 shrink-0 max-md:size-4" />}
      {sent ? ask.words.sent : sending ? ask.words.sending : ask.words.idle}
    </button>
  );
}

export function AskRefusal({ ask, run }: { ask: Ask; run: string }) {
  const { failed } = useAskState(ask, run);
  if (!failed) return null;
  return (
    <p role="alert" className={`min-w-0 text-xs wrap-anywhere ${TONE.err}`}>
      {failed.message}
    </p>
  );
}
