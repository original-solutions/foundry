import { useId } from "react";
import type { Project } from "../api";
import { about, type Ahead, type Coming } from "./ahead";
import { projectChip, titleOf } from "./FlowCard";
import { ageText, type FlowCard } from "./place";

const SOONEST = 6;

const span = (minutes: number) => ageText(minutes * 60_000);
const listed = (names: string[]) => (names.length < 2 ? names.join("") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`);
const nameOf = (card: FlowCard) => (card.issue === undefined ? titleOf(card) : `#${card.issue}`);

function Event({ event, projects, onGo }: { event: Coming; projects: Project[]; onGo: (key: string) => void }) {
  const chip = projectChip(event.card.project, projects);
  const next = event.starts && projectChip(event.starts.project, projects);
  const slot = event.kind === "slot";
  return (
    <li data-coming={event.kind} className="min-w-0">
      <button type="button" onClick={() => onGo(event.card.key)} className="flex h-full w-full cursor-pointer flex-col gap-1 rounded-md px-2 py-1.5 text-left leading-[normal] hover:bg-(--flow-raised) max-md:min-h-11">
        <span className={`font-flow-mono text-[15px] font-medium ${slot ? "text-(--flow-text)" : "text-(--flow-ok)"}`}>~{about(event.left)}</span>
        <span className="flex w-full items-baseline gap-1.5 text-xs">
          {chip && <span className={chip.look}>{chip.letters}</span>}
          <span className="min-w-0 truncate text-(--flow-text)">{`${nameOf(event.card)} ${slot ? "frees its slot" : "is ready for merge"}`}</span>
        </span>
        <span title={titleOf(event.starts ?? event.card)} className="flex w-full items-baseline gap-1.5 text-[11px] text-(--flow-muted)">
          {event.starts ? (
            <>
              <span className="shrink-0">then</span>
              {next && <span className={next.look}>{next.letters}</span>}
              <span className="min-w-0 truncate">{`${nameOf(event.starts)} starts`}</span>
            </>
          ) : (
            <span className="min-w-0 truncate">{titleOf(event.card)}</span>
          )}
        </span>
      </button>
    </li>
  );
}

export function ComingUp({ ahead, rounds, projects, onGo }: { ahead: Ahead; rounds: number; projects: Project[]; onGo: (key: string) => void }) {
  const head = useId();
  if (ahead.events.length === 0 && ahead.late.length === 0) return null;
  const { late } = ahead;
  const names = listed([...late.slice(0, 3).map(nameOf), ...(late.length > 3 ? [`${late.length - 3} more`] : [])]);
  return (
    <section aria-labelledby={head} className="flex flex-col gap-1.5">
      <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
        <h3 id={head} className="text-[13px] font-semibold">
          Likely next
        </h3>
        <span className="text-[11px] text-(--flow-muted)">Estimates, from how long each project's last runs took</span>
      </div>
      {ahead.events.length > 0 && (
        <ol aria-labelledby={head} className="-mx-2 grid grid-cols-1 gap-x-2 gap-y-1 md:grid-cols-3 xl:grid-cols-6">
          {ahead.events.slice(0, SOONEST).map((event) => (
            <Event key={`${event.kind}:${event.card.key}`} event={event} projects={projects} onGo={onGo} />
          ))}
        </ol>
      )}
      {late.length > 0 && <p className="text-xs text-(--flow-muted)">{`${names} ${late.length === 1 ? "has" : "have"} been building longer than usual, so there is no estimate: ${late.length === 1 ? "its slot" : "those slots"} can free at any time.`}</p>}
      {rounds > 0 && <p className="text-xs text-(--flow-muted)">{`${rounds} ${rounds === 1 ? "round" : "rounds"} of comments on a pull request also ${rounds === 1 ? "waits" : "wait"} for a slot, and can take one first.`}</p>}
    </section>
  );
}

export function StartsIn({ left, words = false }: { left: number | undefined; words?: boolean }) {
  if (left === undefined) return null;
  return (
    <>
      <span className="sr-only">{`Likely to start in about ${about(left)}`}</span>
      <span aria-hidden data-starts title="Likely to start then, when a slot frees" className="hidden shrink-0 font-flow-mono text-[11px] text-(--flow-accent-text) group-focus-within/column:inline group-hover/column:inline max-md:inline pointer-coarse:inline">
        {`${words ? "starts in " : ""}~${about(left)}`}
      </span>
    </>
  );
}

export function AheadPart({ card, ahead, project }: { card: FlowCard; ahead: Ahead; project: string }) {
  const head = useId();
  const one = ahead.runs.get(card.key);
  if (one === undefined) return null;
  const { build, ready, age } = one;
  const steps = [build?.left !== undefined && `open its pull request in about ${about(build.left)}`, ready?.left !== undefined && `be ready for you in about ${about(ready.left)}`].filter((step) => step !== false);
  const usual = [build && `${span(build.usual)} to a pull request`, ready && `${span(ready.usual)} to ready for merge`].filter((part) => part !== undefined).join(" and ");
  const next = ahead.events.find((event) => event.kind === "slot" && event.card.key === card.key)?.starts;
  return (
    <section aria-labelledby={head} className="flex flex-col gap-1 rounded-lg px-3 py-2.5 leading-[normal] outline-1 outline-offset-[-0.5px] outline-(--flow-border) outline-solid">
      <h3 id={head} className="text-[11px] text-(--flow-muted)">
        Likely next
      </h3>
      <p className="text-[13px] leading-[18px] text-(--flow-text)">{steps.length > 0 ? `Likely to ${steps.join(", and ")}` : `No estimate: it is taking longer than usual to ${build ? "open its pull request" : "be ready for merge"}`}</p>
      {next && <p className="text-xs leading-[17px] text-(--flow-muted)">{`Its slot then goes to ${nameOf(next)} ${titleOf(next)}`}</p>}
      <p className="text-xs leading-[17px] text-(--flow-muted)">{`Claimed ${span(age)} ago. ${project} usually takes ${usual}.`}</p>
    </section>
  );
}
