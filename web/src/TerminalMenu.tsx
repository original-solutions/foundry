import { useMutation, useMutationState, useQuery, useQueryClient } from "@tanstack/react-query";
import { Dialog, DropdownMenu } from "radix-ui";
import { cloneElement, createContext, Fragment, useCallback, useContext, useEffect, useId, useMemo, useRef, useState, type ComponentType, type MouseEvent, type PointerEvent, type ReactElement, type ReactNode, type SyntheticEvent } from "react";
import { closeTerminal, machineQuery, startShell, unsettleSession, type Blockers } from "./api";
import { MoreIcon } from "./icons";
import { couldNot } from "./labels";
import { FleetViewContext, useFleetView } from "./FleetView";
import { ArchiveDialog, useArchive, useLeaving } from "./Archive";
import { agentLabel } from "./accounts";
import { archivesAtOnce, ended, endOf } from "./ends";
import { matches, MD } from "./media";
import { locate, settledIn, workspaceIn, type Located, type MachineView, type WorkspaceView } from "./fleet";
import { button, dangerButton, Modal } from "./Modal";
import { StateGlyph, StateLabel } from "./StateGlyph";
import { shellFrom, ShellNotStarted, type ShellFrom } from "./launch";
import { shippingQuery } from "./shippingRead";

const shellFromKey = ({ project, name }: ShellFrom) => `${project}/${name}`;

interface Actions {
  current?: string;
  onOpen: (id: string) => void;
  onBeside: (id: string) => void;
  onSteps: (id: string) => void;
  onChanges: (workspace: string) => void;
  onFind: () => void;
  onNewSession: (workspace: string, name: string) => void;
  onNewTask?: (from: NewTaskFrom) => void;
}

export interface NewTaskFrom {
  project: string;
  task: string;
  name: string;
  pr?: number;
}

export type Place = "row" | "tab";

export interface Context extends Actions {
  machines: MachineView[];
  stale: boolean;
  here?: string;
  renaming?: { terminal: string; place: Place };
  rename: (id: string, place?: Place) => void;
  stopRenaming: () => void;
  end: (id: string) => void;
  clear: (ids: string[]) => void;
  shell: (workspace: string) => void;
  archive: (workspace: string, asks?: boolean) => void;
  shellFrom: (from: ShellFrom) => void;
  resume: (session: string, name: string) => Promise<boolean>;
  resuming: ReadonlyMap<string, string>;
}

export const ARCHIVED_FOR = 6000;

export const shellKey = ["shell"] as const;

const RESUME = "session-resume";

export const resumeKey = (session: string) => [RESUME, session];

function resumedName(machines: MachineView[], session: string): string {
  const live = machines.flatMap((m) => m.workspaces.flatMap((w) => [...w.sessions, ...(w.reviewers ?? [])])).find((s) => s.id === session);
  return settledIn(machines, session)?.session.name ?? live?.title ?? live?.name ?? "a session";
}

type OpenMenu = { x: number; y: number; by: string } & ({ kind: "terminal"; id: string; place?: Place } | { kind: "workspace"; workspace: string });

interface Opening {
  x: number;
  y: number;
  from: HTMLElement;
  by: string;
}

interface MenuOpener {
  knows: (terminal: string) => boolean;
  openTerminal: (id: string, place: Place | undefined, at: Opening) => void;
  openWorkspace: (workspace: string, at: Opening) => void;
  startHold: (open: () => void) => void;
  cancelHold: () => void;
}

export interface CardCommands {
  archive: (workspace: string) => void;
  shell: (workspace: string) => void;
  onNewSession: (workspace: string, name: string) => void;
}

const Terminals = createContext<Context | undefined>(undefined);
const Commands = createContext<CardCommands | undefined>(undefined);
const Opener = createContext<MenuOpener | undefined>(undefined);
const OpenedBy = createContext<string | undefined>(undefined);

const LONG_PRESS_MS = 700;

