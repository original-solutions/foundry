import { useQuery } from "@tanstack/react-query";
import { allAttention, type AttentionItem } from "../attention/attention";
import { ATTENTION_EVERY } from "../attention/AttentionList";
import { pollEvery } from "../poll";

export const flowAttentionKey = ["flow", "attention"];

export function useFlowAttention(): { items: AttentionItem[] | undefined; error: Error | null } {
  const { data, error } = useQuery({
    queryKey: flowAttentionKey,
    queryFn: allAttention,
    refetchInterval: pollEvery(ATTENTION_EVERY, true),
    retry: false,
  });
  return { items: data, error: data === undefined ? error : null };
}
