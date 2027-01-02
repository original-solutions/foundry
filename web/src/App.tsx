import { CatchBoundary, createRootRoute, createRoute, createRouter, Outlet, redirect, useNavigate, useParams, useRouterState } from "@tanstack/react-router";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { FactoryContext } from "./factory";
import { Keyboards } from "./HostRunCard";
import { faces, Faces } from "./face";
import { ChangesPanel } from "./ChangesPanel";
import { ChangesDock } from "./flow/ChangesDock";
import { FlowRoute } from "./flow/FlowPage";
import { COLUMN_NAMES } from "./flow/place";
import { FlowTopBar, useFlowNeeds } from "./flow/FlowTopBar";
import { FlowBoardContext, useFlowBoard } from "./flow/useFlowBoard";
import { LinkBanner, Unreachable } from "./Connection";
import { IN_CONTACT } from "./contact";
import { JumpPalette } from "./JumpPalette";
import { ComposerDraftsProvider } from "./composerDraft";
import { useCommands } from "./commands";
import { NewSession } from "./NewSession";
import { useNewTask } from "./NewTask";
import { rootSearch, useOnFlow } from "./routing";
import { StepsPanel, type StepsOf } from "./StepsPanel";
import { usePanes } from "./panes";
import { useArchiving } from "./Archive";
import { TerminalHeader } from "./TerminalHeader";
import { TerminalPane } from "./TerminalPane";
import { TerminalActions } from "./TerminalMenu";
import { locate, machineName, needsYouIn, terminalRunning, workspaceIn, type MachineView } from "./fleet";
import { useHelpKey, useSettingsKey, useShortcut } from "./shortcut";
import { spotOn, useSettingsToFind } from "./settingSpots";
import { movedToBrowser } from "./settingsNav";
import { Announcer, useAlerts } from "./AlertsBell";
import { KeySheet } from "./KeySheet";
import { Away } from "./Away";
import { Toasts } from "./Toasts";
import { PhoneNav } from "./PhoneNav";
import { WaitingList } from "./placement/WaitingList";
import { FleetViewProvider, useFleetView } from "./FleetView";
import { upNext } from "./needing";
import { SplitEnded } from "./SplitTasks";
import type { ProjectFactory } from "./api";
import { DirectorRoute, MachinesRoute, SettingsRoute, Shell, StorageRoute } from "./pages";
import { PageError, WindowError } from "./PageError";

const EMPTY_FACTORY: Record<string, ProjectFactory> = {};