export function TerminalActions({ children, ...actions }: Actions & { children: ReactNode }) {
  const [asking, setAsking] = useState<string>();
  const [failed, setFailed] = useState<string>();
  const [asks, setAsks] = useState<{ workspace: string; held?: Blockers; failed?: unknown }[]>([]);
  const [openMenu, setOpenMenu] = useState<OpenMenu>();
  const returnTo = useRef<HTMLElement | undefined>(undefined);
  const escaped = useRef(false);
  const ask = useCallback((next: { workspace: string; held?: Blockers; failed?: unknown }) => setAsks((list) => [...list.filter((a) => a.workspace !== next.workspace), next]), []);
  const done = useCallback((workspace: string) => setAsks((list) => list.filter((a) => a.workspace !== workspace)), []);
  const archive = useArchive();
  const [archived, setArchived] = useState<{ name: string; branch: string | null }>();
  const [renaming, setRenaming] = useState<{ terminal: string; place: Place }>();
  useEffect(() => {
    if (!archived) return;
    const timer = setTimeout(() => setArchived(undefined), ARCHIVED_FOR);
    return () => clearTimeout(timer);
  }, [archived]);
  const clearing = useMutation({
    mutationFn: async (ids: string[]) =>
      (await Promise.allSettled(ids.map(closeTerminal))).flatMap((result): unknown[] => (result.status === "rejected" ? [result.reason] : [])),
    onSuccess: (failures, ids) => {
      if (failures.length === 0) return;
      setFailed(couldNot(ids.length === 1 ? "clear the terminal" : `clear ${failures.length} of ${ids.length} ended terminals`, failures[0]));
    },
  });
  const shell = useMutation({
    mutationKey: shellKey,
    mutationFn: startShell,
    onSuccess: actions.onOpen,
    onError: (error) => setFailed(couldNot("start a shell", error)),
  });
  const [asked, setAsked] = useState<ReadonlyMap<string, string>>(new Map());
  const resumes = useRef(new Map<string, Promise<boolean>>());
  const { data: here } = useQuery(machineQuery);
  const { machines, stale } = useFleetView();
  const onPages = useMutationState({ filters: { mutationKey: [RESUME], status: "pending" }, select: (m) => String(m.options.mutationKey?.[1]) });
  const resuming = useMemo<ReadonlyMap<string, string>>(
    () => (onPages.length === 0 ? asked : new Map([...onPages.map((id): [string, string] => [id, resumedName(machines, id)]), ...asked])),
    [onPages, asked, machines],
  );
  const { current } = actions;
  const machinesRef = useRef(machines);
  const latest = useRef(actions);
  useEffect(() => {
    machinesRef.current = machines;
    latest.current = actions;
  });
  const client = useQueryClient();
  const shellsFrom = useRef(new Set<string>());
  const shellFromCard = useMutation({
    mutationKey: ["shell-from"],
    mutationFn: async (from: ShellFrom) => {
      try {
        return await shellFrom(from, async (project, name) => {
          const me = await client.ensureQueryData(machineQuery);
          const there = machinesRef.current.find((m) => m.id === me)?.workspaces.find((w) => w.projectId === project && w.name === name)?.id;
          if (there === undefined || from.pr === undefined) return there;
          const shipping = await client.fetchQuery(shippingQuery(there)).catch(() => undefined);
          return shipping?.pr?.number === from.pr ? there : undefined;
        });
      } finally {
        shellsFrom.current.delete(shellFromKey(from));
      }
    },
    onSuccess: ({ shell, warning }) => {
      actions.onOpen(shell);
      if (warning) setFailed(warning);
    },
    onError: (error) => setFailed(error instanceof ShellNotStarted ? error.message : couldNot("start a shell", error)),
  });
  const handlers = useMemo(
    () => ({
      onOpen: (id: string) => latest.current.onOpen(id),
      onBeside: (id: string) => latest.current.onBeside(id),
      onSteps: (id: string) => latest.current.onSteps(id),
      onChanges: (workspace: string) => latest.current.onChanges(workspace),
      onFind: () => latest.current.onFind(),
      onNewSession: (workspace: string, name: string) => latest.current.onNewSession(workspace, name),
      onNewTask: (from: NewTaskFrom) => latest.current.onNewTask?.(from),
    }),
    [],
  );
  const offersNewTask = actions.onNewTask !== undefined;
  const start = useCallback(
    ({ id, name, branch }: WorkspaceView, force: boolean) => {
      done(id);
      archive.start(id, force).then(
        (held) => (held ? ask({ workspace: id, held }) : setArchived({ name, branch })),
        (err: unknown) => ask({ workspace: id, failed: err }),
      );
    },
    [archive, ask, done],
  );
  const clearMutate = clearing.mutate;
  const shellMutate = shell.mutate;
  const shellFromMutate = shellFromCard.mutate;
  const resume = useCallback((session: string, name: string) => {
    const running = resumes.current.get(session);
    if (running) return running;
    if (client.isMutating({ mutationKey: resumeKey(session), exact: true }) > 0) return Promise.resolve(false);
    const landing = unsettleSession(session)
      .then(
        (terminal) => {
          latest.current.onOpen(terminal);
          return true;
        },
        (error: unknown) => {
          setFailed(couldNot(`resume ${name}`, error));
          return false;
        },
      )
      .finally(() => {
        resumes.current.delete(session);
        setAsked((all) => new Map([...all].filter(([id]) => id !== session)));
      });
    resumes.current.set(session, landing);
    setAsked((all) => new Map([...all, [session, name]]));
    return landing;
  }, [client]);
  const context = useMemo<Context>(
    () => ({
      machines,
      stale,
      current,
      ...handlers,
      onNewTask: offersNewTask ? handlers.onNewTask : undefined,
      here,
      end: (id) => {
        const found = locate(machines, id);
        if (found && endOf(found.glyph) === "clear") clearMutate([id]);
        else if (found) setAsking(id);
      },
      clear: (ids) => clearMutate(ids),
      shell: (workspace) => shellMutate(workspace),
      shellFrom: (from) => {
        const key = shellFromKey(from);
        if (shellsFrom.current.has(key)) return;
        shellsFrom.current.add(key);
        shellFromMutate(from);
      },
      resume,
      resuming,
      archive: (workspace, asks = false) => {
        if (archive.archiving(workspace)) return;
        const found = workspaceIn(machines, workspace)?.workspace;
        if (!asks && found && archivesAtOnce(found, stale)) start(found, false);
        else ask({ workspace });
      },
      renaming,
      rename: (id, place) => {
        if (!place && id !== current) handlers.onOpen(id);
        setRenaming({ terminal: id, place: place ?? "tab" });
      },
      stopRenaming: () => setRenaming(undefined),
    }),
    [machines, stale, current, handlers, offersNewTask, here, renaming, start, ask, archive, clearMutate, shellMutate, shellFromMutate, resume, resuming],
  );
  const contextRef = useRef(context);
  useEffect(() => {
    contextRef.current = context;
  });
  const commands = useMemo<CardCommands>(
    () => ({
      archive: (workspace) => contextRef.current.archive(workspace),
      shell: (workspace) => contextRef.current.shell(workspace),
      onNewSession: (workspace, name) => contextRef.current.onNewSession(workspace, name),
    }),
    [],
  );
  const hold = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(hold.current), []);
  const opener = useMemo<MenuOpener>(() => {
    const cancelHold = () => {
      clearTimeout(hold.current);
      hold.current = undefined;
    };
    const open = (next: OpenMenu, from: HTMLElement) => {
      returnTo.current = from;
      escaped.current = false;
      setOpenMenu(next);
    };
    return {
      knows: (terminal) => !!locate(machinesRef.current, terminal),
      openTerminal: (id, place, { x, y, from, by }) => open({ kind: "terminal", id, place, x, y, by }, from),
      openWorkspace: (workspace, { x, y, from, by }) => open({ kind: "workspace", workspace, x, y, by }, from),
      startHold: (opening) => {
        cancelHold();
        hold.current = setTimeout(() => {
          hold.current = undefined;
          opening();
        }, LONG_PRESS_MS);
      },
      cancelHold,
    };
  }, []);
  const openFound = openMenu?.kind === "terminal" ? locate(machines, openMenu.id) : undefined;
  const opened = openMenu?.kind === "workspace" ? workspaceIn(machines, openMenu.workspace) : undefined;
  const openOwner = opened?.machine;
  const openWorkspace = opened?.workspace;
  if (openMenu && !openFound && !openWorkspace) setOpenMenu(undefined);
  const openedBy = openMenu && (openFound || openWorkspace) ? openMenu.by : undefined;
  const target = asking ? locate(machines, asking) : undefined;
  const shown = asks.flatMap((a) => {
    const found = workspaceIn(machines, a.workspace);
    return found ? [{ ...a, owner: found.machine, leaving: found.workspace }] : [];
  })[0];
  return (
    <Terminals.Provider value={context}>
      <Commands.Provider value={commands}>
        <Opener.Provider value={opener}>
          <OpenedBy.Provider value={openedBy}>
            {children}
          </OpenedBy.Provider>
        </Opener.Provider>
      </Commands.Provider>
      {openMenu && (openFound || openWorkspace) && (
        <DropdownMenu.Root modal={false} open onOpenChange={(next) => { if (!next) setOpenMenu(undefined); }}>
          <DropdownMenu.Trigger asChild>
            <span
              aria-hidden="true"
              style={{ position: "fixed", left: openMenu.x, top: openMenu.y, width: 0, height: 0, pointerEvents: "none" }}
            />
          </DropdownMenu.Trigger>
          <DropdownMenu.Portal>
            <DropdownMenu.Content
              align="start"
              sideOffset={0}
              collisionPadding={8}
              className={menu}
              onEscapeKeyDown={() => {
                escaped.current = true;
              }}
              onCloseAutoFocus={(event) => {
                event.preventDefault();
                if (escaped.current) returnTo.current?.focus();
              }}
            >
              {openMenu.kind === "terminal" && openFound ? (
                <Entries kit={dropdownKit} id={openMenu.id} at={context} place={openMenu.place} found={openFound} />
              ) : openWorkspace && openOwner ? (
                <WorkspaceEntries workspace={openWorkspace} machine={openOwner} at={context} />
              ) : null}
            </DropdownMenu.Content>
          </DropdownMenu.Portal>
        </DropdownMenu.Root>
      )}
      {asking && target && <EndDialog key={asking} id={asking} found={target} onDone={() => setAsking(undefined)} />}
      {shown && (
        <ArchiveDialog
          key={shown.leaving.id}
          workspace={shown.leaving}
          machine={shown.owner}
          held={shown.held}
          failed={shown.failed}
          onClose={() => done(shown.leaving.id)}
          onArchive={(force) => start(shown.leaving, force)}
        />
      )}
      {archived && (
        <p
          role="status"
          className="fixed inset-x-3 bottom-3 z-50 mx-auto flex max-w-md items-center gap-2.5 rounded-lg border border-emerald-400/40 bg-neutral-900 px-3 py-2 text-xs text-neutral-200 shadow-xl"
        >
          <svg viewBox="0 0 16 16" className="size-4 shrink-0 text-emerald-400" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
            <path d="M3.5 8.5l3 3 6-7" />
          </svg>
          <span className="min-w-0 flex-1">
            Archived <span className="font-semibold">{archived.name}</span>. Branch <code className="font-mono text-emerald-300">{archived.branch ?? ""}</code> kept.
          </span>
          <button type="button" onClick={() => setArchived(undefined)} className="shrink-0 rounded px-1.5 py-0.5 text-neutral-400 hover:bg-neutral-800 hover:text-neutral-100">
            Dismiss
          </button>
        </p>
      )}
      {failed && (
        <p
          role="alert"
          className="fixed inset-x-3 bottom-3 z-50 mx-auto flex max-w-md items-center gap-3 rounded-lg border border-red-400/40 bg-neutral-900 px-3 py-2 text-xs text-red-300 shadow-xl"
        >
          <span className="min-w-0 flex-1">{failed}</span>
          <button type="button" onClick={() => setFailed(undefined)} className="shrink-0 rounded px-1.5 py-0.5 text-neutral-400 hover:bg-neutral-800 hover:text-neutral-100">
            Dismiss
          </button>
        </p>
      )}
    </Terminals.Provider>
  );
}

