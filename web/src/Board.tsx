import { useMutation, useMutationState, type MutationState } from "@tanstack/react-query";
import { Link, useNavigate, useRouterState } from "@tanstack/react-router";
import { useTerminalActions } from "./TerminalMenu";
import { Children, useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { cards, emptyLane, glance, hostRuns, laneOf, laneOrder, laneSize, lanes, openPrs, type Lane, type OpenPr } from "./lanes";
import { PR_OPEN } from "./factory";
import { HostRunCard, RelayCard, RunCard } from "./HostRunCard";
import { buttonShape, viewLook } from "./Modal";
import { needing } from "./needing";
import { shipLanes, useStaged, type ShipLane } from "./staged";
import { archiveKey, useArchive } from "./Archive";
import { ended } from "./ends";
import { shippingQuery } from "./shippingRead";
import { factoryLetsGo, locate, newestHostSessions, rows as rowsOf, type FactoryRun, type MachineView } from "./fleet";
import { MD, useMediaQuery } from "./media";
import type { FactoryStatus, HostSession, MachineHeld, ManualWorkspace, Project, SharedSettings } from "./api";
import { BoardPeek, BoardPeeking } from "./BoardPeek";
import { Composer, useCreateWorkspace } from "./Composer";
import { couldNot, plural, sessionGlyph, type Glyph } from "./labels";
import { StateGlyph } from "./StateGlyph";
import { BOARD_BUSY_EVERY, useRereadOnStateChange } from "./poll";
import { changesQuery } from "./changesRead";
import { cardStates } from "./cardChanges";
import { useOpenTerminal } from "./TerminalLink";
import { LayoutSwitch, loadLayout, saveLayout, WorkspaceLine, type Layout } from "./BoardList";
import { WorkspaceCard } from "./WorkspaceCard";
import { Timeline } from "./Timeline";
import { FleetAlerts, SectionHead, useFleetAlerts } from "./attention/AttentionList";
import { WaitingList } from "./placement/WaitingList";

export type Lens = "lanes" | "shipping" | "timeline";

const lenses = [
  { lens: "lanes", name: "Lanes", to: "/" },
  { lens: "shipping", name: "Shipping", to: "/shipping" },
  { lens: "timeline", name: "Timeline", to: "/timeline" },
] as const;

export function lensOf(path: string): Lens | undefined {
  return lenses.find((l) => l.to === path)?.lens;
}

export { BOARD_BUSY_EVERY };

const laneTitle: Record<Lane, string> = { needs: "Needs you", triage: "Triage", building: "Building", gate: "Gate", review: "Waiting for merge", working: "Working", quiet: "Quiet" };
const laneHint: Record<Lane, string> = {
  needs: "Asked you something, stuck or failed",
  triage: "The factory claimed the issue and is setting up its workspace",
  building: "An agent builds the issue, or fixes what the gate or a review sent back",
  gate: "The draft pull request is being gated, or waits on its required checks",
  review: "The factory's work is done. Merging or closing the pull request ends the run",
  working: "An agent is working or starting",
  quiet: "Nothing is happening",
};
const laneTone: Record<Lane, string> = {
  needs: "text-amber-300",
  triage: "text-neutral-300",
  building: "text-sky-300",
  gate: "text-violet-300",
  review: "text-emerald-300",
  working: "text-sky-300",
  quiet: "text-neutral-400",
};
const laneGlyph: Record<Lane, Glyph> = { needs: "waiting", triage: "starting", building: "working", gate: "working", review: "ready", working: "working", quiet: "ready" };

interface Relay {
  session: HostSession;
  workspace: ManualWorkspace;
  lane: Lane;
  unreachable: boolean;
}

function relaysOf(sessions: HostSession[] | undefined, workspaces: ManualWorkspace[] | undefined, machines: MachineView[], only: MachineView | undefined): Relay[] {
  return newestHostSessions(sessions).flatMap((session) => {
    const workspace = workspaces?.find((w) => w.workspace === session.workspace);
    if (session.task.kind !== "manual" || !workspace || (only && session.owner !== only.id)) return [];
    const unreachable = session.state === "unreachable" || machines.find((m) => m.id === session.owner)?.status === "offline";
    const glyph = sessionGlyph[unreachable ? "unreachable" : session.state];
    const ending = workspace.removed === true || workspace.removal_asked === true;
    const lane: Lane = ending ? "quiet" : laneOf(glyph, undefined);
    return [{ session, workspace, unreachable, lane }];
  });
}

export function Board({
  machines: fleetWide,
  projects,
  factory,
  onJump,
  onChanges,
  onSteps,
  onCreated,
  stale = false,
  hostSessions,
  hostWorkspaces,
  settings,
  held,
}: {
  machines: MachineView[];
  projects: Project[];
  factory?: Record<string, FactoryStatus>;
  onJump: () => void;
  onCreated: (session: string, warning: string | null) => void;
  onChanges: (workspace: string) => void;
  onSteps: (terminal: string) => void;
  stale?: boolean;
  hostSessions?: HostSession[];
  hostWorkspaces?: ManualWorkspace[];
  settings?: SharedSettings;
  held?: MachineHeld;
}) {
  const lens = useRouterState({ select: (s) => lensOf(s.location.pathname) ?? "lanes" });
  const search = useRouterState({ select: (s) => s.location.search }) as { machine?: unknown };
  const only = search.machine === undefined ? undefined : fleetWide.find((m) => m.id === String(search.machine));
  const machines = only ? [only] : fleetWide;
  const workspaces = machines.flatMap((m) => m.workspaces);
  const sessions = workspaces.reduce((n, w) => n + w.sessions.length, 0);
  const shells = workspaces.reduce((n, w) => n + w.shells.length, 0);
  const offline = machines.filter((m) => m.status === "offline").length;
  const counts = [plural(sessions, "session"), plural(shells, "shell"), plural(workspaces.length, "workspace"), plural(machines.length, "machine"), ...(offline ? [`${offline} offline`] : [])].join(" · ");
  const launch = useCreateWorkspace();
  const all = cards(machines);
  const onBoard = only ? cards(fleetWide) : all;
  const prs = openPrs(factory, onBoard, projects).filter((pr) => !only || pr.machine === only.id);
  const hosts = hostRuns(factory, onBoard, projects).filter((run) => !only || run.machine === only.id);
  const board = lanes(machines, all, prs, hosts);
  const relays = relaysOf(hostSessions, hostWorkspaces, fleetWide, only);
  const waiting = needing(machines, board).length + relays.filter((r) => r.lane === "needs").length;
  const alerts = useFleetAlerts();
  const withAlerts = alerts.present && !board.some((l) => l.lane === "needs") ? [emptyLane("needs" as const), ...board] : board;
  const over = workspaces.flatMap(ended);
  const sweep = useSweep();
  const archiving = new Set(useMutationState({ filters: { mutationKey: archiveKey, status: "pending" }, select: (m) => String(m.options.mutationKey?.[1]) }));
  const empty = workspaces.filter((w) => rowsOf(w).length === 0 && factoryLetsGo(w) && !archiving.has(w.id)).map((w) => w.id);
  const withQuiet = (over.length > 0 || empty.length > 0) && !withAlerts.some((l) => l.lane === "quiet") ? [...withAlerts, emptyLane("quiet" as const)] : withAlerts;
  const shown = laneOrder.flatMap((lane) => {
    const found = withQuiet.find((l) => l.lane === lane);
    return found ? [found] : relays.some((r) => r.lane === lane) ? [emptyLane(lane)] : [];
  });
  const [layout, setLayout] = useState(loadLayout);
  const relayout = (next: Layout) => {
    setLayout(next);
    saveLayout(next);
  };
  const Shown = layout === "list" ? WorkspaceLine : WorkspaceCard;
  const leaving = new Set(
    useMutationState({
      filters: { mutationKey: archiveKey, predicate: (m) => m.state.status === "pending" || (m.state.status === "success" && m.state.data === null) },
      select: (m) => String(m.options.mutationKey?.[1]),
    }),
  );
  useRereadOnStateChange(new Map(all.filter((card) => !leaving.has(card.workspace.id)).map((card) => [card.workspace.id, cardStates(card)])), cardQueries);
  const terminals = useTerminalActions();
  const here = terminals?.here;
  const staged = useStaged(
    all,
    here,
    lens === "shipping",
    leaving,
  );

  const several = fleetWide.length > 1;
  const [peeked, setPeeked] = useState<string>();
  const closePeek = useCallback(() => setPeeked(undefined), []);
  const peek = useCallback((terminal: string) => setPeeked((now) => (now === terminal ? undefined : terminal)), []);
  const wide = useMediaQuery(MD, true);
  const covered = !wide && peeked !== undefined && locate(fleetWide, peeked) !== undefined;
  const peekingValue = useMemo(() => ({ peeked, peek }), [peeked, peek]);
  const openTerminal = useOpenTerminal();
  const knownHere = !terminals || here !== undefined;
  const latestChanges = useRef(onChanges);
  useEffect(() => {
    latestChanges.current = onChanges;
  });
  const showChanges = useCallback((workspace: string) => latestChanges.current(workspace), []);
  return (
    <BoardPeeking.Provider value={peekingValue}>
    <div className="absolute inset-0 flex flex-col">
      <div className={`min-h-0 flex-1 overflow-y-auto ${peeked && locate(fleetWide, peeked) ? "md:mr-peek" : ""}`} inert={covered || undefined}>
        <div className="mx-auto flex max-w-7xl flex-col gap-7 px-4 pt-4 pb-16 md:px-6 md:pt-6">
          <div className="flex flex-col gap-2">
            <p className={`flex items-center gap-2 px-1 pb-1 text-sm font-medium md:hidden ${waiting ? "text-amber-300" : "text-neutral-400"}`}>
              <StateGlyph glyph={waiting ? "waiting" : "ready"} still />
              {glance(board, waiting, relays)}
            </p>
            <Composer mode="bar" id="board-task" projects={projects} workspaces={fleetWide.flatMap((m) => m.workspaces)} settings={settings} held={held} launch={launch} onCreated={(session, warning) => onCreated(session, warning)} onJump={onJump} doneLabel="Clear" />
            <WaitingList />
            <div className="flex items-center gap-3 px-1">
              <p className="hidden min-w-0 flex-1 text-xs text-neutral-500 md:block">{counts}</p>
              {only && <MachineChip machine={only} lens={lens} />}
              <LensLinks lens={lens} />
            </div>
          </div>
          {lens === "timeline" ? (
            <Timeline machines={machines} onSteps={onSteps} />
          ) : (
            <>
              <GroupBar shipping={lens === "shipping"} staged={staged} layout={layout} onLayout={relayout} />
              {lens === "shipping"
                ? staged.lanes.map(({ lane, cards }) => {
                    const { name, hint, tone } = shipLanes.find((l) => l.lane === lane)!;
                    return (
                      <LaneSection key={lane} title={name} hint={hint} tone={tone} icon={<StageMark lane={lane} />} count={cards.length} list={layout === "list"}>
                        {cards.map((card) => (
                          <Shown key={`${card.workspace.id}:${lane}`} card={card} showMachine={several} onChanges={showChanges} arrived={staged.arrived[card.workspace.id] === lane} leaving={leaving.has(card.workspace.id)} hereId={here} knownHere={knownHere} onNavigate={openTerminal} />
                        ))}
                      </LaneSection>
                    );
                  })
                : shown.map(({ lane, cards, runs, hosts }) => (
                    <LaneSection
                      key={lane}
                      title={laneTitle[lane]}
                      hint={laneHint[lane]}
                      tone={laneTone[lane]}
                      icon={<StateGlyph glyph={laneGlyph[lane]} still />}
                      count={lane === "needs" ? waiting : laneSize({ cards, runs, hosts }) + relays.filter((r) => r.lane === lane).length}
                      list={layout === "list"}
                      after={lane === "needs" ? <FleetAlerts {...alerts} /> : undefined}
                      actions={lane === "quiet" ? <Tidy over={over} empty={empty} stale={stale} sweep={sweep} /> : undefined}
                    >
                      {[
                        ...cards.map((card) => <Shown key={card.workspace.id} card={card} showMachine={several} onChanges={showChanges} leaving={leaving.has(card.workspace.id)} hereId={here} knownHere={knownHere} onNavigate={openTerminal} />),
                        ...runs.map((pr) => <PrRun key={pr.run} pr={pr} machine={several ? fleetWide.find((m) => m.id === pr.machine)?.name : undefined} list={layout === "list"} />),
                        ...hosts.map((run) => <HostRunCard key={run.run} run={run} machine={several ? fleetWide.find((m) => m.id === run.machine)?.name : undefined} list={layout === "list"} />),
                        ...relays
                          .filter((r) => r.lane === lane)
                          .map((r) => (
                            <RelayCard
                              key={r.session.session}
                              session={r.session}
                              workspace={r.workspace}
                              project={projects.find((p) => p.id === r.workspace.project)?.name ?? r.workspace.project}
                              unreachable={r.unreachable}
                              machine={several ? fleetWide.find((m) => m.id === r.session.owner)?.name : undefined}
                              list={layout === "list"}
                            />
                          )),
                      ]}
                    </LaneSection>
                  ))}
            </>
          )}
        </div>
      </div>
      {peeked && <BoardPeek terminal={peeked} machines={fleetWide} onClose={closePeek} />}
    </div>
    </BoardPeeking.Provider>
  );
}

function PrRun({ pr, machine, list }: { pr: OpenPr; machine?: string; list: boolean }) {
  const mark: FactoryRun = { run: pr.run, issue: pr.issue, url: pr.url, step: PR_OPEN, ...(pr.pr && { prUrl: pr.pr.url }) };
  return (
    <RunCard mark={mark} title={pr.title} project={pr.project} minutes={pr.minutes} machine={machine} list={list} accent="bg-emerald-500/70">
      {pr.pr && (
        <a
          href={pr.pr.url}
          target="_blank"
          rel="noreferrer"
          title={`Open PR #${pr.pr.number} on GitHub to review and merge it`}
          className={`${buttonShape} mt-1 self-start border-emerald-500/40 font-medium text-emerald-200 hover:bg-emerald-500/10`}
        >
          Merge on GitHub
        </a>
      )}
    </RunCard>
  );
}

function GroupBar({ shipping, staged, layout, onLayout }: { shipping: boolean; staged: ReturnType<typeof useStaged>; layout: Layout; onLayout: (layout: Layout) => void }) {
  const { sum, reading } = staged;
  return (
    <div className="-mb-3 flex flex-wrap items-center gap-x-3 gap-y-1.5 px-1">
      {shipping && (
        <p className="min-w-0 text-xs text-neutral-400">
          {sum.workspaces === 0 ? (
            reading > 0 ? (
              "Reading where each workspace's work stands…"
            ) : (
              "No workspace has changed anything yet."
            )
          ) : (
            <>
              {shipLanes.slice(0, 4).map(({ lane, name, tone }, i) => {
                const count = staged.lanes.find((l) => l.lane === lane)?.cards.length ?? 0;
                return (
                  <span key={lane} className="whitespace-nowrap">
                    {i > 0 && <span className="px-1 text-neutral-600">›</span>}
                    <span className={`font-semibold tabular-nums ${count ? tone : "text-neutral-600"}`}>{count}</span> {name.toLowerCase()}
                  </span>
                );
              })}
              {" · "}
              <span className="font-mono">
                <span className="text-emerald-400">+{sum.added.toLocaleString()}</span> <span className={sum.removed ? "text-red-400" : "text-neutral-600"}>−{sum.removed.toLocaleString()}</span>
              </span>
              {" · "}
              {plural(sum.commits, "commit")}
              {reading > 0 && <span className="text-neutral-500"> · reading {reading} more…</span>}
            </>
          )}
        </p>
      )}
      <LayoutSwitch layout={layout} onPick={onLayout} />
    </div>
  );
}

function StageMark({ lane }: { lane: ShipLane }) {
  const outline = lane === "here" || lane === "none" || lane === "unread";
  return <span aria-hidden="true" className={`block h-2.5 w-2.5 rounded-sm border-2 border-current ${outline ? "" : "bg-current"}`} />;
}

function LaneSection({
  title,
  hint,
  tone,
  icon,
  count,
  list = false,
  after,
  actions,
  children,
}: {
  title: string;
  hint: string;
  tone: string;
  icon: React.ReactNode;
  count: number;
  list?: boolean;
  after?: React.ReactNode;
  actions?: React.ReactNode;
  children: React.ReactNode;
}) {
  const id = useId();
  const head = <SectionHead id={id} title={title} tone={tone} icon={icon} count={count} hint={hint} />;
  return (
    <section aria-labelledby={id} className="flex flex-col gap-3">
      {actions ? (
        <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <div className="min-w-0 flex-1">{head}</div>
          {actions}
        </div>
      ) : (
        head
      )}
      {Children.count(children) === 0 ? null : list ? (
        <ul className="divide-y divide-neutral-800/80 overflow-hidden rounded-xl border border-neutral-800 bg-neutral-900/60">
          {Children.map(children, (child) => (
            <li>{child}</li>
          ))}
        </ul>
      ) : (
        <div className="grid grid-cols-[repeat(auto-fill,minmax(17rem,1fr))] gap-3">{children}</div>
      )}
      {after}
    </section>
  );
}

const SWEEP = ["sweep"];

interface Swept {
  of: number;
  kept: number;
  failed: number;
  why: unknown;
}

function useSweep() {
  const one = useArchive();
  const archive = useMutation({
    mutationKey: SWEEP,
    mutationFn: async (ids: string[]): Promise<Swept> => {
      const results = await Promise.allSettled(ids.map((id) => one.start(id, false)));
      const failed = results.flatMap((r) => (r.status === "rejected" ? [r.reason as unknown] : []));
      return { of: ids.length, kept: results.filter((r) => r.status === "fulfilled" && r.value !== null).length, failed: failed.length, why: failed[0] };
    },
  });
  const last = useMutationState({ filters: { mutationKey: SWEEP }, select: (m) => m.state as MutationState<Swept, Error, string[]> }).at(-1);
  return { start: archive.mutate, pending: last?.status === "pending", count: last?.variables?.length ?? 0, said: last?.status === "success" ? last.data : undefined };
}

function Tidy({ over, empty, stale, sweep }: { over: string[]; empty: string[]; stale: boolean; sweep: ReturnType<typeof useSweep> }) {
  const terminals = useTerminalActions();
  const action = "rounded px-1.5 py-0.5 text-xs text-neutral-400 hover:bg-neutral-800 hover:text-neutral-200 disabled:opacity-50";
  const { kept = 0, failed = 0, of = 0, why = undefined } = sweep.said ?? {};
  const said = [
    kept > 0 && `${kept} kept: ${kept === 1 ? "it has" : "they have"} work archiving would lose. Archive ${kept === 1 ? "it from its card" : "them from their cards"}.`,
    failed > 0 && couldNot(`archive ${failed} of the ${of} empty workspaces`, why),
  ].filter((line) => line !== false);
  return (
    <>
      {terminals && over.length > 0 && (
        <button type="button" onClick={() => terminals.clear(over)} disabled={stale} title="Clear the terminals that ended in every workspace on the machines the board shows, with their final screens" className={action}>
          Clear {over.length} ended
        </button>
      )}
      {(empty.length > 0 || sweep.pending) && (
        <button
          type="button"
          onClick={() => sweep.start(empty)}
          disabled={stale || sweep.pending}
          title="Archive every workspace on the machines the board shows with no terminals left. Their branches stay; one with work archiving would lose is kept."
          className={action}
        >
          {sweep.pending ? `Archiving ${sweep.count}…` : `Archive ${empty.length} empty`}
        </button>
      )}
      {empty.length > 0 && said.length > 0 && (
        <p role="status" className="basis-full px-1 text-xs text-amber-400">
          {said.join(" ")}
        </p>
      )}
    </>
  );
}

const cardQueries = (workspace: string) => [shippingQuery(workspace).queryKey, changesQuery(workspace).queryKey];

function MachineChip({ machine, lens }: { machine: MachineView; lens: Lens }) {
  const navigate = useNavigate();
  const to = lenses.find((l) => l.lens === lens)!.to;
  return (
    <span className="flex shrink-0 items-center gap-1 rounded-full border border-neutral-700 bg-neutral-900 py-0.5 pr-0.5 pl-2.5 text-xs text-neutral-200" title={machine.id}>
      {machine.name}
      <button
        type="button"
        aria-label="Show every machine"
        onClick={() => void navigate({ to, search: {} })}
        className="grid size-5 place-items-center rounded-full text-neutral-400 hover:bg-neutral-800 hover:text-neutral-100"
      >
        <span aria-hidden="true">×</span>
      </button>
    </span>
  );
}

function LensLinks({ lens }: { lens: Lens }) {
  return (
    <nav aria-label="View" className="ml-auto flex shrink-0 gap-0.5 rounded-lg border border-neutral-800 bg-neutral-900 p-0.5 text-xs">
      {lenses.map((l) => (
        <Link key={l.lens} to={l.to} search={true} aria-current={lens === l.lens ? "page" : undefined} className={`flex items-center rounded-md px-2.5 py-1 font-medium transition-colors ${lens === l.lens ? viewLook.on : viewLook.off}`}>
          {l.name}
        </Link>
      ))}
    </nav>
  );
}
