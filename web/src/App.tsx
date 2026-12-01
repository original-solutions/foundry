import { useQuery } from "@tanstack/react-query";
import { createRootRoute, createRoute, createRouter, Link, useNavigate, useParams, useRouterState } from "@tanstack/react-router";
import { useEffect, useMemo, useRef, useState } from "react";
import { Board, lensOf } from "./Board";
import { FactoryView } from "./FactoryView";
import { FactoryContext } from "./factory";
import { faces, Faces } from "./face";
import { ChangesPanel } from "./ChangesPanel";
import { LinkBanner, Unreachable } from "./Connection";
import { useCreateWorkspace } from "./Composer";
import { JumpPalette } from "./JumpPalette";
import { useCommands } from "./commands";
import { Launchpad } from "./Launchpad";
import { NewSession } from "./NewSession";
import { NewTask } from "./NewTask";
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

/**
 * One bar across the top of every page (`TopBar`): the app's name, the board, the factory and the
 * machines as links with what needs you, what is held up and what is offline on them, Sessions,
 * Jump to, New task and Settings. Under it, the page the URL names: the terminal
 * (`/terminals/$terminalId`) under its header filling the rest, or a view. The board is the
 * directory of workspaces; the Sessions list (`SessionList`) is the one list of terminals, every
 * one by state with its machine. On a wide screen the top bar's Sessions button, or Cmd+B, opens it
 * docked beside the page, which keeps it open, or floating over the page, which closes it when a
 * session is picked, on Escape or on a press in the page, as this browser's preference says
 * (`useSessionsList`). On a narrow screen the board is the home, with a bar at the bottom
 * (`PhoneNav`) that carries the places the top bar names on a wide screen and Sessions, a tab like
 * them: it shows the list as the page between the two bars, and an open terminal's header opens it
 * too (from the board, which it goes to). Any change of address takes that page away. Cmd+K (or
 * Ctrl+K outside the terminal, where the shell keeps it) opens the jump palette over everything:
 * every terminal, and every view and action of the app, so the factory and the timeline are
 * reached from a phone too.
 *
 * One bar heads the terminal: its workspace, then the workspace's terminals as tabs with their
 * states, and a + that starts another session or shell in it. Short of room, it gives up what
 * matters least first, keeping the workspace and the open tab. The few terminals shown last (and
 * both sides of a split) keep their pane attached behind the others, so going back to one is
 * instant, from its tab or another workspace; an older one attaches again when shown and gets its
 * screen and scrollback back from the holder.
 *
 * With nothing open, the board (`/`) shows every workspace as a card with its live states and changes
 * (or as one line of a list, for a large fleet), grouped by what each needs or, at `/shipping`, by how far its work has shipped; or,
 * at `/timeline`, every session's turns on one clock, with the stretches each waited on you striped and added up in a row over the
 * lanes; a turn opens its terminal with the steps column. Each is a URL of its own, chosen by three links in the board's head.
 *
 * Every project has a face, two letters on a tile of its own hue drawn from the shared project
 * list, the same on every machine. A workspace carries it on its card and list line and its
 * terminal's bar, and the task box's project buttons show it, so a long list reads by project at a glance.
 *
 * A fleet with no workspaces opens on one question, what Claude should work on, and a box to
 * answer it in: the task names the workspace and its branch, Start makes it and lands in its
 * session already at work, and the three states it will show are explained under it. With no
 * project yet, it first asks for the repo, named from its address, then opens the task box on it.
 *
 * The machines view (`/machines`, from the top bar, under a heading of its own with no task box)
 * shows every machine as a card: its status, when it was last heard, its load drawn over the last
 * ten minutes from the samples this page has seen, its free memory and disk, its terminals by
 * state and its workspaces. It is headed by the machine a task Foundry places would go to now,
 * each card says whether it has room, and either opens the New task dialog set to a machine.
 *
 * The Factory view (`/factory`, from the top bar) is headed by the line: how many
 * issues stand ready, building, held up and finished across the projects that are on, with the
 * fleet's factory settings as one line under it, which links to Settings → Factory. Each project has its switch, login and
 * pause, its lease holder and generation or why it is idle, and its issues in the line's four
 * stations side by side: the ready queue, live runs with a Stop that asks first, runs held up, and
 * the last finished. It takes the place of the board.
 *
 * A workspace is made one way, from a task box: the first run's, the board's top line, or the
 * New task dialog (the top bar's button, or the palette with what was typed as the task). It is landed in: once its session shows up, its terminal opens, its setup shell a tab beside it.
 * A task written as a list can be split into a workspace per item; those are not landed in.
 *
 * A workspace's changes since its base open as a sheet from the header or the workspace's row, each
 * diff coloured as code in its file's language, with the words a changed line changed marked.
 *
 * The header's Steps button shows, in a column at the right (the whole screen on a narrow one),
 * every prompt, tool call and question of the session with the keyboard, turn by turn, or, switched
 * to its files, every file it read or changed and every command it ran, each once; an edit opens
 * its file's diff in the changes sheet. It follows whichever terminal is open until it is closed.
 *
 * Cmd+F (Ctrl+F outside the terminal) or the header's Find button finds text in the whole
 * scrollback of the terminal with the keyboard; the bar follows it as the steps column does.
 *
 * Each session is named by its first prompt, and a busy one says what it is doing, from the
 * daemon's briefs of its hooks. A name you give it shows in place of the first prompt on every
 * machine: double-click its name in its tab, or pick Rename in its menu.
 *
 * The browser tab shows the fleet's state in its title and icon. A session you are not looking at
 * that finishes its turn or needs you is told once: as a card at the top right while you are at
 * the page, or as a desktop alert while you are not; coming back after a while, a catch-up card
 * heads the same stack. Settings → Notifications, reached from Settings or the palette, is where all three are set; a screen reader hears the
 * news whatever it is set to. While any terminal needs you, a strip heads the page, in its flow above
 * the machines, the factory, Settings, an open terminal's header or the board's shipping and timeline lenses: how many need you and the next
 * one, which it (or Cmd+J from anywhere) opens, in the board's order. On the board's lanes the Needs you
 * section is that queue, so no strip shows there. Beside the strip, on every page but the board's lanes, an "N alerts" chip
 * ("Alerts unread" when the read failed) goes to the board while the fleet has alerts (`useFleetAlerts`), which the top bar's Board link marks with a dot too; the board lists them.
 * The first-run page has no board, so there the strip holds the waiting list and the Fleet alerts group in place of the chip.
 *
 * Settings (`/settings`, `/settings/$category`, `/settings/machines/$machine`, `/settings/integrations/$integration`) takes the place of the
 * board: categories on the left in two groups, Fleet (Factory, Projects, Machines, Integrations) and This browser
 * (Notifications, Appearance, Keyboard), each but Keyboard with a line of its current values (hidden
 * below 720px, where the nav is one row of categories), and the chosen category's page on the right. Changes to shared settings collect in a review bar and are saved
 * together; a browser setting saves as it changes. The Settings link (three sliders) at the right of the top bar, which carries a dot and goes to
 * Settings → Machines while a release waits, Cmd+, (Ctrl+, off macOS) outside a field or the terminal, and the jump palette's
 * "Settings" and "Settings: {category}" entries all open it.
 *
 * ? (outside a field or the terminal) or the palette's Keyboard shortcuts lists every key the app
 * answers. The Sessions list is one Tab stop that the arrows walk.
 *
 * Right-clicking (or long-pressing) a terminal anywhere it is listed, the header's More button, or
 * Tab on it in the palette, lists what can be done with it: open, open beside, steps, changes, a
 * new session or shell in its workspace, and ending it. Ending a terminal that still
 * runs asks first; one that already ended is cleared at once, as are all of a workspace's ended
 * ones from its menu, and every ended one in the fleet from the board's Quiet lane. When the open terminal is gone, its neighbouring tab shows, or the board.
 *
 * On a wide screen a second terminal can be shown beside the open one (the header's split button,
 * Cmd+\ or Shift+Enter in the palette), each with its own bar and tabs. The URL names the side with the
 * keyboard; pressing in the other side moves it there, and a terminal opened from anywhere takes
 * the side that has it. On a narrow screen only that side shows.
 *
 * A load paints at once the fleet this browser last saw, greyed with its working glyphs still,
 * and it comes alive when the daemon sends its state; a line says it is connecting only after a
 * second, and, if a try fails, that the daemon cannot be reached. With nothing remembered, a failed
 * try fills the page with where it looked and when it tries next, never an empty fleet. Once the
 * daemon has sent, a lost link greys everything and stills the working glyphs under a line that
 * says since when, until the daemon sends again; then a line says, once, that it is back.
 */