function Layout() {
  const { sent, state, link, memory, remembering, stale, here, machines, now, contact = IN_CONTACT } = useFleetView();
  const nameOf = machineName(machines, state.settings);
  const projectName = (id: string) => state.settings.projects.find((p) => p.id === id)?.name ?? id;
  const { terminalId } = useParams({ strict: false });
  const keyboards = useMemo(() => ({ sessions: state.hostSessions, factory: state.factory }), [state.hostSessions, state.factory]);
  const projectFaces = useMemo(() => faces(state.settings.projects), [state.settings.projects]);
  const [jump, setJump] = useState<"jump" | "beside">();
  const [stepsOpen, setStepsOpen] = useState(false);
  const [stepsFocus, setStepsFocus] = useState<string>();
  if (stepsFocus !== undefined && stepsFocus !== terminalId) setStepsFocus(undefined);
  const [finding, setFinding] = useState(0);
  const [changesOf, setChangesOf] = useState<{ workspace: string; file?: string }>();
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const [changesAt, setChangesAt] = useState(pathname);
  if (changesAt !== pathname) {
    setChangesAt(pathname);
    if (changesOf) setChangesOf(undefined);
  }
  const [sessionIn, setSessionIn] = useState<{ id: string; name: string }>();
  const [taskWarning, setTaskWarning] = useState<string>();
  const navigate = useNavigate();
  const located = terminalId ? locate(machines, terminalId, state.hostSessions, state.hostWorkspaces, state.records) : undefined;
  const stepsOf: StepsOf | undefined = !located
    ? undefined
    : located.session
      ? { kind: "session", id: located.session, name: located.name, title: located.title, glyph: located.glyph, label: located.label, workspace: located.workspace.id }
      : { kind: "shell", name: located.name };
  const archiving = useArchiving();
  const { attached, watched, split, pair, changed, closePane, openBeside, closeSplit, land } = usePanes({ terminalId, machines, records: state.records, located, now, factory: state.factory, current: sent.synced && !stale && !sent.hostsWithheld, hostSessions: state.hostSessions, archiving });
  const landRef = useRef(land);
  useEffect(() => {
    landRef.current = land;
  });
  const started = useCallback((session: string, warning: string | null) => {
    landRef.current(session);
    setTaskWarning(warning ?? undefined);
  }, [setTaskWarning]);

  const show = useCallback((id: string) => void navigate({ to: "/terminals/$terminalId", params: { terminalId: id } }), [navigate]);
  const { spoken, news, notify: notifyPrefs, desktop: notifyDesktop, onChoose: notifyOnChoose } = useAlerts(machines, sent.synced, show, state.settings.dismissed);
  const notify = useMemo(
    () => ({
      notify: notifyPrefs,
      desktop: notifyDesktop,
      onChoose: notifyOnChoose,
    }),
    [notifyPrefs, notifyDesktop, notifyOnChoose],
  );
  const [caughtUp, setCaughtUp] = useState<string[]>([]);
  const [keysOpen, setKeysOpen] = useState(false);
  const openKeys = useCallback(() => setKeysOpen(true), [setKeysOpen]);
  useHelpKey(openKeys);
  const focusPane = (id: string) => (event: React.SyntheticEvent) => {
    if (id === terminalId || (event.target instanceof Element && event.target.closest("button"))) return;
    show(id);
  };
  const openJump = useCallback(() => setJump("jump"), [setJump]);
  const openChanges = useCallback((workspace: string, file?: string) => setChangesOf({ workspace, file }), [setChangesOf]);
  const { openCreate, openSchedule, openTask, dialog: newTask } = useNewTask({
    projects: state.settings.projects,
    workspaces: machines.flatMap((m) => m.workspaces),
    settings: state.settings,
    held: here ? state.held[here] : undefined,
    onCreated: land,
  });
  const openSteps = useCallback(
    (id: string) => {
      setStepsOpen(true);
      setStepsFocus(undefined);
      show(id);
    },
    [setStepsOpen, show],
  );
  const shellValue = useMemo(
    () => ({ openJump, openKeys, openCreate, openSchedule, openChanges, openSteps, started, notify }),
    [openJump, openKeys, openCreate, openSchedule, openChanges, openSteps, started, notify],
  );
  useShortcut("k", () => setJump((open) => (open ? undefined : "jump")));
  useSettingsKey(() => void navigate({ to: "/settings" }));
  useShortcut("f", terminalId ? () => setFinding((n) => n + 1) : undefined);
  useShortcut("\\", terminalId ? () => (split ? closeSplit() : setJump("beside")) : undefined);
  const next = upNext(machines, terminalId, state.settings.dismissed);
  const board = useFlowBoard();
  const needs = useFlowNeeds(board);
  const onFlow = useOnFlow();
  const [noneNext, setNoneNext] = useState(0);
  useEffect(() => {
    if (!noneNext) return;
    const timer = setTimeout(() => setNoneNext(0), 2500);
    return () => clearTimeout(timer);
  }, [noneNext]);
  useShortcut("j", () => (next ? show(next.next.terminal) : setNoneNext((n) => n + 1)));
  const commands = useCommands({
    screen: terminalId ? "terminal" : onFlow ? "board" : pathname.startsWith("/machines") ? "machines" : pathname.startsWith("/director") ? "director" : "settings",
    next,
    onNext: show,
    onCreate: () => openCreate(),
    onKeys: openKeys,
    changes: terminalId && located ? { workspace: located.workspace.name, open: () => openChanges(located.workspace.id) } : undefined,
  });
  const settingsFound = useSettingsToFind({ machines, fleetLimits: state.settings.fleet_limits, host: state.settings.host, director: state.settings.director, council: state.settings.council, accounts: state.settings.accounts, notify: notifyPrefs, desktop: notifyDesktop, detailedSessions: state.settings.detailed_sessions });

  if (!state.synced && link.lostAt !== undefined) return <Unreachable link={link} />;
  const frozen = { "data-fleet": true, "data-stale": stale || undefined };

  return (
    <FactoryContext.Provider value={sent.synced ? (sent.settings.project_factory ?? EMPTY_FACTORY) : undefined}>
      <Keyboards.Provider value={keyboards}>
      <Faces.Provider value={projectFaces}>
      <FlowBoardContext.Provider value={board}>
        <SplitEnded.Provider value={setTaskWarning}>
          <TerminalActions
            current={terminalId}
            onOpen={show}
            onBeside={openBeside}
            onSteps={openSteps}
            onChanges={openChanges}
            onFind={() => setFinding((n) => n + 1)}
            onNewSession={(id, name) => setSessionIn({ id, name })}
            onNewTask={openTask}
          >
            <div className="flex h-dvh flex-col overflow-hidden bg-neutral-950 text-neutral-100">
              <div {...frozen} className="flex shrink-0 flex-col">
                <Shell.Provider value={shellValue}>
                  <FlowTopBar needs={needs} />
                </Shell.Provider>
              </div>
              <div className="relative flex min-h-0 flex-1">
                <main className="flex min-w-0 flex-1 flex-col">
                  {terminalId && (
                    <div {...frozen} className="flex shrink-0">
                      {(pair ? [pair.left, pair.right] : [terminalId]).map((id) => (
                        <div key={id} className="contents" onPointerDown={focusPane(id)}>
                          <TerminalHeader
                            id={id}
                            located={id === terminalId ? located : locate(machines, id, state.hostSessions, state.hostWorkspaces, state.records)}
                            onJump={openJump}
                            onChanges={openChanges}
                            onSteps={
                              id === terminalId
                                ? (keyboard) => {
                                    setStepsFocus(keyboard && !stepsOpen ? id : undefined);
                                    setStepsOpen(!stepsOpen);
                                  }
                                : undefined
                            }
                            stepsOpen={stepsOpen}
                            onFind={id === terminalId ? () => setFinding(finding ? 0 : 1) : undefined}
                            finding={finding > 0}
                            onSplit={pair ? undefined : () => setJump("beside")}
                            onClosePane={pair ? () => closePane(id) : undefined}
                            beside={id !== terminalId}
                            changed={changed}
                          />
                        </div>
                      ))}
                    </div>
                  )}
                  <div className="relative min-h-0 flex-1">
                    {[...attached].sort().map((id) => {
                      const side = pair && (id === pair.left ? "left" : id === pair.right ? "right" : undefined);
                      const place = side === "left" ? "inset-y-0 left-0 right-0 md:right-1/2" : side === "right" ? "inset-y-0 right-0 left-0 md:left-1/2 md:border-l md:border-neutral-800" : "inset-0";
                      const seen = id === terminalId ? "" : side ? "invisible md:visible" : "invisible";
                      const where = locate(machines, id, state.hostSessions, state.hostWorkspaces, state.records);
                      return (
                        <div key={id} data-testid={`pane-${id}`} onPointerDownCapture={side && focusPane(id)} onFocusCapture={side && focusPane(id)} className={`absolute ${place} ${seen}`}>
                          <CatchBoundary getResetKey={() => id} errorComponent={PageError}>
                            <TerminalPane
                              id={id}
                              running={terminalRunning(state, id)}
                              active={id === terminalId}
                              kept={watched[id]?.ended && watched[id]}
                              name={where?.name}
                              command={!!where && !where.session}
                              glyph={where?.glyph}
                              finding={id === terminalId ? finding : 0}
                              onFindClose={() => setFinding(0)}
                              here={!!where && !where.relay && where.machine.id === here}
                              workspace={where?.session && !where.relay ? where.workspace.id : undefined}
                              changesOf={where?.relay ? undefined : where?.workspace.id}
                              onFile={where && !where.relay ? (file) => openChanges(where.workspace.id, file) : undefined}
                            />
                          </CatchBoundary>
                        </div>
                      );
                    })}
                    <div {...frozen} className="absolute inset-0 empty:hidden">
                      <Shell.Provider value={shellValue}>
                        <Outlet />
                      </Shell.Provider>
                    </div>
                    <div className="pointer-events-none absolute inset-x-0 bottom-0 z-20 flex flex-wrap content-end items-end justify-end gap-2 p-2 empty:hidden">
                      {!next && noneNext > 0 && (
                        <p role="status" className="flex-none rounded-lg border border-neutral-700 bg-neutral-900 px-3 py-2 text-sm text-neutral-300 shadow-lg shadow-black/50">
                          {located && needsYouIn(located.glyph, located.workspace.factory) ? "No other terminal needs you" : "No terminal needs you"}
                        </p>
                      )}
                      {onFlow && <WaitingList />}
                      {onFlow && <ChangesDock board={board} />}
                    </div>
                  </div>
                  {!terminalId && (
                    <PhoneNav needs={needs} />
                  )}
                </main>
                {stepsOpen && stepsOf && (
                  <StepsPanel
                    key={located?.session ?? terminalId}
                    of={stepsOf}
                    onClose={() => setStepsOpen(false)}
                    focusClose={stepsFocus === terminalId}
                    onFocused={() => setStepsFocus(undefined)}
                    stale={stale}
                    onFile={located && ((file) => openChanges(located.workspace.id, file))}
                  />
                )}
              </div>
              <ChangesPanel
                workspace={changesOf ? workspaceIn(machines, changesOf.workspace)?.workspace : undefined}
                file={changesOf?.file}
                onClose={() => setChangesOf(undefined)}
              />
              <JumpPalette
                machines={machines}
                open={jump !== undefined}
                onOpenChange={(open) => setJump(open ? "jump" : undefined)}
                onCreate={(task, project) => (project ? openTask({ project, task, name: "" }) : openCreate(task))}
                current={terminalId && located ? { terminal: terminalId, title: `${located.workspace.name} / ${located.name}` } : undefined}
                besideOnly={jump === "beside"}
                onBeside={openBeside}
                commands={commands}
                settings={settingsFound}
                board={board}
                headings={COLUMN_NAMES}
                projects={state.settings.projects}
              />
              {newTask}
              <KeySheet open={keysOpen} onOpenChange={setKeysOpen} />
              <Announcer spoken={spoken} />
              <div className="pointer-events-none fixed inset-x-2 top-14 z-40 flex flex-col gap-2 md:inset-x-auto md:right-4 md:w-[24rem]">
                <LinkBanner
                  link={link}
                  remembered={remembering ? memory?.at : undefined}
                  awaited={{ machines: contact.awaited.machines.map(nameOf), projects: contact.awaited.projects.map(projectName) }}
                  missed={contact.missed && { at: contact.missed.at, machines: contact.missed.machines.map(nameOf), projects: contact.missed.projects.map(projectName) }}
                />
                {notify.notify.away && <Away records={sent.records} synced={sent.synced} machines={machines} onOpen={show} onShown={setCaughtUp} />}
                {taskWarning && (
                  <div
                    role="alert"
                    aria-label="Task warning"
                    className="pointer-events-auto flex items-start gap-3 rounded-xl border border-amber-400/40 bg-neutral-900 px-4 py-3 text-sm text-amber-200 shadow-2xl shadow-black/50"
                  >
                    <span className="min-w-0 flex-1 break-words whitespace-pre-line">{taskWarning}</span>
                    <button type="button" onClick={() => setTaskWarning(undefined)} className="-my-0.5 shrink-0 rounded px-1.5 py-0.5 text-xs text-neutral-400 hover:bg-neutral-800 hover:text-neutral-100">
                      Dismiss
                    </button>
                  </div>
                )}
                <Toasts news={news} machines={machines} here={here} onScreen={pair ? [pair.left, pair.right] : terminalId ? [terminalId] : []} covered={notify.notify.away ? caughtUp : []} onOpen={show} />
              </div>
              {sessionIn && <NewSessionIn id={sessionIn.id} name={sessionIn.name} machines={machines} onClose={() => setSessionIn(undefined)} onStarted={land} />}
            </div>
          </TerminalActions>
        </SplitEnded.Provider>
      </FlowBoardContext.Provider>
      </Faces.Provider>
      </Keyboards.Provider>
    </FactoryContext.Provider>
  );
}

