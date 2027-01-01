import { useId, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { fullName, repoKey, useGithubRepos, type ListedRepo } from "./githubRepos";
import { button } from "./Modal";

export function RepoPicker({ machine, logins, busy, onPick, children }: { machine: string | undefined; logins: string[]; busy: boolean; onPick: (repo: ListedRepo) => void; children?: ReactNode }) {
  const list = useGithubRepos(machine, logins);
  const [open, setOpen] = useState(true);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState<string>();
  const [picked, setPicked] = useState<string>();
  const ids = useId();
  const listbox = useRef<HTMLUListElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const at = useRef<{ key: string; top: number }>(undefined);
  const wanted = query.trim().toLowerCase();
  const shown = list.repos.filter((repo) => fullName(repo).toLowerCase().includes(wanted));
  const found = shown.findIndex((repo) => repoKey(repo) === active);
  const highlighted = Math.max(found, 0);
  const current = shown.at(highlighted);
  const currentKey = current && repoKey(current);
  if (currentKey !== active && currentKey !== undefined) setActive(currentKey);
  const optionId = (key: string) => `${ids}-${key.replaceAll(" ", "-")}`;

  useLayoutEffect(() => {
    const box = listbox.current;
    const row = box?.querySelector<HTMLElement>("[aria-selected=true]");
    if (!box || !row || currentKey === undefined) {
      at.current = undefined;
      return;
    }
    const was = at.current;
    if (was?.key === currentKey) box.scrollTop += row.offsetTop - was.top;
    else if (row.offsetTop < box.scrollTop) box.scrollTop = row.offsetTop;
    else if (row.offsetTop + row.offsetHeight > box.scrollTop + box.clientHeight) box.scrollTop = row.offsetTop + row.offsetHeight - box.clientHeight;
    at.current = { key: currentKey, top: row.offsetTop };
  }, [currentKey, shown.length, open]);

  const search = (text: string) => {
    setQuery(text);
    setActive(undefined);
    at.current = undefined;
    if (listbox.current) listbox.current.scrollTop = 0;
  };
  const pick = (repo: ListedRepo) => {
    if (busy) return;
    setPicked(fullName(repo));
    setActive(repoKey(repo));
    onPick(repo);
  };
  const close = () => {
    setOpen(false);
    trigger.current?.focus();
  };
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.nativeEvent.isComposing) return;
    const step = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    if (step !== 0) {
      event.preventDefault();
      const next = shown.at((highlighted + step + shown.length) % Math.max(shown.length, 1));
      if (next) setActive(repoKey(next));
    } else if (event.key === "Enter") {
      event.preventDefault();
      if (current) pick(current);
    } else if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      close();
    }
  };
  const nothing = list.loading || list.errors.length > 0 || shown.length > 0 ? undefined : wanted === "" ? `No repos ${logins.join(" or ")} can push to.` : `No repo matches “${query.trim()}”.`;

  return (
    <div className="space-y-2">
      <div className="overflow-hidden rounded-2xl border border-neutral-700 bg-neutral-900 shadow-2xl shadow-black/30 focus-within:border-neutral-400">
        <button
          ref={trigger}
          type="button"
          aria-haspopup="listbox"
          aria-expanded={open}
          aria-controls={open ? `${ids}-list` : undefined}
          onClick={() => setOpen(!open)}
          className="flex w-full min-w-0 items-center justify-between gap-3 px-4 py-3 text-left text-sm text-neutral-100 outline-none focus-visible:bg-neutral-800"
        >
          <span className="min-w-0 truncate">{picked ?? "Choose a repo"}</span>
          <svg viewBox="0 0 16 16" className={`size-4 shrink-0 text-neutral-400 ${open ? "rotate-180" : ""}`} fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
            <path d="m4 6 4 4 4-4" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
        </button>
        {open && (
          <div className="border-t border-neutral-800">
            <input
              role="combobox"
              aria-label="Search repos"
              aria-expanded
              aria-autocomplete="list"
              aria-controls={`${ids}-list`}
              aria-activedescendant={currentKey === undefined ? undefined : optionId(currentKey)}
              autoFocus
              autoComplete="off"
              spellCheck={false}
              value={query}
              onChange={(event) => search(event.target.value)}
              onKeyDown={onKeyDown}
              placeholder="Search by owner or name"
              className="block w-full min-w-0 bg-transparent px-4 py-3 text-base text-neutral-100 outline-none placeholder:text-neutral-500 sm:text-sm"
            />
            <ul ref={listbox} id={`${ids}-list`} role="listbox" aria-label="Repos" aria-busy={list.loading} className="relative max-h-64 overflow-y-auto border-t border-neutral-800 [overflow-anchor:none]">
              {shown.map((repo) => {
                const key = repoKey(repo);
                return (
                  <li
                    key={key}
                    id={optionId(key)}
                    role="option"
                    aria-selected={key === currentKey}
                    aria-disabled={busy || undefined}
                    onMouseDown={(event) => event.preventDefault()}
                    onClick={() => pick(repo)}
                    className={`flex min-w-0 cursor-pointer items-center gap-2 px-4 py-2 text-sm ${key === currentKey ? "bg-neutral-800 text-neutral-50" : "text-neutral-300 hover:bg-neutral-800/50"}`}
                  >
                    <span className="min-w-0 truncate">{fullName(repo)}</span>
                    {repo.private && <span className="shrink-0 rounded border border-neutral-700 px-1 text-[11px] text-neutral-400">Private</span>}
                    {logins.length > 1 && <span className="ml-auto shrink-0 text-xs text-neutral-400">{repo.login}</span>}
                  </li>
                );
              })}
            </ul>
            <p role="status" className={nothing || list.loading ? "px-4 py-2 text-xs text-neutral-400" : "sr-only"}>
              {nothing ?? (list.loading ? "Reading your repos…" : `${shown.length} ${shown.length === 1 ? "repo" : "repos"}`)}
            </p>
          </div>
        )}
      </div>
      {list.errors.length > 0 && (
        <div className="px-1">
          <Retry reason={list.errors.join(" ")} retry={list.retry} />
        </div>
      )}
      <p className="px-1 text-xs text-neutral-400">Missing a repo? Its organisation may need to approve GitHub CLI.</p>
      {children}
    </div>
  );
}

export function Retry({ reason, retry }: { reason: string; retry: () => void }) {
  return (
    <div role="alert" className="flex flex-wrap items-center gap-2 text-sm text-red-400">
      <span className="min-w-0 break-words">{reason}</span>
      <button type="button" className={button} onClick={retry}>
        Try again
      </button>
    </div>
  );
}
