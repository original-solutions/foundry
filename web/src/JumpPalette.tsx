import { useMutation, useQuery } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { Dialog } from "radix-ui";
import { Fragment, useEffect, useMemo, useRef, useState, type MutableRefObject } from "react";
import { searchIssues, startShell, type FoundState, type Project } from "./api";
import { couldNot, plural } from "./labels";
import { locate, type MachineView } from "./fleet";
import { useReturnFocus, viewLook } from "./Modal";
import { type Column, COLUMNS, type FlowBoard } from "./flow/place";
import { destinations, foundRows, newWorkspace, numberQuery, search, settingRows, under, type Command, type Destination } from "./jump";
import { brief, section, tally } from "./jumpBrief";
import { inScope, SCOPES, scopeCounts, type Scope } from "./jumpScope";
import { ClockIcon, Peek, useWide } from "./Peek";
import { ScopeRow, scopeAt, scopeKey } from "./ScopeRow";
import { pickSetting, type Setting } from "./settingSpots";
import { glyphText, StateGlyph, StateLabel } from "./StateGlyph";
import { ARCHIVE_ICON, actsFor, Icon, useTerminalActions, type Act } from "./TerminalMenu";
import { SettingsIcon } from "./ThemeButton";

const SEARCH_AT_MOST = 200;

export const jumpKey = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent) ? "⌘K" : "Ctrl K";

interface Highlight {
  index: number;
  key?: string;
}

interface Props {
  machines: MachineView[];
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onCreate: (name: string) => void;
  current?: { terminal: string; title: string };
  besideOnly?: boolean;
  onBeside?: (terminal: string) => void;
  commands?: Command[];
  board?: FlowBoard;
  headings?: Record<Column, string>;
  projects?: Project[];
  settings?: Setting[];
}

