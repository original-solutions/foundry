import { useQuery } from "@tanstack/react-query";
import { useContext } from "react";
import { factoryOverview, type LiveRun, runEvents } from "../api";
import { factoryKey, issueShown } from "../factory";
import { offlineNamed, type MachineView } from "../fleet";
import { couldNot, listed, plural } from "../labels";
import { useRereadOnChange } from "../poll";
import { useNow } from "../StepsPanel";
import { activityText, titleOf } from "./cardText";
import { type GateAttempt, gateLog, type GatePart as Part, type GatePartKey, type GatePartState, leftOf } from "./gateLog";
import { ageText, attemptOf, type FlowCard, liveOf } from "./place";
import { CROSS, StatusMark, TICK } from "./StatusMark";
import { FlowBoardContext, useShowCard } from "./useFlowBoard";

const MONO = "font-flow-mono text-[11px]";
const EARLIER = 3;

const NAMES: Record<GatePartKey, { row: string; wait: string }> = {
  suite: { row: "Test suite", wait: "the test suite" },
  checks: { row: "GitHub checks", wait: "GitHub checks" },
  criteria: { row: "Acceptance criteria", wait: "the acceptance criteria" },
  review: { row: "Review", wait: "the review" },
  council: { row: "Council review", wait: "the council's review" },
  ruling: { row: "Director's ruling", wait: "the Director's ruling" },
};

const FAILED_BY: Record<string, string> = {
  command: "failed at the test suite",
  checks: "failed at GitHub checks",
  receipt: "failed at the acceptance criteria",
  review: "failed at the review",
  conflict: "ended on a conflict with the base branch",
};

type Look = GatePartState | "todo";

const LOOKS: Record<Look, { mark: string; path: string; name: string; word: string }> = {
  passed: { mark: "text-(--flow-ok)", path: TICK, name: "text-(--flow-text)", word: "passed" },
  failed: { mark: "text-(--flow-err)", path: CROSS, name: "text-(--flow-text)", word: "failed" },
  running: { mark: "text-(--flow-accent-text)", path: "M8 3.5a4.5 4.5 0 1 0 4.5 4.5M8 8V5.6M8 8l1.8 1.2", name: "font-semibold text-(--flow-text)", word: "in progress" },
  again: { mark: "text-(--flow-warn)", path: "M12 8a4 4 0 1 1-1.3-3M12 3.4V6H9.4", name: "font-semibold text-(--flow-text)", word: "to be tried again" },
  stopped: { mark: "text-(--flow-dim)", path: "M5 8h6", name: "text-(--flow-muted)", word: "stopped" },
  todo: { mark: "text-(--flow-dim)", path: "M8 4.5a3.5 3.5 0 1 0 0 7a3.5 3.5 0 1 0 0-7", name: "text-(--flow-muted)", word: "not started" },
};

const short = (sha: string) => sha.slice(0, 7);

const outcomeOf = (attempt: GateAttempt): string => {
  if (attempt.ended === "failed") return FAILED_BY[attempt.by ?? ""] ?? "failed";
  if (attempt.ended === "moved") return "ended when new commits arrived";
  return attempt.ended === "ready" ? "passed" : "ended";
};

function machineName(id: string | undefined, machines: MachineView[]): string | undefined {
  const machine = machines.find((one) => one.id === id);
  return machine && offlineNamed(machine.name, machine.status === "offline");
}

function answerOf(now: GateAttempt | undefined, live: LiveRun, gating: boolean, machines: MachineView[]): { text: string; tone: string; inParts?: boolean } {
  const plain = "text-(--flow-text)";
  if (live.activity === "gate_slot" || now?.queued) return { text: "Waiting for a gate machine", tone: "text-(--flow-warn)" };
  if (now?.trouble) return { text: "The gate could not run, so the factory tries it again", tone: "text-(--flow-warn)" };
  if (now?.ended === "failed") return { text: `Attempt ${now.n} ${outcomeOf(now)}`, tone: "text-(--flow-err)" };
  if (now?.ended === "moved") return { text: `Attempt ${now.n} ${outcomeOf(now)}`, tone: plain };
  if (now?.ended === "ready") return { text: "The gate passed", tone: "text-(--flow-ok)" };
  const running = (now?.parts ?? []).filter(({ state }) => state === "running").map(({ key }) => NAMES[key].wait);
  if (gating && running.length > 0) return { text: `Waiting for ${listed(running)}`, tone: plain, inParts: true };
  return { text: activityText(live, machines) ?? "Between two parts of the gate", tone: plain };
}

