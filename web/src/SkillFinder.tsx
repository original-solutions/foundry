import { marks } from "./findSkills";
import { plural } from "./labels";

interface FindProps {
  query: string;
  onQuery: (query: string) => void;
  shown: number;
  total: number;
}

export function FindSkill({ query, onQuery, shown, total }: FindProps) {
  const typed = query.trim().length > 0;
  return (
    <div role="search" aria-label="Find a skill" className="sticky top-0 z-10 -mx-2 mt-4 bg-(--set-bg) px-2 pt-1 pb-2">
      <div className="flex items-center gap-2 rounded-md border border-neutral-700 bg-neutral-950 py-1 pr-1 pl-2.5 focus-within:border-neutral-400">
        <svg viewBox="0 0 16 16" className="size-3.5 shrink-0 text-neutral-500" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
          <circle cx="7" cy="7" r="4.25" />
          <path d="M10.25 10.25L13.5 13.5" strokeLinecap="round" />
        </svg>
        <input
          type="search"
          aria-label="Find a skill"
          placeholder="Find a skill by its name or what it does"
          value={query}
          autoComplete="off"
          autoCorrect="off"
          autoCapitalize="off"
          spellCheck={false}
          onChange={(e) => onQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key !== "Escape" || query === "") return;
            e.preventDefault();
            e.stopPropagation();
            onQuery("");
          }}
          className="min-w-0 flex-1 bg-transparent py-1 text-sm text-neutral-100 placeholder:text-neutral-500 focus:outline-none [&::-webkit-search-cancel-button]:hidden"
        />
        <span role="status" aria-label="Skills shown" className={`shrink-0 px-1 font-flow-mono text-xs tabular-nums ${typed && shown === 0 ? "text-amber-300" : "text-neutral-400"}`}>
          {typed ? `${shown} of ${plural(total, "skill")}` : plural(total, "skill")}
        </span>
        {query !== "" && (
          <button type="button" onClick={() => onQuery("")} aria-label="Clear the find" title="Clear (Esc)" className="grid size-6 shrink-0 place-items-center rounded text-neutral-400 hover:bg-neutral-800 hover:text-neutral-100">
            <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
              <path d="M4.5 4.5l7 7M11.5 4.5l-7 7" strokeLinecap="round" />
            </svg>
          </button>
        )}
      </div>
      {typed && shown === 0 && <p className="mt-3 text-sm text-neutral-400">{`No skill matches "${query.trim()}".`}</p>}
    </div>
  );
}

export function Marked({ text, words }: { text: string; words: string[] }) {
  return (
    <>
      {marks(text, words).map((part, i) =>
        part.hit ? (
          <mark key={i} className="rounded-[2px] bg-(--set-accent)/25 text-inherit">
            {part.text}
          </mark>
        ) : (
          part.text
        ),
      )}
    </>
  );
}
