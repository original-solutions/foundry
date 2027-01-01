import { outlined } from "./AccountDialog";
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
    <>
      <div aria-hidden="true" className="sticky top-[60px] z-10 -order-2 -mb-5 hidden h-0 @3xl:block">
        <div className="absolute inset-x-0 bottom-0 h-[60px] bg-(--set-bg)" />
      </div>
      <div role="search" aria-label="Find a skill" className="sticky top-0 z-10 -my-2 flex items-center gap-3 bg-(--set-bg) py-2 @3xl:top-20 @3xl:z-30 @3xl:-order-1 @3xl:mt-0 @3xl:-mb-5 @3xl:h-0 @3xl:p-0">
        <h3 className="text-[17px] leading-[normal] text-(--set-text) @3xl:hidden">Library</h3>
        <div className={`flex h-[34px] min-w-0 flex-1 items-center gap-2 rounded-md bg-(--set-card) pr-1 pl-2.5 ${outlined} focus-within:outline-(--set-dim) @3xl:absolute @3xl:-top-[67px] @3xl:left-[510px] ${typed ? "@3xl:w-64 @4xl:w-80" : "@3xl:w-[220px]"}`}>
          <svg viewBox="0 0 16 16" className="size-3.5 shrink-0 text-(--set-dim)" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
            <circle cx="7" cy="7" r="4.25" />
            <path d="M10.25 10.25L13.5 13.5" strokeLinecap="round" />
          </svg>
          <input
            type="search"
            aria-label="Find a skill"
            placeholder="Find a skill"
            title="Find a skill by its name or what it does"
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
            className="min-w-0 flex-1 bg-transparent py-1 text-[13px] text-(--set-text) placeholder:text-(--set-dim) focus:outline-none [&::-webkit-search-cancel-button]:hidden"
          />
          <span role="status" aria-label="Skills shown" className={`shrink-0 px-1 font-flow-mono text-[11px] tabular-nums ${typed && shown === 0 ? "text-(--set-warn)" : "text-(--set-muted)"}`}>
            {typed ? `${shown} of ${plural(total, "skill")}` : plural(total, "skill")}
          </span>
          {query !== "" && (
            <button type="button" onClick={() => onQuery("")} aria-label="Clear the find" title="Clear (Esc)" className="grid size-6 shrink-0 place-items-center rounded text-(--set-muted) hover:bg-(--set-raised) hover:text-(--set-text)">
              <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
                <path d="M4.5 4.5l7 7M11.5 4.5l-7 7" strokeLinecap="round" />
              </svg>
            </button>
          )}
        </div>
      </div>
    </>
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
