import { issueShown } from "../factory";
import type { Reach } from "./reach";
import { ageText, type FlowCard } from "./place";

function Unplugged() {
  return (
    <svg viewBox="0 0 12 12" aria-hidden="true" className="size-3 shrink-0" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round">
      <path d="M1.5 1.5l9 9M1.8 5.1a6 6 0 0 1 2-1.3M10.2 5.1a6 6 0 0 0-3.9-1.6M3.7 7.1a3.3 3.3 0 0 1 1.7-.9M6 9.3h.01" />
    </svg>
  );
}

const agoOf = (since: number | undefined, now: number) => (since === undefined ? undefined : ageText(now - since));

export function OfflineLine({ reach, now }: { reach: Reach; now: number }) {
  const age = agoOf(reach.since, now);
  return (
    <p data-reach title={`Foundry cannot hear from ${reach.machine}. This card shows what it last knew.`} className="flex min-w-0 items-center gap-1.5 text-xs leading-[normal] text-(--flow-warn)">
      <Unplugged />
      <span className="min-w-0 truncate">{reach.machine} is offline</span>
      {age !== undefined && <span className="ml-auto shrink-0 text-[11px]">{age}</span>}
    </p>
  );
}

export function Stranded({ cards, since, now, onGo }: { cards: FlowCard[]; since: number | undefined; now: number; onGo: (card: FlowCard) => void }) {
  const age = agoOf(since, now);
  const runs = cards.length === 0 ? undefined : `${cards.length} ${cards.length === 1 ? "run is" : "runs are"} out of reach on it`;
  const text = [age !== undefined && (age === "0m" ? "Went offline just now" : `Offline for ${age}`), runs].filter(Boolean).join(" · ");
  if (text === "") return null;
  return (
    <div data-stranded className="flex flex-col gap-1 text-xs leading-[17px] text-(--flow-muted)">
      <p>{text}</p>
      {cards.length > 0 && (
        <ul aria-label="Runs out of reach" className="flex flex-wrap gap-x-2.5 gap-y-1 max-md:gap-x-4">
          {cards.map((card) => (
            <li key={card.key}>
              <button type="button" title={card.title} aria-label={`Go to ${card.issue === undefined ? card.title : `${issueShown(card.issue)}: ${card.title}`}`} onClick={() => onGo(card)} className="cursor-pointer font-flow-mono text-[11px] text-(--flow-text) underline decoration-(--flow-dim) underline-offset-2 hover:decoration-current max-md:min-h-10">
                {card.issue === undefined ? card.title : issueShown(card.issue)}
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