function wide(): boolean {
  return matches(MD, true);
}

export const menu =
  "z-50 min-w-56 max-h-(--radix-dropdown-menu-content-available-height) max-w-[min(20rem,calc(100vw-1rem))] overflow-y-auto rounded-lg border border-neutral-700 bg-neutral-900 p-1 text-sm text-neutral-200 shadow-xl shadow-black/40";
const item = "flex cursor-default select-none items-center gap-2.5 rounded-md px-2 py-1.5 outline-none data-highlighted:bg-neutral-800 data-highlighted:text-neutral-50";

interface Kit {
  Item: ComponentType<{ onSelect?: () => void; onPointerUp?: (event: PointerEvent) => void; className?: string; children: ReactNode }>;
  Separator: ComponentType<{ className?: string }>;
  Label: ComponentType<{ className?: string; children: ReactNode }>;
}
const dropdownKit: Kit = { Item: DropdownMenu.Item, Separator: DropdownMenu.Separator, Label: DropdownMenu.Label };

export function useReturnFocus(onEscape?: () => void) {
  const escaped = useRef(false);
  return {
    onEscapeKeyDown: () => {
      escaped.current = true;
    },
    onCloseAutoFocus: (event: Event) => {
      if (!escaped.current || onEscape) event.preventDefault();
      if (escaped.current) onEscape?.();
      escaped.current = false;
    },
  };
}

