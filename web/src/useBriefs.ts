import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useMemo, useRef } from "react";
import { sessionBriefs, type AnyRecord, type Briefs } from "./api";
import { addsSteps, sessionGlyph } from "./labels";
import { pollEvery } from "./poll";

export const BRIEFS_EVERY = 2000;

const none: Briefs = {};
const key = ["briefs"];

export function useBriefs(records: AnyRecord[]): Briefs {
  const sessions = records.flatMap((r) => (r.kind === "session" && !r.deleted ? [r.body] : []));
  const states = sessions.map((s) => `${s.id}:${s.state}`).join(",");
  const working = sessions.some((s) => addsSteps.includes(sessionGlyph[s.state]));
  const client = useQueryClient();
  const { data, isError } = useQuery({
    queryKey: key,
    queryFn: sessionBriefs,
    enabled: sessions.length > 0,
    refetchInterval: pollEvery(BRIEFS_EVERY, working),
    retry: false,
  });
  const last = useRef(states);
  useEffect(() => {
    if (last.current === states) return;
    last.current = states;
    void client.invalidateQueries({ queryKey: key, exact: true });
  }, [states, client]);
  return useMemo(() => {
    if (!data) return none;
    if (!isError) return data;
    return Object.fromEntries(Object.entries(data).map(([id, brief]) => [id, { ...brief, now: null }]));
  }, [data, isError]);
}
