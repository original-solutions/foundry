import { useQuery } from "@tanstack/react-query";
import { createRootRoute, createRoute, createRouter, Link, useNavigate, useParams, useRouterState, useSearch } from "@tanstack/react-router";
import { useEffect, useMemo, useRef, useState } from "react";
import { Board, lensOf } from "./Board";
import { FactoryView } from "./FactoryView";
import { FactoryContext } from "./factory";
import { Keyboards } from "./HostRunCard";
import { faces, Faces } from "./face";
import { ChangesPanel } from "./ChangesPanel";
import { LinkBanner, Unreachable } from "./Connection";
import { useCreateWorkspace } from "./Composer";
import { JumpPalette } from "./JumpPalette";
import { ComposerDraftsProvider } from "./composerDraft";
import { useCommands } from "./commands";
import { Launchpad } from "./Launchpad";
import { NewSession } from "./NewSession";
import { NewTask } from "./NewTask";
import { rootSearch } from "./routing";
import { readShare, SHARE_FAILED, SHARE_GONE } from "./share";
import { SessionList, useSessionsList } from "./SessionList";
import { StepsPanel, type StepsOf } from "./StepsPanel";
import { beside, follow, type Split } from "./split";
import { touched, withoutTab } from "./tabs";
import { TerminalHeader } from "./TerminalHeader";
import { TerminalPane } from "./TerminalPane";
import { TerminalActions } from "./TerminalMenu";
import { fleet, locate, needsYouIn, rows, terminalRunning, withFactory } from "./fleet";
import { useSettingsKey, useShortcut } from "./shortcut";
import { useBriefs } from "./useBriefs";
import { machineQuery } from "./api";
import { useFleet } from "./useFleet";
import { Announcer, useAlerts } from "./AlertsBell";
import { KeySheet, useHelpKey } from "./KeySheet";
import { Away } from "./Away";
import { Toasts } from "./Toasts";
import { onPlace, TopBar } from "./TopBar";
import { PhoneNav } from "./PhoneNav";
import { MachinesPage } from "./Machines";
import { useMemory } from "./memory";
import { MD, useMediaQuery } from "./media";
import { FleetAlerts, useFleetAlerts, type FleetAlertsSummary } from "./attention/AttentionList";
import { WaitingList } from "./placement/WaitingList";
import { upNext } from "./needing";
import { NextUp, useOpenStanding } from "./NextUp";
import { SplitEnded } from "./SplitTasks";
import { SettingsPage } from "./SettingsPage";