const deliberate = { onPointerUp: (event: PointerEvent) => event.preventDefault() };

export const ARCHIVE_ICON = "M2.5 3.5h11v3h-11zM3.5 6.5v6h9v-6M6.5 9h3";

export interface Act {
  key: string;
  label: string;
  icon: string;
  run: () => void | Promise<unknown>;
  waits?: true;
  group: "go" | "new" | "from" | "link" | "end";
  danger?: boolean;
}

export function startsIn(machine: MachineView, here: string | undefined): boolean {
  return machine.id === here || machine.status === "online";
}

export const OPEN_ICON = "M3 3.5h10v9H3zM3 6h10";
export const SESSION_ICON = "M8 2.5l1.4 4.1 4.1 1.4-4.1 1.4L8 13.5l-1.4-4.1L2.5 8l4.1-1.4z";
export const SHELL_ICON = "M2.5 3h11v10h-11zM5 6.5l1.75 1.5L5 9.5M8.5 9.5h2.5";
const CHANGES_ICON = "M8 2.5v6M5 5.5h6M5 12.5h6";
const SWEEP_ICON = "M11.5 2l-3 6M4 8h7l1 5.5H3zM6 10.5v3M9 10.5v3";

export function actsFor(id: string, at: Context, found: Located, roomy = wide()): Act[] {
  const kind = endOf(found.glyph);
  const shared = workspaceActs(found.workspace, found.machine, at, { cleared: kind === "clear" ? 1 : 0 });
  const acts: (Act | false | undefined)[] = [
    id !== at.current && { key: "open", label: "Open", icon: OPEN_ICON, run: () => at.onOpen(id), group: "go" },
    !!at.current && id !== at.current && roomy && { key: "beside", label: "Open beside", icon: "M2.5 3h11v10h-11zM8 3v10", run: () => at.onBeside(id), group: "go" },
    !!found.session && { key: "steps", label: "Steps", icon: "M3 4h2M3 8h2M3 12h2M7 4h6M7 8h6M7 12h4", run: () => at.onSteps(id), group: "go" },
    !!found.session && { key: "rename", label: "Rename", icon: "M10.5 2.5l3 3L6 13H3v-3z", run: () => at.rename(id), group: "go" },
    id === at.current &&
      !roomy && {
        key: "find",
        label: "Find in scrollback",
        icon: "M2 3.5h10M2 7h5M2 10.5h3.5M12.5 12l1.75 1.75M13.25 10a2.75 2.75 0 1 1-5.5 0 2.75 2.75 0 0 1 5.5 0",
        run: at.onFind,
        group: "go",
      },
    ...shared.filter((act) => act.group !== "end"),
    kind === "end" && { key: "end", label: `End ${found.title ?? found.name}…`, icon: "M8 2.5v5M4.8 4.6a4.8 4.8 0 1 0 6.4 0", run: () => at.end(id), group: "end", danger: true },
    kind === "clear" && { key: "clear", label: "Clear", icon: "M3.5 4.5h9M6.5 4.5V3h3v1.5M4.5 4.5l.7 8.5h5.6l.7-8.5", run: () => at.end(id), group: "end" },
    ...shared.filter((act) => act.group === "end"),
  ];
  return acts.filter((act): act is Act => !!act);
}

