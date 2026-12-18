import { useMutation, useQuery } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { Dialog } from "radix-ui";
import { Fragment, useEffect, useMemo, useRef, useState, type MutableRefObject } from "react";
import { searchIssues, startShell, type FoundState, type Project } from "./api";
import { couldNot } from "./labels";
import { locate, type MachineView } from "./fleet";
import { useReturnFocus } from "./Modal";
import { type Column, COLUMNS, type FlowBoard } from "./flow/place";
import { destinations, foundRows, leadOf, nest, numberQuery, search, settingRows, under, type Command, type Destination } from "./jump";
import { typed } from "./jumpMatch";
import { actsName, hasActs, rowActs } from "./jumpActs";
import { HashIcon, RowBody, RowIcon } from "./JumpRow";
import { fold, kinOf } from "./jumpFamily";
import { newTask } from "./jumpTask";
import { useFlowFilter } from "./flow/filter";
import { brief, OTHER_MATCHES, section, tally } from "./jumpBrief";
import { busyOf, underWay } from "./jumpBusy";
import { inScope, SCOPES, scopeCounts, type Scope } from "./jumpScope";
import { ClockIcon, Peek, useWide } from "./Peek";
import { ScopeRow, scopeAt, scopeKey } from "./ScopeRow";
import { pickSetting, type Setting } from "./settingSpots";
import { onMac } from "./shortcut";
import { glyphText, StateGlyph, StateLabel } from "./StateGlyph";
import { Icon, useTerminalActions, type Act } from "./TerminalMenu";

const SEARCH_AT_MOST = 200;

const NONE: ReadonlyMap<string, string> = new Map();

export const jumpKey = onMac() ? "⌘K" : "Ctrl K";

const taskKey = onMac() ? "⌘↵" : "Ctrl ↵";

interface Highlight {
  index: number;
  key?: string;
}

interface Props {
  machines: MachineView[];
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onCreate: (task: string, project?: string) => void;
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
          className={`fixed inset-x-2 top-2 z-50 mx-auto flex max-h-[calc(100dvh-1rem)] sm:max-h-[80dvh] ${wide ? "h-[min(36rem,80dvh)] max-w-4xl" : "max-w-xl"} flex-col overflow-hidden rounded-xl border border-neutral-700/70 bg-neutral-900 text-sm text-neutral-100 shadow-2xl shadow-black/60 sm:top-[12vh]`}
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
  onCreate: (task: string, project?: string) => void;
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
  const [acting, setActing] = useState<{ d: Destination; query: string; active: Highlight }>();
  const [project, setProject] = useState("");
  const [state, setState] = useState<FoundState | "any">("any");
  const [scope, setScope] = useState<Scope>("all");
  const [opened, setOpened] = useState<ReadonlySet<string>>(new Set());
  const issues = scope === "issues";
  const narrow = useMemo(() => ({ project: (issues && project) || undefined, state: issues && state !== "any" ? state : undefined }), [issues, project, state]);
  const terminals = useTerminalActions();
  const actable = !!terminals && !besideOnly;
  const filter = useFlowFilter();
  const here = current ? locate(machines, current)?.workspace.projectId : undefined;
  const task = useMemo(() => newTask(query, projects, { here, filter: filter.project }), [query, projects, here, filter.project]);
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
  const words = useMemo(() => typed(query), [query]);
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
  const onGithub = useMemo(() => foundRows(answer?.items ?? [], projects, !!board), [answer, projects, board]);
  const found = useMemo(() => search(all, query, { found: onGithub, ...narrow }), [all, query, onGithub, narrow]);
  const scoped = useMemo(() => nest(inScope(found, all, scope, query, narrow)), [found, all, scope, query, narrow]);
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
  const subject = acting && (all.find((d) => d.key === acting.d.key) ?? acting.d);
  const folder = subject?.kind === "family" ? subject : undefined;
  const views = commands.filter((c) => c.group === "Go to");
  const strip = views.length > 0 && q === "" && !acting && scope === "all";
  const missing = scoped.length === 0 && !besideOnly && !acting && githubShown ? numberQuery(query) : undefined;
  const family = folder?.family;
  const whole = useMemo(() => {
    if (family !== undefined) return search(kinOf(all, family), query);
    if (besideOnly) return found;
    const listed = [...(strip ? scoped.filter((d) => !(d.kind === "command" && d.command.group === "Go to")) : scoped), ...(missing === undefined && task.name ? [task] : [])];
    return q === "" && !acting ? fold(listed) : listed;
  }, [family, all, found, scoped, query, q, acting, besideOnly, strip, missing, task]);
  const heads = useMemo(() => tally(whole), [whole]);
  const short = q === "" && !acting && !besideOnly && scope === "all";
  const shown = useMemo(() => (short ? brief(whole, opened) : whole), [whole, short, opened]);
  const sorted = !folder && shown.some((d) => d.kind === "command" || d.kind === "setting" || d.kind === "card" || d.kind === "found") || new Set(shown.map(section).filter(Boolean)).size > 1;
  const target = subject?.kind === "terminal" ? locate(machines, subject.terminal) : undefined;
  const acts = terminals && subject ? rowActs(subject, terminals, machines, projects) : undefined;
  const listedActs = useMemo(() => new Map(shown.map((d) => [d.key, actable && !!terminals && hasActs(d, terminals, machines, projects)])), [shown, actable, terminals, machines, projects]);
  const actsOn = (d: Destination | undefined) => d !== undefined && (listedActs.get(d.key) ?? (actable && !!terminals && hasActs(d, terminals, machines, projects)));
  const tabs = (d: Destination | undefined): d is Destination => d?.kind === "family" || actsOn(d);
  const filtered = projects.find((p) => p.id === narrow.project)?.name;
  const doing = acts && actsMatching(acts, query);
  const rowKeys = doing ? doing.map((a) => a.key) : shown.map((d) => d.key);
  const count = rowKeys.length;
  const held = active.key === undefined ? -1 : rowKeys.indexOf(active.key);
  const at = held >= 0 ? held : Math.min(active.index, Math.max(count - 1, 0));
  if (rowKeys[at] !== active.key || at !== active.index) setActive({ index: at, key: rowKeys[at] });
  const list = useRef<HTMLUListElement>(null);
  const shell = useMutation({ mutationFn: startShell });
  const many = machines.length > 1;
  const [waiting, setWaiting] = useState(false);
  const live = useRef(true);
  useEffect(() => {
    live.current = true;
    return () => {
      live.current = false;
    };
  }, []);
  const resuming = terminals?.resuming ?? NONE;
  const seenResuming = useRef(resuming);
  useEffect(() => {
    const landed = [...seenResuming.current.keys()].some((id) => !resuming.has(id));
    seenResuming.current = resuming;
    if (landed) close();
  }, [resuming, close]);
  const starting = shell.isPending ? shell.variables : undefined;
  const busy = underWay(resuming, starting === undefined ? undefined : machines.flatMap((m) => m.workspaces).find((w) => w.id === starting)?.name);

