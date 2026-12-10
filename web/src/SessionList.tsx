import { useNavigate, useRouterState } from "@tanstack/react-router";
import { memo, useCallback, useEffect, useEffectEvent, useId, useRef, useState, type KeyboardEvent, type MouseEvent, type RefObject } from "react";
import { byUrgency, rows, type MachineView, type Row, type WorkspaceView } from "./fleet";
import type { Glyph } from "./labels";
import { factoryBadge } from "./FactoryMark";
import { inlineField } from "./Modal";
import { Named } from "./Now";
import { needing } from "./needing";
import { ProjectFace } from "./ProjectFace";
import { glyphText, StateGlyph, StateLabel } from "./StateGlyph";
import { TerminalMenu, useTerminalActions } from "./TerminalMenu";
import { readStored, readStoredJson, store, storeJson } from "./storage";

const DOCK_KEY = "foundry.sessions";

export const loadDocked = () => readStored(DOCK_KEY) === "docked";
export const saveDocked = (on: boolean) => store(DOCK_KEY, on ? "docked" : "flyout");

export const GROUPINGS = [
  { value: "status", label: "Status" },
  { value: "project", label: "Project" },
  { value: "machine", label: "Machine" },
  { value: "none", label: "None" },
] as const;
export type Grouping = (typeof GROUPINGS)[number]["value"];

const GROUPING_KEY = "foundry.sessions.groupBy";

const asGrouping = (value: string | null): Grouping => GROUPINGS.find((g) => g.value === value)?.value ?? "status";

export const loadGrouping = () => asGrouping(readStored(GROUPING_KEY));
export const saveGrouping = (by: Grouping) => store(GROUPING_KEY, by);

const COLLAPSED_KEY = "foundry.sessions.collapsed";

type Collapsed = Partial<Record<Grouping, string[]>>;

export function loadCollapsed(): Collapsed {
  const stored = readStoredJson(COLLAPSED_KEY);
  if (typeof stored !== "object" || stored === null || Array.isArray(stored)) return {};
  const collapsed: Collapsed = {};
  for (const { value } of GROUPINGS) {
    const names: unknown = (stored as Record<string, unknown>)[value];
    if (Array.isArray(names) && names.every((name) => typeof name === "string")) collapsed[value] = names;
  }
  return collapsed;
}

const views = new Set<(key: string | null) => void>();

const announce = (key: string) => {
  for (const view of views) view(key);
};

function useSaved() {
  const [by, setBy] = useState(loadGrouping);
  const [collapsed, setCollapsed] = useState(loadCollapsed);
  useEffect(() => {
    const reload = (key: string | null) => {
      if (key === null || key === GROUPING_KEY) setBy(loadGrouping());
      if (key === null || key === COLLAPSED_KEY) setCollapsed(loadCollapsed());
    };
    const onStorage = (event: StorageEvent) => reload(event.key);
    views.add(reload);
    window.addEventListener("storage", onStorage);
    return () => {
      views.delete(reload);
      window.removeEventListener("storage", onStorage);
    };
  }, []);
  return { by, setBy, collapsed, setCollapsed };
}

const folds = (group: SessionGroup): group is SessionGroup & { label: string } => group.label !== undefined && !group.keepsOpen;

const GROUPS = ["Needs you", "Working", "Ready", "Ended", "Unreachable"] as const;
type Group = (typeof GROUPS)[number];

const groupOf: Record<Glyph, Group> = {
  waiting: "Working",
  stuck: "Working",
  working: "Working",
  starting: "Working",
  ready: "Ready",
  done: "Ended",
  failed: "Ended",
  away: "Unreachable",
};

interface Item {
  row: Row;
  workspace: WorkspaceView;
  machine: string;
}

export interface SessionGroup {
  key: string;
  label?: string;
  onOneMachine: boolean;
  clearable: boolean;
  keepsOpen: boolean;
  items: Item[];
}