export function workspaceActs(workspace: WorkspaceView, machine: MachineView, at: Context, { leaving = false, cleared = 0 } = {}): Act[] {
  const { id, name } = workspace;
  const rest = ended(workspace);
  const starts = startsIn(machine, at.here) && !leaving;
  const acts: (Act | false)[] = [
    { key: "changes", label: `Changes in ${name}`, icon: CHANGES_ICON, run: () => at.onChanges(id), group: "go" },
    starts && { key: "session", label: `New session in ${name}`, icon: SESSION_ICON, run: () => at.onNewSession(id, name), group: "new" },
    starts && { key: "shell", label: `New shell in ${name}`, icon: SHELL_ICON, run: () => at.shell(id), group: "new" },
    rest.length > cleared && { key: "sweep", label: `Clear ${rest.length} ended in ${name}`, icon: SWEEP_ICON, run: () => at.clear(rest), group: "end" },
    !leaving && { key: "archive", label: `Archive ${name}${archivesAtOnce(workspace, at.stale) ? "" : "…"}`, icon: ARCHIVE_ICON, run: () => at.archive(id), group: "end" },
  ];
  return acts.filter((act): act is Act => !!act);
}

function Entries({ kit, id, at: context, place, found }: { kit: Kit; id: string; at: Context; place?: Place; found: Located }) {
  const { Label } = kit;
  const at = renamingAt(context, place);
  return (
    <>
      <Label className="flex min-w-0 items-center gap-2 px-2 pt-1 pb-1.5 text-xs text-neutral-500">
        <StateGlyph glyph={found.glyph} still />
        <span className="truncate">
          {found.workspace.name} / {found.title ?? found.name}
        </span>
      </Label>
      <ActItems kit={kit} acts={actsFor(id, at, found)} />
    </>
  );
}