  useEffect(() => {
    list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView?.({ block: "nearest" });
  }, [at, shown, acting]);

  const act = (d: Destination, from: number) => {
    setActing({ d, query, active: { index: from, key: shown[from]?.key } });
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
    if (!d || shell.isPending || waiting) return;
    if (d.kind === "more") return setOpened(new Set([...opened, d.section]));
    if (d.kind === "family") return act(d, shown.indexOf(d));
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
      if (d.project) onCreate(d.name, d.project.id);
      else onCreate(d.name);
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
    if (!a || waiting) return;
    if (!a.waits) {
      close();
      void a.run();
      return;
    }
    leave();
    setWaiting(true);
    void Promise.resolve(a.run()).finally(() => live.current && close());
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
    } else if (event.key === "Enter" && (event.metaKey || event.ctrlKey) && !besideOnly) {
      event.preventDefault();
      if (!acting && missing === undefined) go(task);
    } else if (event.key === "Enter") {
      event.preventDefault();
      if (doing) run(doing[at]);
      else go(shown[at], event.shiftKey);
    } else if (event.key === "Tab" && acting) {
      event.preventDefault();
      if (event.shiftKey) leave();
    } else if (event.key === "Tab" && !event.shiftKey) {
      event.preventDefault();
      if (tabs(shown[at])) act(shown[at], at);
    } else if (event.key === "Backspace" && acting && event.currentTarget.value === "") {
      event.preventDefault();
      leave();
    }
  };

  const title = folder ? folder.title : doing && (target ? `${target.workspace.name} / ${target.name}` : subject && actsName(subject));
  const label = folder ? folder.title : title ? `Actions for ${title}` : heading;
  const optionId = (key: string) => `jump-${key}`;
  const picked = doing ? doing[at]?.key : shown[at]?.key;
  const peeked = (!folder && subject) || (shown[at]?.kind === "more" ? undefined : shown[at]);
  return (
    <>
      <div className={`flex items-center gap-3 border-b border-neutral-800 ${title ? "pl-2.5 pr-4" : "px-4"}`}>
        {title ? (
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
            {target ? <StateGlyph glyph={target.glyph} /> : folder ? <RowIcon d={folder.members[0]} /> : subject?.kind === "settled" ? <ClockIcon className="size-3.5 shrink-0 text-neutral-400" /> : subject?.kind === "workspace" || subject?.kind === "shell" ? <RowIcon d={subject} /> : <HashIcon className="size-3.5 shrink-0 text-neutral-400" />}
            <span className="truncate">{target?.title ? `${title} ${target.title}` : title}</span>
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
          placeholder={folder ? "Which one…" : title ? "Do what…" : placeholder}
          className="h-12 min-w-0 flex-1 bg-transparent text-base text-neutral-100 outline-none placeholder:text-neutral-500"
        />
        <Dialog.Close aria-label="Close" title="Close (Esc)" className="-mr-1.5 shrink-0 rounded p-1.5 text-neutral-500 hover:bg-neutral-800 hover:text-neutral-100">
          <CloseIcon />
        </Dialog.Close>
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
          views={strip ? views : undefined}
          onView={(c) => {
            close();
            c.run();
          }}
        />
      )}
      <div className="flex min-h-0 flex-1">
        <div className="flex min-h-0 min-w-0 flex-1 flex-col">
          {doing && !wide && <Peek at={subject} machines={machines} below />}
          {doing ? (
            <ul id="jump-list" ref={list} role="listbox" aria-label={label} className="min-h-0 flex-1 overflow-y-auto p-1.5">
              {doing.map((a, i) => (
                <li
                  key={a.key}
                  id={optionId(a.key)}
                  role="option"
                  aria-selected={i === at}
                  onMouseMove={() => i !== at && setActive({ index: i, key: a.key })}
                  onClick={() => run(a)}
                  className={`flex cursor-pointer items-center gap-3 rounded-lg px-3 py-2.5 sm:py-2 ${i > 0 && a.group !== doing[i - 1].group ? "mt-1.5" : ""} ${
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
            <ul id="jump-list" ref={list} role="listbox" aria-label={folder ? folder.title : "Sessions, shells, views and actions"} className="min-h-0 flex-1 overflow-y-auto p-1.5">
              {shown.map((d, i) => {
                const child = under(shown, i);
                return (
                  <Fragment key={d.key}>
                    {sorted && section(d) !== undefined && section(d) !== section(shown[i - 1]) && (
                      <li role="presentation" aria-hidden="true" className={`flex items-baseline gap-1.5 px-3 pt-3 pb-1 text-[10px] font-medium tracking-wider uppercase first:pt-1.5 ${headTone(d)}`}>
                        {section(d)}
                        {(d.kind === "terminal" || d.kind === "settled" || section(d) === OTHER_MATCHES) && <span className="font-flow-mono tabular-nums text-neutral-500">{heads.get(section(d) ?? "")}</span>}
                      </li>
                    )}
                    <li
                      id={optionId(d.key)}
                      role="option"
                      aria-selected={i === at}
                      aria-label={d.kind === "more" ? `${d.title} under ${d.section}` : d.kind === "family" ? `${d.title}, pick one of ${d.members.length}` : undefined}
                      onMouseMove={() => i !== at && setActive({ index: i, key: d.key })}
                      onMouseDown={(event) => d.kind === "family" && event.preventDefault()}
                      onClick={(event) => go(d, event.shiftKey)}
                      className={`group flex cursor-pointer ${wide || child ? "items-center" : "items-start"} gap-3 rounded-lg px-3 ${d.kind === "more" && i !== at ? "!text-neutral-400" : ""} ${child ? "relative py-1.5 pl-10 text-[13px] before:absolute before:inset-y-0 before:left-5 before:w-px before:bg-neutral-700/70 sm:py-1" : "py-2.5 sm:py-2"} ${i === at ? "bg-neutral-800 text-neutral-50" : "text-neutral-200"}`}
                    >
                      <RowBody d={d} child={child} lead={child ? shown[leadOf(shown, i)] : undefined} words={words} wide={wide} many={many} family={family} busy={busyOf(d, resuming, starting)} />
                      {actsOn(d) && (
                        <button
                          type="button"
                          tabIndex={-1}
                          aria-label={`Actions for ${actsName(d)}`}
                          title="What can be done with it (Tab)"
                          onMouseDown={(event) => event.preventDefault()}
                          onClick={(event) => {
                            event.stopPropagation();
                            act(d, i);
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
          {doing && doing.length === 0 && <p className="break-words px-4 pb-4 pt-1 text-neutral-500">No action matches “{said}”. ⌫ goes back.</p>}
          {folder && shown.length === 0 && <p className="break-words px-4 pb-4 pt-1 text-neutral-500">{`Nothing in ${folder.title} matches “${said}”. ⌫ goes back.`}</p>}
          {!acting &&
            missing !== undefined &&
            (searching ? (
              <p role="status" className="px-4 pb-4 pt-1 text-neutral-500">{`Searching GitHub for #${missing}…`}</p>
            ) : failed || !wanted || searchedNone ? (
              <p className="px-4 pb-4 pt-1 text-neutral-500">{`No issue or pull request #${missing} is on the Flow board.`}</p>
            ) : (
              <p className="px-4 pb-4 pt-1 text-neutral-500">{`No issue or pull request #${missing} in ${filtered ?? "any project"}.`}</p>
            ))}
          {!acting && scoped.length === 0 && missing === undefined && !(searching && githubShown) && (
            <p className="break-words px-4 pb-4 pt-1 text-neutral-500">
              {scope === "all" ? `Nothing matches “${said}”.` : q === "" ? `Nothing under ${named}.` : `Nothing under ${named} matches “${said}”.`}
              {q !== "" && ` ↵ makes it a task for Claude${task.project ? ` in ${task.project.name}` : ""}.`}
            </p>
          )}
          {!acting && githubShown && searching && missing === undefined && (
            <p role="status" className="px-4 pb-3 pt-1 text-xs text-neutral-500">
              Searching GitHub…
            </p>
          )}
          {!acting && githubShown && failed && (
            <p role="alert" className="px-4 pb-3 pt-1 text-xs text-red-400">
              {couldNot("search GitHub", github.error)}
            </p>
          )}
          {!acting && githubShown && skipped.length > 0 && (
            <p title={skipped.map((s) => `${s.name}: ${s.reason}`).join("\n")} className="px-4 pb-3 pt-1 text-xs text-neutral-500">
              {`Not searched: ${skipped.map((s) => s.name).join(", ")}.`}
            </p>
          )}
        </div>
        {wide && <Peek at={peeked} machines={machines} acts={peeked?.kind !== "terminal" && terminals && actsOn(peeked) ? rowActs(peeked, terminals, machines, projects) : undefined} />}
      </div>
      {busy && (
        <p role="status" className="flex items-center gap-2 border-t border-neutral-800 px-4 py-2 text-xs text-neutral-200">
          <StateGlyph glyph="starting" />
          {busy}
        </p>
      )}
      {shell.isError && (
        <p role="alert" className="border-t border-neutral-800 px-4 py-2 text-xs text-red-400">
          {couldNot("start a shell", shell.error)}
        </p>
      )}
      <div className="hidden gap-4 border-t border-neutral-800 px-4 py-2 text-[11px] text-neutral-500 sm:flex">
        <span>↑↓ move</span>
        {doing ? (
          <>
            <span>↵ do it</span>
            <span>esc back</span>
            {target && <StateLabel of={target} className="ml-auto" />}
          </>
        ) : folder ? (
          <>
            <span>↵ open</span>
            <span>esc back</span>
          </>
        ) : (
          <>
            <span>↵ {besideOnly ? "open beside" : "open"}</span>
            {onBeside && !besideOnly && <span>⇧↵ open beside</span>}
            {tabs(shown[at]) && <span>⇥ actions</span>}
            {!besideOnly && <span>{`${taskKey} new task`}</span>}
            {!besideOnly && <span>{`${scopeKey}1–${SCOPES.length} show`}</span>}
            <span>esc close</span>
          </>
        )}
      </div>
    </>
  );
}

function headTone(d: Destination): string {
  if (d.kind !== "terminal" || d.loose) return "text-neutral-500";
  if (d.standing === "need") return glyphText.waiting;
  if (d.standing === "busy") return glyphText.working;
  return "text-neutral-500";
}

function actsMatching(acts: Act[], query: string): Act[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  return acts.filter((a) => words.every((word) => a.label.toLowerCase().includes(word)));
}

function CloseIcon() {
  return (
    <svg viewBox="0 0 16 16" className="size-4" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <path d="M4 4l8 8M12 4l-8 8" strokeLinecap="round" />
    </svg>
  );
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
