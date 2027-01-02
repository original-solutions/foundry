import { useQuery } from "@tanstack/react-query";
import { get } from "./api";
import { voterOf } from "./councilVote";
import type { CouncilVotes } from "./generated/rest";
import { Alert, card, heading, narrowHeading, small } from "./memberParts";
import { BOARD_BUSY_EVERY, pollEvery, useRereadOnChange } from "./poll";

const QUERY = ["council-votes"];
const ASKED = new Intl.DateTimeFormat("en-GB", { day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit", hourCycle: "h23" });

export function CouncilPastVotes({ signal, narrow }: { signal: string; narrow: boolean }) {
  const { data, isError } = useQuery({
    queryKey: QUERY,
    queryFn: async () => (await get("/api/council/votes")) as CouncilVotes,
    refetchInterval: (query) => pollEvery(BOARD_BUSY_EVERY, query.state.status === "error")(query),
  });
  useRereadOnChange(QUERY, signal);
  const unread = isError && !data;
  if (!unread && !data?.votes.length) return null;
  return (
    <section aria-label="Past votes" data-testid="past-votes" className={narrow ? "mt-6" : "mt-8"}>
      <h2 className={narrow ? narrowHeading : heading}>Past votes</h2>
      {unread && <Alert className="mt-3.5">Foundry could not read the past votes.</Alert>}
      {data && (
        <ul aria-label="Past votes" className="mt-3.5 flex flex-col gap-3">
          {data.votes.map(({ at, question, votes }, entry) => (
            <li key={data.votes.length - entry}>
              <article className={`${narrow ? "rounded-xl px-4 pt-3.5 pb-4" : "rounded-[10px] px-[22px] pt-[18px] pb-5"} ${card}`}>
                <time dateTime={at} className={`block leading-4 ${small}`}>
                  {ASKED.format(new Date(at))}
                </time>
                <h3 className="mt-2 text-[15px] leading-[20px] font-semibold break-words text-(--set-text)">{question}</h3>
                <ul aria-label="Votes" className="mt-3.5 flex flex-col gap-2">
                  {votes.map(({ provider, model, choice }, member) => (
                    <li key={member} className="flex flex-wrap gap-x-3 gap-y-1 rounded-[7px] bg-(--set-raised) px-3 py-2.5">
                      <span className={`min-w-0 break-words ${small}`}>{voterOf({ provider, model })}</span>
                      <span className="min-w-0 text-[13px] font-semibold break-words text-(--set-accent-text)">{choice ?? "The person"}</span>
                    </li>
                  ))}
                </ul>
              </article>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