function WorkspaceEntries({ workspace, machine, at }: { workspace: WorkspaceView; machine: MachineView; at: Context }) {
  const leaving = useLeaving(workspace.id);
  return (
    <>
      <dropdownKit.Label className="truncate px-2 pt-1 pb-1.5 text-xs text-neutral-500">
        {workspace.name} · {machine.name}
      </dropdownKit.Label>
      <ActItems kit={dropdownKit} acts={workspaceActs(workspace, machine, at, { leaving })} />
    </>
  );
}

export function ActItems({ kit: { Item, Separator } = dropdownKit, acts }: { kit?: Kit; acts: Act[] }) {
  return (
    <>
      {acts.map((act, i) => (
        <Fragment key={act.key}>
          {i > 0 && act.group !== acts[i - 1].group && <Separator className="my-1 h-px bg-neutral-800" />}
          <Item
            {...(act.group === "end" ? deliberate : {})}
            onSelect={act.run}
            className={act.danger ? `${item} text-red-400 data-highlighted:bg-red-400/10 data-highlighted:text-red-300` : item}
          >
            <Icon d={act.icon} />
            <span className="min-w-0 truncate" title={act.label}>
              {act.label}
            </span>
          </Item>
        </Fragment>
      ))}
    </>
  );
}

export function Icon({ d }: { d: string }) {
  return (
    <svg viewBox="0 0 16 16" className="size-3.5 shrink-0 text-neutral-500" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d={d} />
    </svg>
  );
}