export function sessionGroups(machines: MachineView[], by: Grouping = "status"): SessionGroup[] {
  const needs = new Set(needing(machines).map((n) => n.terminal));
  const pinned: Item[] = [];
  const status = new Map<Group, Item[]>(GROUPS.map((g) => [g, []]));
  const projects = new Map<string, Item[]>();
  const perMachine: Item[][] = machines.map(() => []);
  const rest: Item[] = [];
  machines.forEach((machine, index) => {
    for (const workspace of machine.workspaces) {
      for (const row of byUrgency(rows(workspace))) {
        const item = { row, workspace, machine: machine.name };
        if (by === "status") status.get(needs.has(row.terminal) ? "Needs you" : groupOf[row.glyph])!.push(item);
        else if (needs.has(row.terminal)) pinned.push(item);
        else if (by === "project") projects.set(workspace.projectId, projects.get(workspace.projectId) ?? []).get(workspace.projectId)!.push(item);
        else if (by === "machine") perMachine[index].push(item);
        else rest.push(item);
      }
    }
  });
  const group = (key: string, label: string | undefined, items: Item[], onOneMachine = false, clearable = false, keepsOpen = false): SessionGroup => ({ key, label, onOneMachine, clearable, keepsOpen, items });
  const compare = (x: string, y: string) => x.localeCompare(y, undefined, { sensitivity: "base" }) || (x < y ? -1 : x > y ? 1 : 0);
  const groups: SessionGroup[] =
    by === "status"
      ? GROUPS.map((name) => group(`status:${name}`, name, status.get(name)!, false, name === "Ended", name === "Needs you"))
      : [
          group("needs", "Needs you", pinned, false, false, true),
          ...(by === "project"
            ? [...projects]
                .map(([id, items]) => ({ id, name: items[0].workspace.project, items }))
                .sort((x, y) => compare(x.name, y.name) || compare(x.id, y.id))
                .map(({ id, name, items }) => group(`project:${id}`, name, items))
            : by === "machine"
              ? perMachine.map((items, index) => group(`machine:${index}`, machines[index].name, items, true))
              : [group("rest", undefined, rest)]),
        ];
  return groups.filter((g) => g.items.length > 0);
}

export function SessionsIcon({ className }: { className?: string }) {
  return (
    <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" className={className}>
      <path d="M6 4h7.5M6 8h7.5M6 12h7.5" />
      <path d="M2.5 4h.01M2.5 8h.01M2.5 12h.01" strokeWidth="2" />
    </svg>
  );
}

export function useSessionsList(selected: string | undefined, button: RefObject<HTMLButtonElement | null>) {
  const [docked, setDocked] = useState(loadDocked);
  const [open, setOpen] = useState(docked);
  const [was, setWas] = useState(selected);
  if (was !== selected) {
    setWas(selected);
    if (!docked) setOpen(false);
  }
  const [asked, setAsked] = useState(false);
  const flying = open && !docked;

  useEffect(() => {
    if (!flying) return;
    const close = () => setOpen(false);
    const onKey = (event: globalThis.KeyboardEvent) => {
      if (event.key !== "Escape") return;
      close();
      button.current?.focus();
    };
    const onDown = (event: PointerEvent) => {
      if (event.target instanceof Element && event.target.closest("main")) close();
    };
    document.addEventListener("keydown", onKey);
    document.addEventListener("pointerdown", onDown);
    return () => {
      document.removeEventListener("keydown", onKey);
      document.removeEventListener("pointerdown", onDown);
    };
  }, [flying, button]);

  return {
    docked,
    open,
    asked,
    toggle: () => {
      setAsked(true);
      setOpen(!open);
    },
    dock: (on: boolean) => {
      saveDocked(on);
      setDocked(on);
    },
    pick: () => {
      if (!docked) setOpen(false);
    },
  };
}

interface Props {
  machines: MachineView[];
  selected?: string;
  docked: boolean;
  page?: boolean;
  focus: boolean;
  onDock?: (on: boolean) => void;
  onPick: () => void;
}

