import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { allAttention, type Attention, type AttentionItem } from "../attention/attention";
import { pollEvery } from "../poll";

export const ATTENTION_EVERY = 2000;

export const flowAttentionKey = ["flow", "attention"];

const attentionQuery = {
  queryKey: flowAttentionKey,
  queryFn: allAttention,
  refetchInterval: pollEvery(ATTENTION_EVERY, true),
  retry: false,
};

export const useAttention = (enabled = true): Attention | undefined => useQuery({ ...attentionQuery, enabled }).data;

export const useAllAttention = (enabled = true): AttentionItem[] | undefined => useAttention(enabled)?.items;

const undismissed = ({ items }: Attention) => items.filter((item) => item.dismissed !== true);

export function useFlowAttention(): { items: AttentionItem[] | undefined; error: Error | null } {
  const { data, error } = useQuery({ ...attentionQuery, select: undismissed });
  return { items: data, error: data === undefined ? error : null };
}

export function useSteadyAttention(steady: boolean): AttentionItem[] | undefined {
  const items = useAllAttention();
  const client = useQueryClient();
  const [held, setHeld] = useState<{ items: AttentionItem[] | undefined }>();
  if (!steady && held === undefined) setHeld({ items });
  const holding = held !== undefined;
  useEffect(() => {
    if (!steady || !holding) return;
    let on = true;
    void client.refetchQueries({ queryKey: flowAttentionKey, exact: true }).then(() => {
      if (on) setHeld(undefined);
    });
    return () => {
      on = false;
    };
  }, [steady, holding, client]);
  return held === undefined ? items : held.items;
}