function renamingAt(at: Context, place: Place | undefined): Context {
  return place ? { ...at, rename: (id) => at.rename(id, place) } : at;
}

interface TriggerProps {
  className?: string;
  onContextMenu?: (event: MouseEvent) => void;
  onPointerDown?: (event: PointerEvent) => void;
  onPointerUp?: (event: PointerEvent) => void;
  onPointerCancel?: (event: PointerEvent) => void;
  onPointerMove?: (event: PointerEvent) => void;
  "data-state"?: string;
}

function useMenuTrigger(child: ReactElement<TriggerProps>, extraClass: string, take: (event: SyntheticEvent) => boolean, open: (at: Opening) => void): TriggerProps {
  const by = useId();
  const openedBy = useContext(OpenedBy);
  const opener = useContext(Opener);
  const cancel = () => opener?.cancelHold();
  const { props } = child;
  return {
    className: props.className ? `${props.className} ${extraClass}` : extraClass,
    "data-state": openedBy === by ? "open" : "closed",
    onPointerDown: (event) => {
      if (event.pointerType !== "mouse" && take(event)) {
        const { clientX, clientY } = event;
        const from = event.currentTarget as HTMLElement;
        opener?.startHold(() => {
          if (from.isConnected) open({ x: clientX, y: clientY, from, by });
        });
      }
      props.onPointerDown?.(event);
    },
    onPointerUp: (event) => {
      cancel();
      props.onPointerUp?.(event);
    },
    onPointerCancel: (event) => {
      cancel();
      props.onPointerCancel?.(event);
    },
    onPointerMove: (event) => {
      if (event.pointerType !== "mouse") cancel();
      props.onPointerMove?.(event);
    },
    onContextMenu: (event) => {
      cancel();
      if (take(event)) {
        event.preventDefault();
        open({ x: event.clientX, y: event.clientY, from: event.currentTarget as HTMLElement, by });
      }
      props.onContextMenu?.(event);
    },
  };
}

export function TerminalMenu({ id, place, children }: { id: string; place?: Place; children: ReactElement }) {
  const opener = useContext(Opener);
  const child = children as ReactElement<TriggerProps>;
  const take = (event: SyntheticEvent) => {
    if (!opener?.knows(id)) return false;
    claimed.add(event.nativeEvent);
    return true;
  };
  const trigger = useMenuTrigger(child, "[-webkit-touch-callout:none] data-[state=open]:bg-neutral-800", take, (at) => opener?.openTerminal(id, place, at));
  if (!opener) return children;
  return cloneElement(child, trigger);
}

const claimed = new WeakSet<Event>();

export function WorkspaceMenu({ workspace, children }: { workspace: WorkspaceView; children: ReactElement }) {
  const opener = useContext(Opener);
  const child = children as ReactElement<TriggerProps>;
  const trigger = useMenuTrigger(child, "[-webkit-touch-callout:none]", (event) => !claimed.has(event.nativeEvent), (at) => opener?.openWorkspace(workspace.id, at));
  if (!opener) return children;
  return cloneElement(child, trigger);
}