function NewSessionIn({ id, name, machines, onClose, onStarted }: { id: string; name: string; machines: MachineView[]; onClose: () => void; onStarted: (session: string) => void }) {
  const found = workspaceIn(machines, id);
  if (!found) return <NewSession key={id} workspace={id} name={name} project={name} onClose={onClose} onStarted={onStarted} />;
  return <NewSession key={id} workspace={id} name={name} project={found.workspace.project} branch={found.workspace.branch} machine={{ id: found.machine.id, name: found.machine.name }} onClose={onClose} onStarted={onStarted} />;
}

function UnmatchedFlow() {
  const href = useRouterState({ select: (s) => s.location.href });
  return (
    <CatchBoundary getResetKey={() => href} errorComponent={PageError}>
      <FlowRoute />
    </CatchBoundary>
  );
}

const rootRoute = createRootRoute({
  validateSearch: rootSearch,
  notFoundComponent: UnmatchedFlow,
  errorComponent: WindowError,
  component: () => (
    <FleetViewProvider>
      <ComposerDraftsProvider>
        <Layout />
      </ComposerDraftsProvider>
    </FleetViewProvider>
  ),
});
const indexRoute = createRoute({ getParentRoute: () => rootRoute, path: "/", component: FlowRoute, errorComponent: PageError });
const terminalRoute = createRoute({ getParentRoute: () => rootRoute, path: "/terminals/$terminalId" });
const machinesRoute = createRoute({ getParentRoute: () => rootRoute, path: "/machines", component: MachinesRoute, errorComponent: PageError });
const directorRoute = createRoute({ getParentRoute: () => rootRoute, path: "/director", component: DirectorRoute, errorComponent: PageError });
const storageRoute = createRoute({ getParentRoute: () => rootRoute, path: "/machines/$machine/storage", component: StorageRoute, errorComponent: PageError });
const settingsRoute = createRoute({ getParentRoute: () => rootRoute, path: "/settings", component: SettingsRoute, errorComponent: PageError });
const settingsIndexRoute = createRoute({ getParentRoute: () => settingsRoute, path: "/" });
const settingsCategoryRoute = createRoute({
  getParentRoute: () => settingsRoute,
  path: "$category",
  beforeLoad: ({ params, location }) => {
    const section = movedToBrowser.get(params.category);
    if (section) throw redirect({ to: "/settings/$category", params: { category: "browser" }, hash: spotOn("browser")(location.hash) ? location.hash : section, replace: true });
  },
});
const settingsAccessRoute = createRoute({ getParentRoute: () => settingsRoute, path: "accounts/access" });
const settingsMachineRoute = createRoute({ getParentRoute: () => settingsRoute, path: "machines/$machine" });
const settingsIntegrationRoute = createRoute({ getParentRoute: () => settingsRoute, path: "integrations/$integration" });
const settingsWorkflowRoute = createRoute({ getParentRoute: () => settingsRoute, path: "projects/$project/workflow" });

export const routeTree = rootRoute.addChildren([
  indexRoute,
  terminalRoute,
  machinesRoute,
  directorRoute,
  storageRoute,
  settingsRoute.addChildren([settingsIndexRoute, settingsCategoryRoute, settingsAccessRoute, settingsMachineRoute, settingsIntegrationRoute, settingsWorkflowRoute]),
]);
export const router = createRouter({ routeTree });

declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router;
  }
}

declare module "@tanstack/history" {
  interface HistoryState {
    pick?: number;
  }
}