function Row({ look, name, note, url, time }: { look: Look; name: string; note?: string; url?: string; time?: string }) {
  const { mark, path, name: nameLook, word } = LOOKS[look];
  return (
    <li data-gate-part={look} className="flex items-start gap-2 text-xs leading-4">
      <StatusMark path={path} className={mark} />
      <span className="flex min-w-0 flex-1 flex-wrap gap-x-2">
        <span className={nameLook}>{name}</span>
        <span className="sr-only">{word}</span>
        {note && <span className="min-w-0 break-words text-(--flow-muted)">{note}</span>}
        {url && (
          <a href={url} target="_blank" rel="noreferrer" aria-label={`Read it on GitHub: ${name}`} className="text-(--flow-muted) underline decoration-(--flow-dim) underline-offset-2 hover:text-(--flow-text)">
            Read it
          </a>
        )}
      </span>
      {time && <span className={`shrink-0 text-(--flow-muted) ${MONO}`}>{time}</span>}
    </li>
  );
}

function PartRow({ part, live, now }: { part: Part; live: LiveRun; now: number }) {
  const open = part.state === "running" || part.state === "again";
  const time = open ? `${ageText(now - part.from)} so far` : part.to === undefined ? undefined : ageText(part.to - part.from);
  const url = part.url ?? (part.key === "checks" && live.pr_url ? `${live.pr_url}/checks` : undefined);
  return <Row look={part.state} name={NAMES[part.key].row} note={part.note} url={url} time={time} />;
}

