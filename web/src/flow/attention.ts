import { useQuery } from "@tanstack/react-query";
import { get } from "../api";
import type { AttentionItem } from "../attention/attention";
import { ATTENTION_EVERY } from "../attention/AttentionList";
import { pollEvery } from "../poll";

export const flowAttentionKey = ["flow", "attention"];

async function allItems(): Promise<AttentionItem[]> {
  const json = await get("/api/attention");
  return Array.isArray(json.items) ? (json.items as AttentionItem[]) : [];
}

export function useFlowAttention(): { items: AttentionItem[] | undefined; error: Error | null } {
  const { data, error } = useQuery({
    queryKey: flowAttentionKey,
    queryFn: allItems,
    refetchInterval: pollEvery(ATTENTION_EVERY, true),
    retry: false,
  });
  return { items: data, error: data === undefined ? error : null };
}