export function SessionList({ machines, selected, docked, page = false, focus, onDock, onPick }: Props) {
  const { by, setBy, collapsed, setCollapsed } = useSaved();
  const groups = sessionGroups(machines, by);
  const closed = new Set(collapsed[by] ?? []);
  const shut = (group: SessionGroup) => folds(group) && closed.has(group.label);
  const fold = (label: string) => {
    const toggled = (from: Collapsed) => {
      const others = (from[by] ?? []).filter((name) => name !== label);
      return { ...from, [by]: closed.has(label) ? others : [...others, label] };
    };
    if (storeJson(COLLAPSED_KEY, toggled(loadCollapsed()))) announce(COLLAPSED_KEY);
    else setCollapsed(toggled(collapsed));
  };
  const listId = useId();
  const many = machines.length > 1;
  const terminals = useTerminalActions();
  const ref = useRef<HTMLElement>(null);
  const count = groups.reduce((n, g) => n + g.items.length, 0);
  const [focused, setFocused] = useState<string>();
  const onFocusRow = useCallback((id: string) => setFocused(id), []);
  const navigate = useNavigate();
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const onOpenRow = useCallback(
    (terminalId: string) => {
      onPick();
      void navigate({ to: "/terminals/$terminalId", params: { terminalId } });
    },
    [navigate, onPick],
  );
  const ids = groups.flatMap((g) => (shut(g) ? [] : g.items.map((i) => i.row.terminal)));
  const stop = [focused, selected].find((id) => id !== undefined && ids.includes(id)) ?? ids[0];

  const focusOpened = useEffectEvent(() => {
    if (!focus) return;
    const links = [...(ref.current?.querySelectorAll<HTMLElement>("[data-session]") ?? [])];
    (links.find((l) => l.dataset.session === selected) ?? links[0])?.focus();
  });
  useEffect(() => focusOpened(), []);

  const keys = (event: KeyboardEvent<HTMLElement>) => {
    const links = [...event.currentTarget.querySelectorAll<HTMLElement>("[data-session]")];
    const at = links.indexOf(event.target as HTMLElement);
    if (at === -1) return;
    const to = { ArrowDown: links[at + 1], ArrowUp: links[at - 1], Home: links[0], End: links.at(-1) }[event.key];
    if (!to) return;
    event.preventDefault();
    to.focus();
  };

  return (
    <section
      ref={ref}
      aria-label="Sessions"
      onKeyDown={keys}
      className={`flex h-full flex-col bg-neutral-900 text-sm text-neutral-100 ${
        page ? "w-full" : `w-72 shrink-0 border-r border-neutral-800 ${docked ? "" : "shadow-2xl shadow-black/50"}`
      }`}
    >
      <div className="flex shrink-0 items-center gap-2 px-3 pt-3 pb-2">
        <h2 className="font-semibold">Sessions</h2>
        <span className="text-xs text-neutral-500 tabular-nums">{count}</span>
        <select
          aria-label="Group by"
          value={by}
          onChange={(e) => {
            const next = asGrouping(e.target.value);
            if (saveGrouping(next)) announce(GROUPING_KEY);
            else setBy(next);
          }}
          className={`${inlineField} ml-auto font-sans text-[11px]`}
        >
          {GROUPINGS.map((g) => (
            <option key={g.value} value={g.value}>
              {g.label}
            </option>
          ))}
        </select>
        {!page && (
          <button
            type="button"
            onClick={() => onDock?.(!docked)}
            title={docked ? "Float the list over the page, closing when you pick a session" : "Keep the list open beside the page"}
            className="rounded px-1 text-[11px] text-neutral-500 hover:bg-neutral-800 hover:text-neutral-200"
          >
            {docked ? "Undock" : "Dock beside the page"}
          </button>
        )}
      </div>
      <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-1.5 pb-3">
        {count === 0 && <p className="px-2 text-xs text-neutral-500">No sessions or shells yet. Start one with New task.</p>}
        {groups.map((group, index) => {
          const { key, label, onOneMachine, clearable, items } = group;
          const ended = clearable ? items.map((i) => i.row.terminal) : [];
          const hidden = shut(group);
          const id = `${listId}-${index}`;
          return (
            <div key={key} {...(label === undefined ? {} : { role: "group", "aria-label": label })}>
              {label !== undefined && (
                <div className="flex items-center gap-1.5 px-2 pb-0.5 text-[10.5px] font-semibold tracking-wider text-neutral-500 uppercase">
                  {folds(group) ? (
                    <button
                      type="button"
                      aria-expanded={!hidden}
                      aria-controls={id}
                      onClick={() => fold(label)}
                      onKeyDown={(event) => {
                        if (event.key !== "Enter" && event.key !== " ") return;
                        event.preventDefault();
                        fold(label);
                      }}
                      onKeyUp={(event) => {
                        if (event.key === " ") event.preventDefault();
                      }}
                      className="-ml-1 flex items-center gap-1.5 rounded px-1 tracking-wider uppercase hover:bg-neutral-800 hover:text-neutral-200 focus-visible:outline-2 focus-visible:outline-emerald-400"
                    >
                      <Chevron open={!hidden} />
                      {label} <span className="tabular-nums">{items.length}</span>
                    </button>
                  ) : (
                    <>
                      {label} <span className="tabular-nums">{items.length}</span>
                    </>
                  )}
                  {terminals && ended.length > 0 && (
                    <button
                      type="button"
                      onClick={() => terminals.clear(ended)}
                      title="Clear the terminals that ended, with their final screens"
                      className="ml-auto rounded px-1 font-medium tracking-normal normal-case hover:bg-neutral-800 hover:text-neutral-200"
                    >
                      Clear {ended.length}
                    </button>
                  )}
                </div>
              )}
              <ul id={id} hidden={hidden}>
                {!hidden &&
                  items.map(({ row, workspace, machine }) => (
                    <li key={row.terminal} className="[content-visibility:auto] [contain-intrinsic-size:auto_44px]">
                      <SessionRow
                        row={row}
                        workspace={workspace}
                        machine={many && !onOneMachine ? machine : undefined}
                        current={row.terminal === selected}
                        activePage={pathname === `/terminals/${encodeURIComponent(row.terminal)}`}
                        stop={row.terminal === stop}
                        onFocusTerminal={onFocusRow}
                        onOpenTerminal={onOpenRow}
                      />
                    </li>
                  ))}
              </ul>
            </div>
          );
        })}
      </div>
    </section>
  );
}

