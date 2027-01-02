import { useRef, useState } from "react";
import { flushSync } from "react-dom";
import type { Project } from "../api";
import { issueShown } from "../factory";
import { titleOf } from "./cardText";
import { type Unlocked, unlockedBy } from "./mergeFacts";
import type { FlowCard } from "./place";

export const namesOf = (card: FlowCard, next: FlowCard[], projects: Project[]): Unlocked[] => unlockedBy(card, next, projects).filter((one) => one.card.project === card.project);

export function Unlocks({ count }: { count: number | undefined }) {
  if (count === undefined) return null;
  return <span className="shrink-0 rounded-[10px] px-[7px] py-px text-[11px] leading-[normal] font-medium text-(--flow-accent-text) outline-1 outline-offset-[-0.5px] outline-(--flow-accent-line) outline-solid">{`unlocks ${count}`}</span>;
}

const NAMED = 5;

export function Names({ card, names }: { card: FlowCard; names: Unlocked[] }) {
  const [all, setAll] = useState(false);
  const list = useRef<HTMLUListElement>(null);
  const showAll = () => {
    flushSync(() => setAll(true));
    list.current?.children[NAMED]?.querySelector<HTMLElement>("[data-name]")?.focus();
  };
  return (
    <div data-unlocked className="flex cursor-auto flex-col items-start gap-1 text-xs leading-4">
      <ul ref={list} aria-label={`Unlocked by ${card.issue === undefined ? titleOf(card) : issueShown(card.issue)}`} className="flex w-full flex-col">
        {(all ? names : names.slice(0, NAMED)).map(({ card: one, also }) => (
          <li key={one.key} className="group/name relative flex gap-1.5 py-0.5 pl-5">
            <span aria-hidden className="absolute top-0 bottom-0 left-[3px] w-px bg-(--set-ok-text) group-last/name:bottom-auto group-last/name:h-2.5" />
            <span aria-hidden className="absolute top-2 left-[1px] size-[5px] rounded-full bg-(--set-ok-text)" />
            <span aria-hidden className="absolute top-2.5 left-[3px] h-px w-3 bg-(--set-ok-text)" />
            {one.issue === undefined ? null : one.issueUrl === undefined ? (
              <span data-name tabIndex={-1} className="shrink-0 self-start font-flow-mono text-[11px] text-(--set-ok-text)">
                {issueShown(one.issue)}
              </span>
            ) : (
              <a data-name href={one.issueUrl} target="_blank" rel="noreferrer" className="shrink-0 self-start font-flow-mono text-[11px] text-(--set-ok-text) hover:underline">
                {issueShown(one.issue)}
              </a>
            )}
            <span className="flex min-w-0 flex-1 flex-wrap gap-x-1.5">
              <span className="min-w-0 break-words text-(--flow-text)">{titleOf(one)}</span>
              {also.length > 0 && <span className="min-w-0 break-words text-(--flow-warn)">{`still after ${also.join(", ")}`}</span>}
            </span>
          </li>
        ))}
      </ul>
      {!all && names.length > NAMED && (
        <button type="button" onClick={showAll} className="ml-5 cursor-pointer font-medium text-(--flow-muted) hover:text-(--flow-text) pointer-coarse:min-h-8">
          {`${names.length - NAMED} more`}
        </button>
      )}
    </div>
  );
}