function Layout() {
  const { state: sent, connected, samples, link } = useFleet();
  // Until the daemon's first state, the fleet this browser last saw stands in for it, frozen.
  const memory = useMemory(sent, link.lostAt === undefined);
  const remembering = !sent.synced && memory !== undefined;
  const state = remembering ? { records: memory.records, settings: memory.settings, synced: true, held: {}, capabilities: {} } : sent;
  const { terminalId } = useParams({ strict: false });
  const onMachines = useRouterState({ select: (s) => onPlace("/machines", s.location.pathname) });
  const onFactory = useRouterState({ select: (s) => onPlace("/factory", s.location.pathname) });
  const onSettings = useRouterState({ select: (s) => s.location.pathname.startsWith("/settings") });
  const briefs = useBriefs(state.records);
  const { data: here } = useQuery(machineQuery);
  const traced = useMemo(() => new Set(Object.keys(briefs)), [briefs]);
  // Each factory run's workspace carries its run, so every view reads its terminals the same way.
  const machines = useMemo(
    () => withFactory(fleet(state.records, state.settings, briefs, state.online, here), state.factory, state.settings.project_factory),
    [state.records, state.settings, briefs, state.online, here, state.factory],
  );
  const projectFaces = useMemo(() => faces(state.settings.projects), [state.settings.projects]);
  const narrow = useNarrow();
  /** The Sessions list on a wide screen: shown, and docked or floating. */
  const sessionsButton = useRef<HTMLButtonElement>(null);
  const list = useSessionsList(terminalId, sessionsButton);
  /** The palette, and whether its picks open beside the open terminal. */
  const [jump, setJump] = useState<"jump" | "beside">();
  const [split, setSplit] = useState<Split>();
  /** The New task dialog: open, the task and machine it starts with, and a phone's shared files or the line that says the share is gone. */
  const [create, setCreate] = useState<{ open: boolean; task: string; machine: string; files?: File[]; note?: string }>({ open: false, task: "", machine: "" });
  /** Whether the steps column is shown. */
  const [stepsOpen, setStepsOpen] = useState(false);
  /** The find bar over the terminal with the keyboard: 0 closed, and one more each time it is asked for. */
  const [finding, setFinding] = useState(0);
  /** The workspace whose changes are open. */
  const [changesOf, setChangesOf] = useState<{ workspace: string; file?: string }>();
  // A workspace's changes belong to the page they were opened on: moving to another address,
  // Back included, closes them, so they never cover a page they were not opened over.
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const lens = lensOf(pathname);
  const [changesAt, setChangesAt] = useState(pathname);
  if (changesAt !== pathname) {
    setChangesAt(pathname);
    if (changesOf) setChangesOf(undefined);
  }
  /** The address the phone's Sessions page was opened at: it shows only there, so any change of address takes it away. */
  const [pageAt, setPageAt] = useState<string>();
  if (pageAt !== undefined && pageAt !== pathname) setPageAt(undefined);
  const sessionsPage = narrow && pageAt === pathname;
  /** The workspace a new session is being asked for from a terminal's actions. */
  const [sessionIn, setSessionIn] = useState<{ id: string; name: string }>();
  /** The session of a workspace just made, until it shows up and is opened. */
  const [landing, setLanding] = useState<string>();
  /** The daemon's warning about the last task started from the board's box or the first-run page, or how a split start ended after its box closed, until it is dismissed. */
  const [taskWarning, setTaskWarning] = useState<string>();
  /** Lands in a task's session, keeping the warning about its create, or clearing the last one when it has none. */
  const started = (session: string, warning: string | null) => {
    setLanding(session);
    setTaskWarning(warning ?? undefined);
  };
  /** The first-run page's create, held here so it outlives the page when its workspace arrives first. */
  const launch = useCreateWorkspace();
  const navigate = useNavigate();
  const located = terminalId ? locate(machines, terminalId) : undefined;
  const stepsOf: StepsOf | undefined = !located
    ? undefined
    : located.session
      ? { kind: "session", id: located.session, name: located.name, title: located.title, glyph: located.glyph, label: located.label, workspace: located.workspace.id }
      : { kind: "shell", name: located.name };

  const gone = useMemo(() => new Set(state.records.flatMap((r) => (r.kind === "terminal" && r.deleted ? [r.body.id] : []))), [state.records]);
  /** Terminals whose pane is attached, most recent first: the last few shown, and both sides of a split. */
  const [attached, setAttached] = useState<string[]>([]);
  /** The state each terminal had when it was last shown. */
  const [seen, setSeen] = useState<Record<string, string>>({});
  // Adjusted while rendering, so a terminal opened from anywhere is attached in the same paint.
  const [opened, setOpened] = useState<string>();
  if (terminalId !== opened) {
    setOpened(terminalId);
    const next = follow(split, opened, terminalId);
    setSplit(next);
    if (terminalId) setAttached(touched(attached, terminalId, next ? [next.left, next.right] : []));
  }
  if (terminalId && located && seen[terminalId] !== located.label) setSeen({ ...seen, [terminalId]: located.label });
  const tabs = located ? rows(located.workspace) : [];
  // The open workspace's tabs as last seen, so a terminal that goes knows its neighbours.
  const [lastTabs, setLastTabs] = useState<string[]>([]);
  if (located && tabs.map((t) => t.terminal).join() !== lastTabs.join()) setLastTabs(tabs.map((t) => t.terminal));
  // The open terminal was ended or archived: show its neighbouring tab, or the board.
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

  // Adjusted while rendering, like the panes above: once the new session shows up, it is opened.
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

  // Any workspace's terminals, so each side of a split marks its own tabs. A factory run's ended
  // terminals, and a live run's Ready sessions and open shells, say its stage, so a step change
  // marks their tabs once: chosen, not missed.
  const changed = new Set(
    machines.flatMap((m) => m.workspaces.flatMap((w) => rows(w).flatMap((t) => (seen[t.terminal] !== undefined && seen[t.terminal] !== t.label ? [t.terminal] : [])))),
  );
  const show = (id: string) => void navigate({ to: "/terminals/$terminalId", params: { terminalId: id } });
  // News is told from the daemon's own states only, never from the change between the remembered fleet and them.
  const { spoken, news, ...notify } = useAlerts(machines, sent.synced, show);
  /** The sessions the catch-up card lists, whose news it already shows. */
  const [caughtUp, setCaughtUp] = useState<string[]>([]);
  /** Whether the list of keys is open. */
  const [keysOpen, setKeysOpen] = useState(false);
  useHelpKey(() => setKeysOpen(true));
  /** Ends the split by closing side `id`; the other side keeps or takes the keyboard. */
  const closePane = (id: string) => {
    setSplit(undefined);
    if (pair && id === terminalId) show(id === pair.left ? pair.right : pair.left);
  };
  const openBeside = (id: string) => {
    if (!terminalId || id === terminalId) return;
    setSplit(beside(pair, terminalId, id));
    show(id);
  };
  /** Gives the keyboard to side `id` of the split when the user presses or tabs into it. */
  const focusPane = (id: string) => (event: React.SyntheticEvent) => {
    if (id === terminalId || (event.target instanceof Element && event.target.closest("button"))) return;
    show(id);
  };
  const openJump = () => setJump("jump");
  const openChanges = (workspace: string, file?: string) => setChangesOf({ workspace, file });
  const openCreate = (task = "", machine = "") => setCreate({ open: true, task, machine });
  // A phone's share lands at `/?share=<id>`: New task opens with it, or empty saying it is gone, and the address drops it.
  // A share that could not be read stays in the address, so a reload tries again.
  const shared = useRouterState({ select: (s) => (s.location.search as Record<string, unknown>).share });
  useEffect(() => {
    if (shared === undefined) return;
    let live = true;
    void readShare(String(shared)).then((share) => {
      if (!live) return;
      if (share === "failed") return setCreate({ open: true, task: "", machine: "", note: SHARE_FAILED });
      setCreate(share === "gone" ? { open: true, task: "", machine: "", note: SHARE_GONE } : { open: true, task: share.task, machine: "", files: share.files });
      void navigate({ to: ".", search: (search: Record<string, unknown>) => ({ ...search, share: undefined }), replace: true });
    });
    return () => {
      live = false;
    };
  }, [shared, navigate]);
  /** Shows the Sessions page on a phone: from a terminal, it leaves for the board and shows the page there, so the page is a place with the bottom bar. */
  const openSessionsPage = () => {
    if (terminalId) void navigate({ to: "/" }).then(() => setPageAt("/"));
    else setPageAt(pathname);
  };
  /** Opens or closes the Sessions list on a wide screen, and the Sessions page on a phone. */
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
  // With nothing to go to, Cmd+J says so for a moment rather than doing nothing (or Chrome opening Downloads).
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

  // Never had the daemon's state: say so, rather than show an empty fleet.
  if (!state.synced && link.lostAt !== undefined) return <Unreachable link={link} />;
  const stale = link.lostAt !== undefined || remembering;
  // Each part of the fleet greys on its own, so a terminal's own screen never does.
  const frozen = { "data-fleet": true, "data-stale": stale || undefined };
  const workspaces = machines.flatMap((m) => m.workspaces);
  // A fleet with no workspaces opens on the first-run page, kept while its create is under way or
  // its workspace was made but its session failed, so what happened stays on screen.
  const firstRun = !terminalId && !onMachines && !onFactory && !onSettings && state.synced && (workspaces.length === 0 || launch.create.isPending || (launch.made && launch.create.isError));
  const board = !terminalId && !onMachines && !onFactory && !onSettings && !firstRun && !sessionsPage;
  // The strip leads to what needs you on every page but the board's lanes, where the Needs you section is that queue.
  const lanesShown = board && lens === "lanes";

  return (
    // Only the daemon's own settings: a change built from the remembered fleet could overwrite a newer one.
    <FactoryContext.Provider value={sent.synced ? (sent.settings.project_factory ?? {}) : undefined}>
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
                  // Docked, it is a column in the flow beside the page. Floating, it lies over the page, raised so it stays over the terminal even while a stale fleet dims it.
                  <div {...frozen} className={`${list.docked ? "" : "absolute inset-y-0 left-0 z-30"} flex shrink-0`}>
                    <SessionList machines={machines} selected={terminalId} docked={list.docked} focus={list.asked} onDock={list.dock} onPick={list.pick} />
                  </div>
                )}
                <main className="flex min-w-0 flex-1 flex-col">
                  {/* In the flow, so what is below gives up the room it takes; none while all are empty, and at most half the screen. The alerts chip sits beside the strip; on the first-run page the waiting list sits there, and the Fleet alerts group takes a row of its own. */}
                  <div className="flex max-h-[50dvh] shrink-0 flex-wrap content-start gap-2 overflow-y-auto p-2 empty:hidden">
                    {!lanesShown && next && <NextUp next={next.next} others={next.others} open={standing} />}
                    {!next && noneNext > 0 && (
                      <p role="status" className="flex-none self-start rounded-lg border border-neutral-700 bg-neutral-900 px-3 py-2 text-sm text-neutral-300 shadow-lg shadow-black/50">
                        {located && needsYouIn(located.glyph, located.workspace.factory) ? "Nothing else needs you" : "Nothing needs you"}
                      </p>
                    )}
                    {firstRun && <WaitingList />}
                    {firstRun && fleetAlerts.present && (
                      // A row of its own, so its one-line alerts have the width their text takes.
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
                            located={id === terminalId ? located : locate(machines, id)}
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
                    {/* In a fixed order, so a pane's element never moves when it is used. */}
                    {[...attached].sort().map((id) => {
                      const side = pair && (id === pair.left ? "left" : id === pair.right ? "right" : undefined);
                      const place = side === "left" ? "inset-y-0 left-0 right-0 md:right-1/2" : side === "right" ? "inset-y-0 right-0 left-0 md:left-1/2 md:border-l md:border-neutral-800" : "inset-0";
                      const seen = id === terminalId ? "" : side ? "invisible md:visible" : "invisible";
                      const where = locate(machines, id);
                      return (
                        <div key={id} data-testid={`pane-${id}`} onPointerDownCapture={side && focusPane(id)} onFocusCapture={side && focusPane(id)} className={`absolute ${place} ${seen}`}>
                          <TerminalPane
                            id={id}
                            running={terminalRunning(state, id)}
                            active={id === terminalId}
                            name={where?.name}
                            glyph={where?.glyph}
                            finding={id === terminalId ? finding : 0}
                            onFindClose={() => setFinding(0)}
                            here={!!where && where.machine.id === here}
                            workspace={where?.session ? where.workspace.id : undefined}
                            changesOf={where?.workspace.id}
                            onFile={where && ((file) => openChanges(where.workspace.id, file))}
                          />
                        </div>
                      );
                    })}
                    {/* Hidden while empty, so it never lies over a terminal. */}
                    <div {...frozen} className="absolute inset-0 empty:hidden">
                      {/* On a phone, the Sessions page takes the place of whichever page the address names. */}
                      {sessionsPage && <SessionList machines={machines} selected={terminalId} docked={false} page focus={false} onPick={() => setPageAt(undefined)} />}
                      {firstRun && !sessionsPage && <Launchpad projects={state.settings.projects} workspaces={workspaces} launch={launch} onCreated={started} onMenu={openSessionsPage} />}
                      {!terminalId && !sessionsPage && onFactory && state.synced && <FactoryView statuses={state.factory} settings={state.settings} machines={machines} onChanges={openChanges} records={state.records} synced={sent.synced} />}
                      {!terminalId && !sessionsPage && onSettings && state.synced && <SettingsPage notify={notify} machines={machines} here={here} state={state} />}
                      {!terminalId && !sessionsPage && onMachines && <MachinesPage machines={machines} history={samples} here={here} connected={connected} onCreate={(machine) => openCreate("", machine)} />}
                      {/* The lanes, the shipping grouping and the timeline are one element, so their shared head is never remounted. */}
                      {board && state.synced && (
                        <Board
                          machines={machines}
                          projects={state.settings.projects}
                          factory={state.factory}
                          onJump={openJump}
                          onCreated={started}
                          onChanges={openChanges}
                          traced={traced}
                          stale={stale}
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
                onCreated={setLanding}
              />
              <KeySheet open={keysOpen} onOpenChange={setKeysOpen} />
              <Announcer spoken={spoken} />
              {/* One place on screen for news: the link, the catch-up, then the cards. */}
              <div className="pointer-events-none fixed inset-x-2 top-14 z-40 flex flex-col gap-2 md:inset-x-auto md:right-4 md:w-[24rem]">
                <LinkBanner link={link} remembered={remembering ? memory.at : undefined} />
                {notify.notify.away && <Away records={sent.records} synced={sent.synced} machines={machines} traced={traced} onOpen={show} onShown={setCaughtUp} />}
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
    </FactoryContext.Provider>
  );
}

/**
 * Whether the screen is narrow, following it as it changes. A browser with no `matchMedia` counts
 * as wide.
 */
function useNarrow(): boolean {
  return !useMediaQuery(MD, true);
}

const rootRoute = createRootRoute({ component: Layout });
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