function Room({ card, machines, now }: { card: FlowCard; machines: MachineView[]; now: number }) {
  const board = useContext(FlowBoardContext);
  const { data } = useQuery({ queryKey: factoryKey, queryFn: factoryOverview, enabled: false });
  const showCard = useShowCard();
  const max = data?.settings.max_gates;
  const all = Object.values(board?.columns ?? {}).flat();
  const held = all.filter((one) => liveOf(one)?.holds_gate === true);
  const others = all.filter((one) => one.key !== card.key && one.waitsForGateSlot).length;
  if (max === undefined) return null;
  return (
    <div className="flex flex-col gap-1.5 rounded-md bg-(--flow-raised) px-3 py-2.5 text-xs leading-4">
      <p className="text-(--flow-text)">
        {held.length < max ? `${held.length} of ${max} gate slots ${held.length === 1 ? "is" : "are"} taken, so it waits for a machine with room` : `All ${max} gate slots are taken, so it waits for one of these to end`}
        {others > 0 && <span className="text-(--flow-muted)">{` · ${plural(others, "other run")} ${others === 1 ? "waits" : "wait"} too`}</span>}
      </p>
      {held.length > 0 && (
        <ul aria-label="Runs that hold a gate slot" className="flex flex-col">
          {held.map((one) => {
            const run = liveOf(one);
            const since = run?.gate_at;
            const said = [machineName(run?.gate_machine, machines), since !== undefined && ageText(now - since)].filter(Boolean).join(" · ");
            return (
              <li key={one.key}>
                <button
                  type="button"
                  onClick={() => showCard(one.key)}
                  className="group/holder flex w-full cursor-pointer items-baseline gap-2 py-0.5 text-left max-md:min-h-10 max-md:items-center"
                >
                  <span className={`min-w-10 shrink-0 text-(--flow-muted) ${MONO}`}>{one.issue !== undefined && issueShown(one.issue)}</span>
                  <span className="min-w-0 flex-1 truncate text-(--flow-text) group-hover/holder:underline">{titleOf(one)}</span>
                  {said && <span className={`shrink-0 text-(--flow-muted) ${MONO}`}>{said}</span>}
                </button>
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

function Earlier({ attempts }: { attempts: GateAttempt[] }) {
  const newest = [...attempts].reverse();
  const more = newest.length - EARLIER;
  return (
    <ul aria-label="Earlier attempts" className="flex flex-col gap-1 border-t border-(--flow-border) pt-2 text-xs leading-4 text-(--flow-muted)">
      {newest.slice(0, EARLIER).map((attempt) => {
        const failed = attempt.parts.find(({ state }) => state === "failed");
        return (
          <li key={attempt.n} className="flex flex-wrap gap-x-2">
            <span>{`Attempt ${attempt.n} ${outcomeOf(attempt)}`}</span>
            {failed?.note && <span className="text-(--flow-text)">{failed.note}</span>}
            {failed?.url && (
              <a href={failed.url} target="_blank" rel="noreferrer" aria-label={`Read attempt ${attempt.n}'s ${NAMES[failed.key].row.toLowerCase()} on GitHub`} className="underline decoration-(--flow-dim) underline-offset-2 hover:text-(--flow-text)">
                Read it
              </a>
            )}
          </li>
        );
      })}
      {more > 0 && <li>{`${more} more before ${more === 1 ? "it" : "them"}`}</li>}
    </ul>
  );
}

function useGateLog(live: LiveRun) {
  const signal = [live.activity, live.activity_since, live.gating, live.gate_at, attemptOf(live)].join(" ");
  const queryKey = ["run-events", live.run];
  const { data, error, isPending } = useQuery({ queryKey, queryFn: () => runEvents(live.run), retry: false });
  useRereadOnChange(queryKey, signal);
  return { log: data && gateLog(data, live.pr_url), error, isPending };
}

const beenAtGate = (live: LiveRun | undefined) => live !== undefined && (live.gate_at !== undefined || live.built_at !== undefined || attemptOf(live) > 1);

export const showsGate = (card: FlowCard): boolean => card.column === "gate" || (card.column === "building" && beenAtGate(liveOf(card)));

export function GatePart({ card, live, machines }: { card: FlowCard; live: LiveRun; machines: MachineView[] }) {
  const gating = card.column === "gate";
  const now = useNow(30_000);
  const { log = [], error, isPending } = useGateLog(live);
  const last = log.at(-1);
  const waits = live.activity === "gate_slot";
  if (!last && !waits && !error && !(isPending && gating)) return null;
  const answer = answerOf(last, live, gating, machines);
  const at = live.gate_machine ?? last?.machine;
  const where = machineName(at, machines);
  const offline = gating && machines.some(({ id, status }) => id === at && status === "offline");
  const since = waits ? live.activity_since : undefined;
  const left = gating ? leftOf(log) : [];
  const unread = !last && !waits && (isPending || (error !== null && !activityText(live, machines)));
  return (
    <section aria-labelledby="flow-gate-head" className="flex flex-col gap-2.5 pb-3">
      <div className="flex items-baseline gap-2 leading-[normal]">
        <h3 id="flow-gate-head" className="shrink-0 text-[14px] font-semibold text-(--flow-text)">
          {gating ? "At the gate" : "Last time at the gate"}
        </h3>
        <span className={`min-w-0 truncate text-(--flow-dim) ${MONO}`}>{[last && `attempt ${last.n}`, where, last?.head && short(last.head)].filter(Boolean).join(" · ")}</span>
      </div>
      {unread ? (
        isPending && <p className="text-xs text-(--flow-muted)">Reading the gate's record…</p>
      ) : (
        <p role="status" className={answer.inParts && !offline ? "sr-only" : `flex items-baseline gap-2 text-[13px] leading-[18px] font-semibold ${answer.tone}`}>
          <span className="min-w-0">{offline ? `Last known: ${answer.text}` : answer.text}</span>
          {since !== undefined && <span className={`ml-auto shrink-0 font-normal ${MONO}`}>{ageText(now - since)}</span>}
        </p>
      )}
      {last?.trouble && <p className="text-xs leading-4 break-words text-(--flow-muted)">{`${last.trouble.why} · ${last.trouble.times === 1 ? "failed to run once" : `failed to run ${last.trouble.times} times`}`}</p>}
      {waits && <Room card={card} machines={machines} now={now} />}
      {last && last.parts.length + left.length > 0 && (
        <ul aria-label="Parts of the gate" className="flex flex-col gap-1.5">
          {last.parts.map((part) => (
            <PartRow key={part.key} part={part} live={live} now={now} />
          ))}
          {left.map((key) => (
            <Row key={key} look="todo" name={NAMES[key].row} note="ran in an earlier attempt, not started in this one" />
          ))}
        </ul>
      )}
      {error && <p className="text-xs text-(--flow-warn)">{couldNot("read the gate's record", error)}</p>}
      {log.length > 1 && <Earlier attempts={log.slice(0, -1)} />}
    </section>
  );
}