function Chevron({ open }: { open: boolean }) {
  return (
    <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" className={`size-3 shrink-0 transition-transform ${open ? "rotate-90" : ""}`}>
      <path d="M6 4l4 4-4 4" />
    </svg>
  );
}

interface SessionRowProps {
  row: Row;
  workspace: WorkspaceView;
  machine?: string;
  current: boolean;
  activePage: boolean;
  stop: boolean;
  onFocusTerminal: (id: string) => void;
  onOpenTerminal: (id: string) => void;
}

function sameSessionRowProps(prev: SessionRowProps, next: SessionRowProps): boolean {
  return (
    prev.current === next.current &&
    prev.activePage === next.activePage &&
    prev.stop === next.stop &&
    prev.machine === next.machine &&
    prev.onFocusTerminal === next.onFocusTerminal &&
    prev.onOpenTerminal === next.onOpenTerminal &&
    prev.workspace.name === next.workspace.name &&
    prev.workspace.project === next.workspace.project &&
    prev.workspace.factory?.issue === next.workspace.factory?.issue &&
    prev.row.terminal === next.row.terminal &&
    prev.row.name === next.row.name &&
    prev.row.title === next.row.title &&
    prev.row.label === next.row.label &&
    prev.row.fullLabel === next.row.fullLabel &&
    prev.row.glyph === next.row.glyph &&
    prev.row.now?.kind === next.row.now?.kind &&
    prev.row.now?.text === next.row.now?.text &&
    prev.row.now?.tool === next.row.now?.tool
  );
}

const SessionRow = memo(function SessionRow({
  row,
  workspace,
  machine,
  current,
  activePage,
  stop,
  onFocusTerminal,
  onOpenTerminal,
}: SessionRowProps) {
  const name = `${workspace.name} / ${row.name}: ${row.fullLabel}`;
  const quiet = row.glyph === "done" || row.glyph === "away";
  const issue = workspace.factory?.issue;
  const factoryRow = issue !== undefined;
  const handleClick = (event: MouseEvent) => {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    onOpenTerminal(row.terminal);
  };
  return (
    <TerminalMenu id={row.terminal}>
      <a
        href={`/terminals/${encodeURIComponent(row.terminal)}`}
        aria-label={name}
        aria-current={activePage ? "page" : current ? "true" : undefined}
        title={row.title ? `${name}\n${row.title}` : name}
        data-session={row.terminal}
        tabIndex={stop ? 0 : -1}
        onFocus={() => onFocusTerminal(row.terminal)}
        onClick={handleClick}
        className={`grid grid-cols-[0.75rem_minmax(0,1fr)_auto] items-center gap-x-2 rounded-md px-2 py-1.5 hover:bg-neutral-800 focus-visible:outline-2 focus-visible:outline-emerald-400 ${
          current ? "bg-neutral-800 shadow-[inset_2px_0_0] shadow-emerald-400" : ""
        }`}
      >
        <StateGlyph glyph={row.glyph} />
        <span className="flex min-w-0 items-center gap-1.5">
          <ProjectFace project={workspace.project} className="size-3.5 text-[7px]" />
          {factoryRow ? (
            <span className={`truncate font-medium ${quiet ? "text-neutral-400" : ""}`}>{workspace.project}</span>
          ) : (
            <>
              <span className="min-w-[3ch] truncate text-neutral-400">{workspace.project}</span>
              <span className="text-neutral-600">·</span>
              <span className={`max-w-[75%] shrink-0 truncate font-medium ${quiet ? "text-neutral-400" : ""}`}>{workspace.name}</span>
            </>
          )}
        </span>
        {factoryRow ? (
          <span className={factoryBadge}>#{issue}</span>
        ) : (
          <span />
        )}
        <span className="col-start-2 col-end-4 flex min-w-0 items-baseline gap-1.5 text-xs text-neutral-400">
          <StateLabel of={row} className={`shrink-0 ${quiet ? "" : glyphText[row.glyph]}`} />
          <span className="text-neutral-600">·</span>
          <Named name={row.name} title={row.title} step={row.now} />
          {machine && <span className="shrink-0 text-neutral-500">{machine}</span>}
        </span>
      </a>
    </TerminalMenu>
  );
}, sameSessionRowProps);