function Layout() {
  const { state: sent, connected, samples, link } = useFleet();
  const memory = useMemory(sent, link.lostAt === undefined);
  const remembering = !sent.synced && memory !== undefined;
  const state = remembering ? { records: memory.records, settings: memory.settings, synced: true, held: {}, capabilities: {} } : sent;
  const { terminalId } = useParams({ strict: false });
  const onMachines = useRouterState({ select: (s) => onPlace("/machines", s.location.pathname) });
  const onFactory = useRouterState({ select: (s) => onPlace("/factory", s.location.pathname) });
  const onSettings = useRouterState({ select: (s) => s.location.pathname.startsWith("/settings") });
  const briefs = useBriefs(state.records);
  const { data: here } = useQuery(machineQuery);
  const machines = useMemo(
    () => withFactory(fleet(state.records, state.settings, briefs, state.online, here, { status: state.status, acting: state.acting }), state.factory, state.settings.project_factory),
    [state.records, state.settings, briefs, state.online, here, state.status, state.acting, state.factory],
  );
  const keyboards = useMemo(() => ({ sessions: state.hostSessions, factory: state.factory }), [state.hostSessions, state.factory]);
  const projectFaces = useMemo(() => faces(state.settings.projects), [state.settings.projects]);
  const narrow = useNarrow();
  const sessionsButton = useRef<HTMLButtonElement>(null);
  const list = useSessionsList(terminalId, sessionsButton);
  const [jump, setJump] = useState<"jump" | "beside">();
  const [split, setSplit] = useState<Split>();
  const [create, setCreate] = useState<{ open: boolean; task: string; machine: string | undefined; files?: File[]; note?: string; share?: string }>({ open: false, task: "", machine: undefined });
  const [stepsOpen, setStepsOpen] = useState(false);
  const [finding, setFinding] = useState(0);
  const [changesOf, setChangesOf] = useState<{ workspace: string; file?: string }>();
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const lens = lensOf(pathname);
  const [changesAt, setChangesAt] = useState(pathname);
  if (changesAt !== pathname) {
    setChangesAt(pathname);
    if (changesOf) setChangesOf(undefined);
  }
  const [pageAt, setPageAt] = useState<string>();
  if (pageAt !== undefined && pageAt !== pathname) setPageAt(undefined);
  const sessionsPage = narrow && pageAt === pathname;
  const [sessionIn, setSessionIn] = useState<{ id: string; name: string }>();
  const [landing, setLanding] = useState<string>();
  const [taskWarning, setTaskWarning] = useState<string>();
  const started = (session: string, warning: string | null) => {
    setLanding(session);
    setTaskWarning(warning ?? undefined);
  };
  const launch = useCreateWorkspace();
  const navigate = useNavigate();
  const located = terminalId ? locate(machines, terminalId, state.hostSessions, state.hostWorkspaces) : undefined;
  const stepsOf: StepsOf | undefined = !located
    ? undefined
    : located.session
      ? { kind: "session", id: located.session, name: located.name, title: located.title, glyph: located.glyph, label: located.label, workspace: located.workspace.id }
      : { kind: "shell", name: located.name };

  const gone = useMemo(() => new Set(state.records.flatMap((r) => (r.kind === "terminal" && r.deleted ? [r.body.id] : []))), [state.records]);
  const [attached, setAttached] = useState<string[]>([]);
  const [seen, setSeen] = useState<Record<string, string>>({});
  const [opened, setOpened] = useState<string>();
  if (terminalId !== opened) {
    setOpened(terminalId);
    const next = follow(split, opened, terminalId);
    setSplit(next);
    if (terminalId) setAttached(touched(attached, terminalId, next ? [next.left, next.right] : []));
  }
  if (terminalId && located && seen[terminalId] !== located.label) setSeen({ ...seen, [terminalId]: located.label });
  const tabs = located ? rows(located.workspace) : [];
  const [lastTabs, setLastTabs] = useState<string[]>([]);
  if (located && tabs.map((t) => t.terminal).join() !== lastTabs.join()) setLastTabs(tabs.map((t) => t.terminal));
  const [left, setLeft] = useState<{ from: string; to?: string }>();
  if (terminalId && gone.has(terminalId) && left?.from !== terminalId) {
    setLeft({ from: terminalId, to: withoutTab(lastTabs.filter((id) => id === terminalId || !gone.has(id)), terminalId).next });
  }
  useEffect(() => {
    if (left) void navigate(left.to ? { to: "/terminals/$terminalId", params: { terminalId: left.to } } : { to: "/" });
  }, [left, navigate]);
  if (attached.some((id) => id !== terminalId && gone.has(id))) setAttached(attached.filter((id) => id === terminalId || !gone.has(id)));
  if (split && (gone.has(split.left) || gone.has(split.right))) setSplit(undefined);
  const pair = split && terminalId && (split.left === terminalId || split.right === terminalId) ? split : undefined;

  const [landed, setLanded] = useState<string>();
  const arrived = landing ? machines.flatMap((m) => m.workspaces).find((w) => w.sessions.some((s) => s.id === landing)) : undefined;
  if (arrived) {
    const session = arrived.sessions.find((s) => s.id === landing)!;
    setLanding(undefined);
    setLanded(session.terminal);
  }
  useEffect(() => {
    if (landed) void navigate({ to: "/terminals/$terminalId", params: { terminalId: landed } });
  }, [landed, navigate]);

  const changed = new Set(
    machines.flatMap((m) => m.workspaces.flatMap((w) => rows(w).flatMap((t) => (seen[t.terminal] !== undefined && seen[t.terminal] !== t.label ? [t.terminal] : [])))),
  );
  const show = (id: string) => void navigate({ to: "/terminals/$terminalId", params: { terminalId: id } });
  const { spoken, news, ...notify } = useAlerts(machines, sent.synced, show);
  const [caughtUp, setCaughtUp] = useState<string[]>([]);
  const [keysOpen, setKeysOpen] = useState(false);
  useHelpKey(() => setKeysOpen(true));
  const closePane = (id: string) => {
    setSplit(undefined);
    if (pair && id === terminalId) show(id === pair.left ? pair.right : pair.left);
  };
  const openBeside = (id: string) => {
    if (!terminalId || id === terminalId) return;
    setSplit(beside(pair, terminalId, id));
    show(id);
  };
  const focusPane = (id: string) => (event: React.SyntheticEvent) => {
    if (id === terminalId || (event.target instanceof Element && event.target.closest("button"))) return;
    show(id);
  };
  const openJump = () => setJump("jump");
  const openChanges = (workspace: string, file?: string) => setChangesOf({ workspace, file });
  const openCreate = (task = "", machine?: string) => setCreate({ open: true, task, machine });
  const shared = useSearch({ from: "__root__", select: (search) => search.share });
  useEffect(() => {
    if (shared === undefined) return;
    let live = true;
    void readShare(shared).then((share) => {
      if (!live) return;
      if (share === "failed") return setCreate({ open: true, task: "", machine: undefined, note: SHARE_FAILED });
      setCreate(share === "gone" ? { open: true, task: "", machine: undefined, note: SHARE_GONE } : { open: true, task: share.task, machine: undefined, files: share.files, share: shared });
      void navigate({ to: ".", search: (search) => ({ ...search, share: undefined }), replace: true });
    });
    return () => {
      live = false;
    };
  }, [shared, navigate]);
  const openSessionsPage = () => {
    if (terminalId) void navigate({ to: "/" }).then(() => setPageAt("/"));
    else setPageAt(pathname);
  };
  const toggleSessions = () => {
    if (!narrow) list.toggle();
    else if (sessionsPage) setPageAt(undefined);
    else openSessionsPage();
  };

  useShortcut("k", () => setJump((open) => (open ? undefined : "jump")));
  useShortcut("b", toggleSessions);
  useSettingsKey(() => void navigate({ to: "/settings" }));
  useShortcut("f", terminalId ? () => setFinding((n) => n + 1) : undefined);
  useShortcut("\\", terminalId ? () => (split ? setSplit(undefined) : setJump("beside")) : undefined);
  const fleetAlerts = useFleetAlerts();
  const alerts: FleetAlertsSummary = { count: fleetAlerts.items.length, failed: fleetAlerts.error !== null, present: fleetAlerts.present };
  const next = upNext(machines, terminalId);
  const standing = useOpenStanding(terminalId, located !== undefined && needsYouIn(located.glyph, located.workspace.factory));
  const [noneNext, setNoneNext] = useState(0);
  useEffect(() => {
    if (!noneNext) return;
    const timer = setTimeout(() => setNoneNext(0), 2500);
    return () => clearTimeout(timer);
  }, [noneNext]);
  useShortcut("j", () => (next ? show(next.next.terminal) : setNoneNext((n) => n + 1)));
  const commands = useCommands({
    screen: terminalId ? "terminal" : onMachines ? "machines" : onFactory ? "factory" : onSettings ? "settings" : lens && lens !== "lanes" ? lens : "board",
    next,
    onNext: show,
    onCreate: () => openCreate(),
    onKeys: () => setKeysOpen(true),
    onSessions: toggleSessions,
    changes: terminalId && located ? { workspace: located.workspace.name, open: () => openChanges(located.workspace.id) } : undefined,
  });

  if (!state.synced && link.lostAt !== undefined) return <Unreachable link={link} />;
  const stale = link.lostAt !== undefined || remembering;
  const frozen = { "data-fleet": true, "data-stale": stale || undefined };
  const workspaces = machines.flatMap((m) => m.workspaces);
  const firstRun = !terminalId && !onMachines && !onFactory && !onSettings && state.synced && ((workspaces.length === 0 && !(state.hostWorkspaces ?? []).some((w) => !w.removed) && !Object.values(state.factory ?? {}).some((status) => status.runs.length > 0)) || launch.create.isPending || (launch.made && launch.create.isError));
  const board = !terminalId && !onMachines && !onFactory && !onSettings && !firstRun && !sessionsPage;
  const lanesShown = board && lens === "lanes";

  return (
    <FactoryContext.Provider value={sent.synced ? (sent.settings.project_factory ?? {}) : undefined}>
      <Keyboards.Provider value={keyboards}>
      <Faces.Provider value={projectFaces}>
        <SplitEnded.Provider value={setTaskWarning}>
          <TerminalActions
            machines={machines}
            stale={stale}
            current={terminalId}
            onOpen={show}
            onBeside={openBeside}
            onSteps={(id) => {
              setStepsOpen(true);
              show(id);
            }}
            onChanges={openChanges}
            onFind={() => setFinding((n) => n + 1)}
            onNewSession={(id, name) => setSessionIn({ id, name })}
          >
            <div className="flex h-dvh flex-col overflow-hidden bg-neutral-950 text-neutral-100">
              <div {...frozen} className="flex shrink-0 flex-col">
                <TopBar
                  machines={machines}
                  factory={state.factory}
                  alerts={alerts}
                  sessionsOpen={list.open}
                  sessionsButton={sessionsButton}
                  onSessions={list.toggle}
                  onJump={openJump}
                  onCreate={() => openCreate()}
                />
              </div>
              <div className="relative flex min-h-0 flex-1">
                {!narrow && list.open && (
                  <div {...frozen} className={`${list.docked ? "" : "absolute inset-y-0 left-0 z-30"} flex shrink-0`}>
                    <SessionList machines={machines} selected={terminalId} docked={list.docked} focus={list.asked} onDock={list.dock} onPick={list.pick} />
                  </div>
                )}
                <main className="flex min-w-0 flex-1 flex-col">
                  <div className="flex max-h-[50dvh] shrink-0 flex-wrap content-start gap-2 overflow-y-auto p-2 empty:hidden">
                    {!lanesShown && next && <NextUp next={next.next} others={next.others} open={standing} />}
                    {!next && noneNext > 0 && (
                      <p role="status" className="flex-none self-start rounded-lg border border-neutral-700 bg-neutral-900 px-3 py-2 text-sm text-neutral-300 shadow-lg shadow-black/50">
                        {located && needsYouIn(located.glyph, located.workspace.factory) ? "Nothing else needs you" : "Nothing needs you"}
                      </p>
                    )}
                    {firstRun && <WaitingList />}
                    {firstRun && fleetAlerts.present && (
                      <div className="pointer-events-auto basis-full">
                        <FleetAlerts {...fleetAlerts} />
                      </div>
                    )}
                    {!lanesShown && !firstRun && fleetAlerts.present && (
                      <Link to="/" className="pointer-events-auto flex-none self-start rounded-lg border border-neutral-700 bg-neutral-900 px-3 py-2 text-sm font-medium text-neutral-300 shadow-lg shadow-black/50 hover:bg-neutral-800">
                        {alerts.failed ? "Alerts unread" : `${alerts.count} ${alerts.count === 1 ? "alert" : "alerts"}`}
                      </Link>
                    )}
                  </div>
                  {terminalId && (
                    <div {...frozen} className="flex shrink-0">
                      {(pair ? [pair.left, pair.right] : [terminalId]).map((id) => (
                        <div key={id} className="contents" onPointerDown={focusPane(id)}>
                          <TerminalHeader
                            id={id}
                            located={id === terminalId ? located : locate(machines, id, state.hostSessions, state.hostWorkspaces)}
                            onSessions={openSessionsPage}
                            onJump={openJump}
                            onChanges={openChanges}
                            onSteps={id === terminalId ? () => setStepsOpen(!stepsOpen) : undefined}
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
                      const where = locate(machines, id, state.hostSessions, state.hostWorkspaces);
                      return (
                        <div key={id} data-testid={`pane-${id}`} onPointerDownCapture={side && focusPane(id)} onFocusCapture={side && focusPane(id)} className={`absolute ${place} ${seen}`}>
                          <TerminalPane
                            id={id}
                            running={terminalRunning(state, id)}
                            active={id === terminalId}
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
                        </div>
                      );
                    })}
                    <div {...frozen} className="absolute inset-0 empty:hidden">
                      {sessionsPage && <SessionList machines={machines} selected={terminalId} docked={false} page focus={false} onPick={() => setPageAt(undefined)} />}
                      {firstRun && !sessionsPage && <Launchpad projects={state.settings.projects} workspaces={workspaces} launch={launch} onCreated={started} onMenu={openSessionsPage} settings={state.settings} held={here ? state.held[here] : undefined} />}
                      {!terminalId && !sessionsPage && onFactory && state.synced && <FactoryView statuses={state.factory} settings={state.settings} machines={machines} onChanges={openChanges} records={state.records} synced={sent.synced} />}
                      {!terminalId && !sessionsPage && onSettings && state.synced && <SettingsPage notify={notify} machines={machines} here={here} state={state} />}
                      {!terminalId && !sessionsPage && onMachines && <MachinesPage machines={machines} history={samples} here={here} connected={connected} onCreate={(machine) => openCreate("", machine)} factory={state.factory} settings={state.settings} hostWorkspaces={state.hostWorkspaces} hostSessions={state.hostSessions} />}
                      {board && state.synced && (
                        <Board
                          machines={machines}
                          projects={state.settings.projects}
                          factory={state.factory}
                          onJump={openJump}
                          onCreated={started}
                          onChanges={openChanges}
                          stale={stale}
                          hostSessions={state.hostSessions}
                          hostWorkspaces={state.hostWorkspaces}
                          settings={state.settings}
                          held={here ? state.held[here] : undefined}
                          onSteps={(id) => {
                            setStepsOpen(true);
                            show(id);
                          }}
                        />
                      )}
                    </div>
                  </div>
                  {!terminalId && (
                    <PhoneNav machines={machines} factory={state.factory} stale={stale} sessions={sessionsPage} onSessions={openSessionsPage} onPage={() => setPageAt(undefined)} />
                  )}
                </main>
                {stepsOpen && stepsOf && (
                  <StepsPanel
                    key={located?.session ?? terminalId}
                    of={stepsOf}
                    onClose={() => setStepsOpen(false)}
                    stale={stale}
                    onFile={located && ((file) => openChanges(located.workspace.id, file))}
                  />
                )}
              </div>
              <ChangesPanel
                workspace={machines.flatMap((m) => m.workspaces).find((w) => w.id === changesOf?.workspace)}
                file={changesOf?.file}
                onClose={() => setChangesOf(undefined)}
              />
              <JumpPalette
                machines={machines}
                open={jump !== undefined}
                onOpenChange={(open) => setJump(open ? "jump" : undefined)}
                onCreate={openCreate}
                current={terminalId && located ? { terminal: terminalId, title: `${located.workspace.name} / ${located.name}` } : undefined}
                besideOnly={jump === "beside"}
                onBeside={openBeside}
                commands={commands}
              />
              <NewTask
                projects={state.settings.projects}
                workspaces={workspaces}
                open={create.open}
                onOpenChange={(open) => setCreate((c) => ({ ...c, open }))}
                task={create.task}
                machine={create.machine}
                files={create.files}
                note={create.note}
                share={create.share}
                settings={state.settings}
                held={here ? state.held[here] : undefined}
                onCreated={setLanding}
              />
              <KeySheet open={keysOpen} onOpenChange={setKeysOpen} />
              <Announcer spoken={spoken} />
              <div className="pointer-events-none fixed inset-x-2 top-14 z-40 flex flex-col gap-2 md:inset-x-auto md:right-4 md:w-[24rem]">
                <LinkBanner link={link} remembered={remembering ? memory.at : undefined} />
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
              {sessionIn && <NewSession key={sessionIn.id} workspace={sessionIn.id} name={sessionIn.name} onClose={() => setSessionIn(undefined)} onStarted={setLanding} />}
            </div>
          </TerminalActions>
        </SplitEnded.Provider>
      </Faces.Provider>
      </Keyboards.Provider>
    </FactoryContext.Provider>
  );
}

function useNarrow(): boolean {
  return !useMediaQuery(MD, true);
}

const rootRoute = createRootRoute({
  validateSearch: rootSearch,
  component: () => (
    <ComposerDraftsProvider>
      <Layout />
    </ComposerDraftsProvider>
  ),
});
const indexRoute = createRoute({ getParentRoute: () => rootRoute, path: "/" });
const terminalRoute = createRoute({ getParentRoute: () => rootRoute, path: "/terminals/$terminalId" });
const shippingRoute = createRoute({ getParentRoute: () => rootRoute, path: "/shipping" });
const timelineRoute = createRoute({ getParentRoute: () => rootRoute, path: "/timeline" });
const machinesRoute = createRoute({ getParentRoute: () => rootRoute, path: "/machines" });
const factoryRoute = createRoute({ getParentRoute: () => rootRoute, path: "/factory" });
const settingsRoute = createRoute({ getParentRoute: () => rootRoute, path: "/settings" });
const settingsCategoryRoute = createRoute({ getParentRoute: () => rootRoute, path: "/settings/$category" });
const settingsMachineRoute = createRoute({ getParentRoute: () => rootRoute, path: "/settings/machines/$machine" });
const settingsIntegrationRoute = createRoute({ getParentRoute: () => rootRoute, path: "/settings/integrations/$integration" });

export const routeTree = rootRoute.addChildren([indexRoute, shippingRoute, timelineRoute, terminalRoute, machinesRoute, factoryRoute, settingsRoute, settingsCategoryRoute, settingsMachineRoute, settingsIntegrationRoute]);
export const router = createRouter({ routeTree });

declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router;
  }
}