export function claimPress(event: SyntheticEvent) {
  claimed.add(event.nativeEvent);
}

export function PointMenuTrigger({ open, children }: { open?: (at: { x: number; y: number }) => void; children: ReactElement }) {
  const child = children as ReactElement<TriggerProps>;
  const own = (event: SyntheticEvent) => !claimed.has(event.nativeEvent) && event.target instanceof Node && (event.currentTarget as Node).contains(event.target);
  const trigger = useMenuTrigger(child, "[-webkit-touch-callout:none]", own, ({ x, y }) => open?.({ x, y }));
  return open ? cloneElement(child, trigger) : children;
}

export function TerminalMenuButton({ id }: { id: string }) {
  const terminals = useContext(Terminals);
  const at = terminals && renamingAt(terminals, "tab");
  const focus = useReturnFocus();
  const found = at && locate(at.machines, id);
  if (!at || !found) return null;
  return (
    <DropdownMenu.Root modal={false}>
      <DropdownMenu.Trigger
        aria-label="More"
        title="More"
        className="shrink-0 rounded p-1.5 text-neutral-400 hover:bg-neutral-800 hover:text-neutral-200 pointer-coarse:p-3 data-[state=open]:bg-neutral-800 data-[state=open]:text-neutral-100"
      >
        <MoreIcon />
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content align="end" sideOffset={4} collisionPadding={8} className={menu} {...focus}>
          <Entries kit={dropdownKit} id={id} at={at} found={found} />
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

export function useTerminalActions(): Context | undefined {
  return useContext(Terminals);
}

export function useCardCommands(): CardCommands | undefined {
  return useContext(Commands);
}

function EndDialog({ id, found, onDone }: { id: string; found: Located; onDone: () => void }) {
  const end = useMutation({ mutationFn: () => closeTerminal(id), onSuccess: onDone });
  const records = useContext(FleetViewContext)?.state.records ?? [];
  const record = found.session ? records.find((r) => r.kind === "session" && !r.deleted && r.body.id === found.session) : undefined;
  const session = record?.kind === "session" ? record.body : undefined;
  const resumable = !!session?.conversation && !session.run;
  const agent = agentLabel(session?.provider);
  const what = !found.session
    ? "Whatever runs in it stops and the terminal closes."
    : found.glyph === "working"
      ? `It is in the middle of a turn: the turn stops where it is and ${agent} closes.`
      : found.glyph === "waiting"
        ? `It is waiting for your answer: ${agent} closes without one.`
        : `${agent} closes, and so does its terminal.`;
  return (
    <Modal open onOpenChange={(open) => !open && onDone()} title={`End ${found.title ?? found.name}?`} description={`${resumable ? "You can resume it for 7 days. " : ""}${what} The workspace, its worktree and its branch stay.`}>
      <p className="mt-3 flex min-w-0 items-center gap-2 rounded border border-neutral-800 bg-neutral-950 px-2 py-1.5 text-xs text-neutral-300">
        <StateGlyph glyph={found.glyph} />
        <span className="truncate">
          {found.workspace.name} / {found.title ?? found.name}
        </span>
        <StateLabel of={found} className="ml-auto shrink-0 text-neutral-500" />
      </p>
      {end.isError && (
        <p role="alert" className="mt-2 text-xs text-red-400">
          {couldNot(`end ${found.title ?? found.name}`, end.error)}
        </p>
      )}
      <div className="mt-4 flex justify-end gap-2">
        <Dialog.Close className={button}>Cancel</Dialog.Close>
        <button
          type="button"
          onClick={() => end.mutate()}
          disabled={end.isPending}
          className={dangerButton}
        >
          End
        </button>
      </div>
    </Modal>
  );
}