export function JumpPalette({ machines, open, onOpenChange, onCreate, current, besideOnly = false, onBeside, commands = [], board, headings, projects = [], settings = [] }: Props) {
  const picked = useRef(false);
  const wide = useWide();
  const back = useRef<() => boolean>(() => false);
  const change = (next: boolean) => {
    if (next) picked.current = false;
    onOpenChange(next);
  };
  const focus = useReturnFocus(() => picked.current);
  const heading = besideOnly && current ? `Open beside ${current.title}` : "Jump to";
  return (
    <Dialog.Root open={open} onOpenChange={change}>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/60 backdrop-blur-[2px]" />
        <Dialog.Content
          aria-describedby={undefined}
          onCloseAutoFocus={(event) => (picked.current ? event.preventDefault() : focus.onCloseAutoFocus(event))}
          onEscapeKeyDown={(event) => back.current() && event.preventDefault()}
          className={`fixed inset-x-2 top-2 z-50 mx-auto flex max-h-[80dvh] ${wide ? "h-[min(36rem,80dvh)] max-w-4xl" : "max-w-xl"} flex-col overflow-hidden rounded-xl border border-neutral-700/70 bg-neutral-900 text-sm text-neutral-100 shadow-2xl shadow-black/60 sm:top-[12vh]`}
        >
          <Dialog.Title className="sr-only">{heading}</Dialog.Title>
          <Panel
            machines={machines}
            close={() => {
              picked.current = true;
              onOpenChange(false);
            }}
            onCreate={onCreate}
            current={current?.terminal}
            placeholder={besideOnly && current ? `Open beside ${current.title}…` : "A session, a view or an action…"}
            heading={heading}
            besideOnly={besideOnly && !!current}
            onBeside={current ? onBeside : undefined}
            backRef={back}
            wide={wide}
            commands={besideOnly && current ? [] : commands}
            settings={besideOnly && current ? [] : settings}
            board={besideOnly && current ? undefined : board}
            headings={headings}
            projects={projects}
          />
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function Panel({
  machines,
  close,
  onCreate,
  current,
  placeholder,
  heading,
  besideOnly,
  onBeside,
  backRef,
  wide,
  commands,
  board,
  headings,
  projects,
  settings,
}: {
  machines: MachineView[];
  close: () => void;
  onCreate: (name: string) => void;
  current?: string;
  placeholder: string;
  heading: string;
  besideOnly: boolean;
  onBeside?: (terminal: string) => void;
  backRef: MutableRefObject<() => boolean>;
  wide: boolean;
  commands: Command[];
  board?: FlowBoard;
  headings?: Record<Column, string>;
  projects: Project[];
  settings: Setting[];
}) {
  const navigate = useNavigate();
  const [query, setQuery] = useState("");
  const [active, setActive] = useState<Highlight>({ index: 0 });
  const [acting, setActing] = useState<{ terminal: string; query: string; active: Highlight }>();
  const [project, setProject] = useState("");
  const [state, setState] = useState<FoundState | "any">("any");
  const [scope, setScope] = useState<Scope>("all");
  const [opened, setOpened] = useState<ReadonlySet<string>>(new Set());
  const issues = scope === "issues";
  const narrow = useMemo(() => ({ project: (issues && project) || undefined, state: issues && state !== "any" ? state : undefined }), [issues, project, state]);
  const terminals = useTerminalActions();
  const actable = !!terminals && !besideOnly;
  const target = acting && terminals ? locate(machines, acting.terminal) : undefined;
  const all = useMemo(
    () => [
      ...destinations(machines, commands, board && headings && { cards: COLUMNS.flatMap((id) => board.columns[id]), projects, headings }).filter(
        (d) => !(besideOnly && ((d.kind === "terminal" && d.terminal === current) || d.kind === "settled")) && !(d.kind === "archive" && !actable),
      ),
      ...settingRows(settings),
    ],
    [machines, commands, board, headings, projects, besideOnly, current, settings, actable],
  );
  const q = query.trim();
  const said = q.length > 60 ? `${q.slice(0, 60)}…` : q;
  const wanted = !besideOnly && !acting && (numberQuery(q) !== undefined || q.length >= 2) && [...q].length <= SEARCH_AT_MOST;
  const key = wanted ? JSON.stringify([q, narrow.project, narrow.state]) : "";
  const [settled, setSettled] = useState("");
  useEffect(() => {
    const wait = setTimeout(() => setSettled(key), 300);
    return () => clearTimeout(wait);
  }, [key]);
  const ready = wanted && settled === key;
  const github = useQuery({
    queryKey: ["issue-search", q, narrow.project, narrow.state],
    queryFn: () => searchIssues({ q, ...(narrow.project && { project: narrow.project }), ...(narrow.state && { state: narrow.state }) }),
    enabled: ready,
    retry: false,
    staleTime: 60_000,
  });
  const answer = ready ? github.data : undefined;
  const searching = wanted && (!ready || github.isLoading);
  const failed = ready && github.isError;
  const onGithub = useMemo(() => foundRows(answer?.items ?? [], projects), [answer, projects]);
  const found = useMemo(() => search(all, query, { found: onGithub, ...narrow }), [all, query, onGithub, narrow]);
  const scoped = useMemo(() => inScope(found, all, scope, query, narrow), [found, all, scope, query, narrow]);
  const counts = useMemo(() => scopeCounts(found, all, query, narrow), [found, all, query, narrow]);
  const named = SCOPES.find((s) => s.id === scope)?.name ?? "";
  const scopes = !besideOnly && !acting;
  const githubShown = scope === "all" || issues;
  const skipped = projects.flatMap((p) => {
    const reason = answer?.skipped.find((s) => s.project === p.id)?.reason;
    return reason === undefined ? [] : [{ name: p.name, reason }];
  });
  const skippedIds = new Set(answer?.skipped.map((s) => s.project) ?? []);
  const searchedNone = answer !== undefined && (narrow.project ? skippedIds.has(narrow.project) : projects.every((p) => skippedIds.has(p.id)));
  const views = commands.filter((c) => c.group === "Go to");
  const strip = views.length > 0 && q === "" && !acting && scope === "all";
  const missing = scoped.length === 0 && !besideOnly && githubShown ? numberQuery(query) : undefined;
  const whole = useMemo(
    () => (besideOnly ? found : [...(strip ? scoped.filter((d) => !(d.kind === "command" && d.command.group === "Go to")) : scoped), ...(missing === undefined ? newWorkspace(query) : [])]),
    [found, scoped, query, besideOnly, strip, missing],
  );
  const heads = useMemo(() => tally(whole), [whole]);
  const short = q === "" && !acting && !besideOnly && scope === "all";
  const shown = useMemo(() => (short ? brief(whole, opened) : whole), [whole, short, opened]);
  const sorted = shown.some((d) => d.kind === "command" || d.kind === "setting" || d.kind === "card" || d.kind === "found") || new Set(shown.map(section).filter(Boolean)).size > 1;
  const acts = target && terminals ? actsMatching(actsFor(acting!.terminal, terminals, target), query) : undefined;
  const filtered = projects.find((p) => p.id === narrow.project)?.name;
  const rowKeys = acts ? acts.map((a) => a.key) : shown.map((d) => d.key);
  const count = rowKeys.length;
  const held = active.key === undefined ? -1 : rowKeys.indexOf(active.key);
  const at = held >= 0 ? held : Math.min(active.index, Math.max(count - 1, 0));
  if (rowKeys[at] !== active.key || at !== active.index) setActive({ index: at, key: rowKeys[at] });
  const list = useRef<HTMLUListElement>(null);
  const shell = useMutation({ mutationFn: startShell });
  const many = machines.length > 1;

  useEffect(() => {
    list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView?.({ block: "nearest" });
  }, [at, shown, acting]);

  const act = (terminal: string, from: number) => {
    setActing({ terminal, query, active: { index: from, key: shown[from]?.key } });
    setQuery("");
    setActive({ index: 0 });
  };
  const leave = () => {
    if (!acting) return false;
    setQuery(acting.query);
    setActive(acting.active);
    setActing(undefined);
    return true;
  };
  useEffect(() => {
    backRef.current = leave;
  });

  const go = (d: Destination | undefined, shift = false) => {
    if (!d || shell.isPending) return;
    if (d.kind === "more") return setOpened(new Set([...opened, d.section]));
    const show = (terminalId: string) => {
      close();
      if (onBeside && (besideOnly || shift) && terminalId !== current) onBeside(terminalId);
      else void navigate({ to: "/terminals/$terminalId", params: { terminalId } });
    };
    if (d.kind === "terminal") return show(d.terminal);
    if (d.kind === "settled") {
      close();
      void navigate({ to: "/terminals/$terminalId", params: { terminalId: d.terminal } });
      return;
    }
    if (d.kind === "workspace") {
      close();
      onCreate(d.name);
      return;
    }
    if (d.kind === "command") {
      close();
      d.command.run();
      return;
    }
    if (d.kind === "setting") {
      close();
      void navigate(pickSetting(d.setting.href));
      return;
    }
    if (d.kind === "card") {
      close();
      if (d.card.kind !== "ready") void navigate({ to: "/", search: { card: d.card.key } });
      else if (d.card.issueUrl) window.open(d.card.issueUrl, "_blank", "noopener,noreferrer");
      return;
    }
    if (d.kind === "found") {
      close();
      window.open(d.item.url, "_blank", "noopener,noreferrer");
      return;
    }
    if (d.kind === "archive") {
      close();
      terminals?.archive(d.workspace.id, true);
      return;
    }
    shell.mutate(d.workspace, { onSuccess: show });
  };
  const run = (a: Act | undefined) => {
    if (!a) return;
    close();
    a.run();
  };

  const pick = (next: Scope) => {
    setScope(next);
    setActive({ index: 0 });
  };
  const keys = (event: React.KeyboardEvent<HTMLInputElement>) => {
    const move = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    const toScope = scopes ? scopeAt(event) : undefined;
    if (toScope) {
      event.preventDefault();
      pick(toScope);
    } else if (move) {
      event.preventDefault();
      if (count) {
        const next = (at + move + count) % count;
        setActive({ index: next, key: rowKeys[next] });
      }
    } else if (event.key === "Enter") {
      event.preventDefault();
      if (acts) run(acts[at]);
      else go(shown[at], event.shiftKey);
    } else if (event.key === "Tab" && acts) {
      event.preventDefault();
      if (event.shiftKey) leave();
    } else if (event.key === "Tab" && !event.shiftKey && actable && shown[at]?.kind === "terminal") {
      event.preventDefault();
      act(shown[at].terminal, at);
    } else if (event.key === "Backspace" && acts && event.currentTarget.value === "") {
      event.preventDefault();
      leave();
    }
  };

  const title = target && `${target.workspace.name} / ${target.name}`;
  const label = title ? `Actions for ${title}` : heading;
  const optionId = (key: string) => `jump-${key}`;
  const picked = acts ? acts[at]?.key : shown[at]?.key;
  return (
    <>
      <div className={`flex items-center gap-3 border-b border-neutral-800 ${target ? "pl-2.5 pr-4" : "px-4"}`}>
        {target ? (
          <button
            type="button"
            onMouseDown={(event) => event.preventDefault()}
            onClick={leave}
            title="Back to the list (Esc)"
            aria-label="Back to the list (Esc)"
            className="flex min-w-0 max-w-[55%] shrink-0 items-center gap-2 rounded-md border border-neutral-700 bg-neutral-800 py-1 pr-2 pl-1.5 text-xs text-neutral-100 hover:border-neutral-500"
          >
            <svg viewBox="0 0 16 16" className="size-3 shrink-0 text-neutral-400" fill="none" stroke="currentColor" strokeWidth="1.75" aria-hidden="true">
              <path d="M10 3.5L5.5 8l4.5 4.5" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
            <StateGlyph glyph={target.glyph} />
            <span className="truncate">{target.title ? `${title} ${target.title}` : title}</span>
          </button>
        ) : (
          <SearchIcon className="size-4 shrink-0 text-neutral-500" />
        )}
        <input
          role="combobox"
          aria-expanded="true"
          aria-controls="jump-list"
          aria-autocomplete="list"
          aria-activedescendant={picked ? optionId(picked) : undefined}
          aria-label={label}
          autoFocus
          value={query}
          onChange={(event) => {
            setQuery(event.target.value);
            setActive({ index: 0 });
          }}
          onKeyDown={keys}
          placeholder={target ? "Do what…" : placeholder}
          className="h-12 min-w-0 flex-1 bg-transparent text-base text-neutral-100 outline-none placeholder:text-neutral-500"
        />
        <kbd className="hidden rounded border border-neutral-700 px-1.5 py-0.5 text-[10px] text-neutral-400 sm:block">Esc</kbd>
      </div>
      {scopes && (
        <ScopeRow
          scope={scope}
          counts={counts}
          onScope={pick}
          projects={projects}
          project={project}
          onProject={(next) => {
            setProject(next);
            setActive({ index: 0 });
          }}
          state={state}
          onState={(next) => {
            setState(next);
            setActive({ index: 0 });
          }}
        />
      )}
      <div className="flex min-h-0 flex-1">
        <div className="flex min-h-0 min-w-0 flex-1 flex-col">
          {strip && (
            <nav aria-label="Views" className="flex shrink-0 gap-1.5 border-b border-neutral-800 px-2 py-2 sm:px-3">
              {views.map((c) => {
                const here = c.hint === "Here";
                return (
                  <button
                    key={c.key}
                    type="button"
                    aria-current={here ? "page" : undefined}
                    title={c.about}
                    onClick={() => {
                      close();
                      c.run();
                    }}
                    className={`flex min-w-0 flex-1 flex-col items-center gap-1 rounded-lg border px-1 py-2 text-[11px] font-medium transition-colors sm:flex-none sm:flex-row sm:gap-1.5 sm:rounded-full sm:px-3 sm:py-1 sm:text-xs [&_svg]:size-4 sm:[&_svg]:size-3.5 ${
                      here ? `border-transparent ${viewLook.on}` : `border-neutral-700 ${viewLook.off} hover:border-neutral-500 hover:bg-neutral-800`
                    }`}
                  >
                    {c.icon}
                    {c.title}
                  </button>
                );
              })}
            </nav>
          )}
          {acts ? (
            <ul id="jump-list" ref={list} role="listbox" aria-label={label} className="min-h-0 flex-1 overflow-y-auto p-1.5">
              {acts.map((a, i) => (
                <li
                  key={a.key}
                  id={optionId(a.key)}
                  role="option"
                  aria-selected={i === at}
                  onMouseMove={() => i !== at && setActive({ index: i, key: a.key })}
                  onClick={() => run(a)}
                  className={`flex cursor-pointer items-center gap-3 rounded-lg px-3 py-2.5 sm:py-2 ${i > 0 && a.group !== acts[i - 1].group ? "mt-1.5" : ""} ${
                    a.danger ? (i === at ? "bg-red-400/10 text-red-300" : "text-red-400") : i === at ? "bg-neutral-800 text-neutral-50" : "text-neutral-200"
                  }`}
                >
                  <span className="flex w-4 justify-center">
                    <Icon d={a.icon} />
                  </span>
                  {a.label}
                </li>
              ))}
            </ul>
          ) : (
            <ul id="jump-list" ref={list} role="listbox" aria-label="Sessions, shells, views and actions" className="min-h-0 flex-1 overflow-y-auto p-1.5">
              {shown.map((d, i) => {
                const child = under(shown, i);
                return (
                  <Fragment key={d.key}>
                    {sorted && section(d) !== undefined && section(d) !== section(shown[i - 1]) && (
                      <li role="presentation" aria-hidden="true" className={`flex items-baseline gap-1.5 px-3 pt-3 pb-1 text-[10px] font-medium tracking-wider uppercase first:pt-1.5 ${headTone(d)}`}>
                        {section(d)}
                        {(d.kind === "terminal" || d.kind === "settled") && <span className="font-flow-mono tabular-nums text-neutral-500">{heads.get(section(d) ?? "")}</span>}
                      </li>
                    )}
                    <li
                      id={optionId(d.key)}
                      role="option"
                      aria-selected={i === at}
                      aria-label={d.kind === "more" ? `${d.title} under ${d.section}` : undefined}
                      onMouseMove={() => i !== at && setActive({ index: i, key: d.key })}
                      onClick={(event) => go(d, event.shiftKey)}
                      className={`group flex cursor-pointer items-center gap-3 rounded-lg px-3 ${d.kind === "more" && i !== at ? "!text-neutral-400" : ""} ${child ? "relative py-1.5 pl-10 text-[13px] before:absolute before:inset-y-0 before:left-5 before:w-px before:bg-neutral-700/70 sm:py-1" : "py-2.5 sm:py-2"} ${i === at ? "bg-neutral-800 text-neutral-50" : "text-neutral-200"}`}
                    >
                      {d.kind === "terminal" ? (
                        <span className="flex w-4 justify-center">
                          <StateGlyph glyph={d.glyph} />
                        </span>
                      ) : d.kind === "command" ? (
                        <span className="flex w-4 justify-center text-neutral-400">{d.command.icon}</span>
                      ) : d.kind === "setting" ? (
                        <SettingsIcon className="size-4 shrink-0 text-neutral-500" />
                      ) : d.kind === "card" || d.kind === "found" ? (
                        <HashIcon className="size-4 shrink-0 text-neutral-500" />
                      ) : d.kind === "settled" ? (
                        <ClockIcon className="size-4 shrink-0 text-neutral-500" />
                      ) : d.kind === "more" ? (
                        <ChevronIcon className="size-4 shrink-0 text-neutral-500" />
                      ) : d.kind === "archive" ? (
                        <span className="flex w-4 justify-center text-neutral-500">
                          <Icon d={ARCHIVE_ICON} />
                        </span>
                      ) : (
                        <PlusIcon className="size-4 shrink-0 text-neutral-500" />
                      )}
                      {child ? (
                        <span className="min-w-0 flex-1 truncate">
                          {d.kind === "terminal" && child === d.name && (
                            <>
                              <span className="sr-only">{`${d.place} /`}</span>{" "}
                            </>
                          )}
                          <span data-under className={d.kind === "terminal" && d.work ? "font-flow-mono text-xs" : ""}>
                            {child}
                          </span>
                          {d.kind === "terminal" && d.subtitle && <span className="text-xs text-neutral-500">{` · ${d.subtitle}`}</span>}
                        </span>
                      ) : (
                        <span className="min-w-0 flex-1">
                          <span className="block truncate">
                            {d.kind === "terminal" && d.work ? (
                              <>
                                <span className="font-flow-mono text-neutral-400">#{d.work.issue}</span> {d.work.title}
                              </>
                            ) : (
                              d.title
                            )}
                            {d.kind === "more" && d.names.length > 0 && <span className="text-xs text-neutral-500">{` · ${d.names.join(", ")}`}</span>}
                          </span>
                          {d.kind === "terminal" && (d.work || d.subtitle) && (
                            <span className="block truncate text-xs text-neutral-500">
                              {d.work && <span className="font-flow-mono">{d.path}</span>}
                              {d.work && d.subtitle && " · "}
                              {d.subtitle}
                            </span>
                          )}
                          {d.kind === "settled" && d.subtitle && <span className="block truncate text-xs text-neutral-500">{d.subtitle}</span>}
                          {d.kind === "command" && !wide && <span className="block truncate text-xs text-neutral-500">{d.command.about}</span>}
                          {(d.kind === "card" || d.kind === "found") && <span className="block truncate text-xs text-neutral-500">{d.subtitle}</span>}
                          {d.kind === "setting" && <span className="block truncate text-xs text-neutral-500">{d.setting.where}</span>}
                        </span>
                      )}
                      {d.kind === "terminal" && (
                        <StateLabel of={d} className="shrink-0 text-xs text-neutral-400" />
                      )}
                      {d.kind === "setting" && d.setting.value !== undefined && (
                        <span title={d.setting.value} className="max-w-40 shrink-0 truncate rounded border border-neutral-700 px-1.5 py-0.5 font-mono text-[11px] text-neutral-300">
                          {d.setting.value}
                        </span>
                      )}
                      {d.kind === "settled" && d.unreachable && <span className="shrink-0 text-xs text-neutral-400">Unreachable</span>}
                      {d.kind === "settled" && <span className="w-14 shrink-0 text-right font-flow-mono text-xs tabular-nums text-neutral-400">{d.ago}</span>}
                      {d.kind === "command" && d.command.hint && (
                        <span className={`shrink-0 text-xs ${d.command.hint === "Here" ? "text-neutral-200" : "text-neutral-400"}`}>{d.command.hint}</span>
                      )}
                      {d.kind === "command" && d.command.keys && (
                        <kbd className="hidden shrink-0 rounded border border-neutral-700 px-1.5 py-0.5 font-sans text-[10px] text-neutral-400 sm:block">{d.command.keys}</kbd>
                      )}
                      {many && <span className={`hidden max-w-32 shrink-0 truncate text-xs text-neutral-500 sm:inline ${child ? "invisible" : ""}`}>{d.machine}</span>}
                      {actable && d.kind === "terminal" && (
                        <button
                          type="button"
                          tabIndex={-1}
                          aria-label={`Actions for ${d.path}`}
                          title="What can be done with it (Tab)"
                          onMouseDown={(event) => event.preventDefault()}
                          onClick={(event) => {
                            event.stopPropagation();
                            act(d.terminal, i);
                          }}
                          className={`-my-1 -mr-1.5 shrink-0 rounded p-1 text-neutral-400 hover:bg-neutral-700 hover:text-neutral-100 ${i === at ? "" : "pointer-fine:invisible pointer-fine:group-hover:visible"}`}
                        >
                          <DotsIcon />
                        </button>
                      )}
                    </li>
                  </Fragment>
                );
              })}
            </ul>
          )}
          {acts && acts.length === 0 && <p className="break-words px-4 pb-4 pt-1 text-neutral-500">No action matches “{said}”. ⌫ goes back.</p>}
          {!acts &&
            missing !== undefined &&
            (searching ? (
              <p role="status" className="px-4 pb-4 pt-1 text-neutral-500">{`Searching GitHub for #${missing}…`}</p>
            ) : failed || !wanted || searchedNone ? (
              <p className="px-4 pb-4 pt-1 text-neutral-500">{`No issue or pull request #${missing} is on the Flow board.`}</p>
            ) : (
              <p className="px-4 pb-4 pt-1 text-neutral-500">{`No issue or pull request #${missing} in ${filtered ?? "any project"}.`}</p>
            ))}
          {!acts && scoped.length === 0 && missing === undefined && !(searching && githubShown) && (
            <p className="break-words px-4 pb-4 pt-1 text-neutral-500">
              {scope === "all" ? `Nothing matches “${said}”.` : q === "" ? `Nothing under ${named}.` : `Nothing under ${named} matches “${said}”.`}
              {q !== "" && " ↵ makes it a task for Claude."}
            </p>
          )}
          {!acts && githubShown && searching && missing === undefined && (
            <p role="status" className="px-4 pb-3 pt-1 text-xs text-neutral-500">
              Searching GitHub…
            </p>
          )}
          {!acts && githubShown && failed && (
            <p role="alert" className="px-4 pb-3 pt-1 text-xs text-red-400">
              {couldNot("search GitHub", github.error)}
            </p>
          )}
          {!acts && githubShown && skipped.length > 0 && (
            <p title={skipped.map((s) => `${s.name}: ${s.reason}`).join("\n")} className="px-4 pb-3 pt-1 text-xs text-neutral-500">
              {`Not searched: ${skipped.map((s) => s.name).join(", ")}.`}
            </p>
          )}
        </div>
        {wide && <Peek at={acting ? all.find((d) => d.kind === "terminal" && d.terminal === acting.terminal) : shown[at]?.kind === "found" || shown[at]?.kind === "more" ? undefined : shown[at]} machines={machines} />}
      </div>
      {shell.isPending && <p className="border-t border-neutral-800 px-4 py-2 text-xs text-neutral-400">Starting a shell…</p>}
      {shell.isError && (
        <p role="alert" className="border-t border-neutral-800 px-4 py-2 text-xs text-red-400">
          {couldNot("start a shell", shell.error)}
        </p>
      )}
      <div className="hidden gap-4 border-t border-neutral-800 px-4 py-2 text-[11px] text-neutral-500 sm:flex">
        <span>↑↓ move</span>
        {acts ? (
          <>
            <span>↵ do it</span>
            <span>esc back</span>
            {target && <StateLabel of={target} className="ml-auto" />}
          </>
        ) : (
          <>
            <span>↵ {besideOnly ? "open beside" : "open"}</span>
            {onBeside && !besideOnly && <span>⇧↵ open beside</span>}
            {actable && <span>⇥ actions</span>}
            {!besideOnly && <span>{`${scopeKey}1–${SCOPES.length} show`}</span>}
            <span className="ml-auto">{plural(all.filter((d) => d.kind === "terminal").length, "terminal")}</span>
          </>
        )}
      </div>
    </>
  );
}

function headTone(d: Destination): string {
  if (d.kind !== "terminal") return "text-neutral-500";
  if (d.standing === "need") return glyphText.waiting;
  if (d.standing === "busy") return glyphText.working;
  return "text-neutral-500";
}

function actsMatching(acts: Act[], query: string): Act[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  return acts.filter((a) => words.every((word) => a.label.toLowerCase().includes(word)));
}

function DotsIcon() {
  return (
    <svg viewBox="0 0 16 16" className="size-4" fill="currentColor" aria-hidden="true">
      <circle cx="3.5" cy="8" r="1.25" />
      <circle cx="8" cy="8" r="1.25" />
      <circle cx="12.5" cy="8" r="1.25" />
    </svg>
  );
}

export function SearchIcon({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 16 16" className={className} fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <circle cx="7" cy="7" r="4.5" />
      <path d="M10.5 10.5L14 14" strokeLinecap="round" />
    </svg>
  );
}

function HashIcon({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 16 16" className={className} fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <path d="M6.5 2.5l-1.5 11M11 2.5l-1.5 11M3 6h10.5M2.5 10H13" strokeLinecap="round" />
    </svg>
  );
}

function ChevronIcon({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 16 16" className={className} fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <path d="M4 6l4 4 4-4" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function PlusIcon({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 16 16" className={className} fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <path d="M8 3v10M3 8h10" strokeLinecap="round" />
    </svg>
  );
}
