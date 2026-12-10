import { useMutation, useMutationState, useQuery, useQueryClient, type MutationState } from "@tanstack/react-query";
import { Link, useNavigate, useRouterState } from "@tanstack/react-router";
import { ARCHIVE_ICON, startsIn, TerminalMenu, useCardCommands, useTerminalActions, WorkspaceMenu } from "./TerminalMenu";
import { Children, memo, useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { cards, emptyLane, glance, hostRuns, laneOf, laneOrder, laneSize, lanes, openPrs, type Card, type Lane, type OpenPr } from "./lanes";
import { HostRunCard, RelayCard, RunCard } from "./HostRunCard";
import { buttonShape, viewLook } from "./Modal";
import { StepChips } from "./NextSteps";
import { nextSteps } from "./next";
import { needing } from "./needing";
import { shipLanes, useStaged, type ShipLane } from "./staged";
import { archiveKey, useArchive } from "./Archive";
import { ended } from "./ends";
import { ShipLine } from "./Shipping";
import { shippingQuery } from "./shippingRead";
import { branchOf, factoryLetsGo, locate, newestHostSessions, rows as rowsOf, type EndedSession, type FactoryRun, type MachineView } from "./fleet";
import { MD, useMediaQuery } from "./media";
import type { FactoryStatus, HostSession, MachineHeld, ManualWorkspace, Project, SharedSettings } from "./api";
import { FactoryMark, OpenPrLink, RunPr } from "./FactoryMark";
import { BoardPeek, BoardPeeking, PEEKS, peekOnClick, usePeeking } from "./BoardPeek";
import { Composer, useCreateWorkspace } from "./Composer";
import { couldNot, needsYou, plural, sessionGlyph, sessionLabel, words, type Glyph } from "./labels";
import { useNow } from "./StepsPanel";
import { inState } from "./trail";
import { glyphFill, glyphText, StateGlyph, StateLabel } from "./StateGlyph";
import { Named, Now } from "./Now";
import { reply } from "./reply";
import { Said } from "./Said";
import { BOARD_BUSY_EVERY, gone } from "./poll";
import { changesQuery } from "./changesRead";
import { useCardChanges, useCardPr, useOnScreen } from "./cardChanges";
import { LayoutSwitch, loadLayout, saveLayout, WorkspaceLine, type Layout } from "./BoardList";
import { Timeline } from "./Timeline";
import { ProjectFace } from "./ProjectFace";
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

const ROWS_SHOWN = 4;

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
  useRereadCards(all, leaving);
  const here = useTerminalActions()?.here;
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
  const navigate = useNavigate();
  const openTerminal = useCallback(
    (terminalId: string) => void navigate({ to: "/terminals/$terminalId", params: { terminalId } }),
    [navigate],
  );
  const knownHere = here !== undefined;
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
                          <Shown key={`${card.workspace.id}:${lane}`} card={card} showMachine={several} onChanges={onChanges} arrived={staged.arrived[card.workspace.id] === lane} leaving={leaving.has(card.workspace.id)} hereId={here} knownHere={knownHere} onNavigate={openTerminal} />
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
                        ...cards.map((card) => <Shown key={card.workspace.id} card={card} showMachine={several} onChanges={onChanges} leaving={leaving.has(card.workspace.id)} hereId={here} knownHere={knownHere} onNavigate={openTerminal} />),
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
  const mark: FactoryRun = { run: pr.run, issue: pr.issue, url: pr.url, step: "pr-open", ...(pr.pr && { prUrl: pr.pr.url }) };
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

interface WorkspaceCardProps {
  card: Card;
  showMachine: boolean;
  arrived?: boolean;
  leaving?: boolean;
  hereId?: string;
  knownHere?: boolean;
  onNavigate?: (terminalId: string) => void;
}

function sameRows(a: Card["rows"], b: Card["rows"]): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    const x = a[i];
    const y = b[i];
    if (
      x.terminal !== y.terminal ||
      x.session !== y.session ||
      x.name !== y.name ||
      x.title !== y.title ||
      x.label !== y.label ||
      x.fullLabel !== y.fullLabel ||
      x.glyph !== y.glyph ||
      x.since !== y.since ||
      x.said !== y.said ||
      x.now?.kind !== y.now?.kind ||
      x.now?.text !== y.now?.text ||
      x.now?.tool !== y.now?.tool
    ) {
      return false;
    }
  }
  return true;
}

function sameFactory(a: FactoryRun | undefined, b: FactoryRun | undefined): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.run === b.run &&
    a.issue === b.issue &&
    a.url === b.url &&
    a.held === b.held &&
    a.reason === b.reason &&
    a.step === b.step &&
    a.gateTries === b.gateTries &&
    a.gating === b.gating &&
    a.prUrl === b.prUrl &&
    a.gate === b.gate
  );
}

function sameCardProps(prev: WorkspaceCardProps, next: WorkspaceCardProps): boolean {
  if (
    prev.showMachine !== next.showMachine ||
    prev.arrived !== next.arrived ||
    prev.leaving !== next.leaving ||
    prev.hereId !== next.hereId ||
    prev.knownHere !== next.knownHere
  ) {
    return false;
  }
  const a = prev.card;
  const b = next.card;
  if (a === b) return true;
  return (
    a.machine.id === b.machine.id &&
    a.machine.name === b.machine.name &&
    a.machine.status === b.machine.status &&
    a.workspace.id === b.workspace.id &&
    a.workspace.name === b.workspace.name &&
    a.workspace.branch === b.workspace.branch &&
    a.workspace.base === b.workspace.base &&
    a.workspace.project === b.workspace.project &&
    a.workspace.statusUnknown === b.workspace.statusUnknown &&
    a.workspace.ended?.model === b.workspace.ended?.model &&
    a.workspace.ended?.state === b.workspace.ended?.state &&
    a.workspace.ended?.since === b.workspace.ended?.since &&
    sameFactory(a.workspace.factory, b.workspace.factory) &&
    sameRows(a.rows, b.rows)
  );
}

function CardPrBadge({ card, leaving, known }: { card: Card; leaving: boolean; known: boolean }) {
  const pr = useCardPr(card, true, leaving, known, true);
  return <OpenPrLink pr={pr} />;
}

function CardIdleSteps({ card, row, leaving, statesKey }: { card: Card; row: Card["rows"][number]; leaving: boolean; statesKey: string }) {
  const { data: changes } = useCardChanges(card, true, leaving, true);
  const { data: shipping } = useQuery({ ...shippingQuery(card.workspace.id), enabled: false });
  const steps = changes ? nextSteps(changes, shipping) : [];
  if (steps.length === 0) return null;
  return (
    <div className="pt-1 pb-1.5 pl-9">
      <StepChips key={statesKey} steps={steps} name={row.name} send={(prompt) => reply(row.terminal, prompt)} look="card" />
    </div>
  );
}

function useRereadCards(cards: Card[], leaving: Set<string>) {
  const client = useQueryClient();
  const seen = useRef(new Map<string, string>());
  useEffect(() => {
    const next = new Map<string, string>();
    for (const card of cards) {
      const id = card.workspace.id;
      const states = card.rows.map((r) => `${r.terminal}:${r.glyph}`).join(" ");
      next.set(id, states);
      const prev = seen.current.get(id);
      if (prev !== undefined && prev !== states && !leaving.has(id)) {
        const shipKey = shippingQuery(id).queryKey;
        if (!gone(client.getQueryState(shipKey)?.error)) void client.invalidateQueries({ queryKey: shipKey, exact: true });
        const changeKey = changesQuery(id).queryKey;
        if (!gone(client.getQueryState(changeKey)?.error)) void client.invalidateQueries({ queryKey: changeKey, exact: true });
      }
    }
    seen.current = next;
  });
}

const WorkspaceCard = memo(function WorkspaceCard({ card, showMachine, arrived = false, leaving = false, hereId, knownHere = false, onNavigate }: WorkspaceCardProps) {
  const [ref, onScreen] = useOnScreen<HTMLElement>();
  const { workspace, machine, rows, lead } = card;
  const id = `ws-card-${workspace.id}`;
  const shown = rows.slice(0, ROWS_SHOWN);
  const commands = useCardCommands();
  const here = hereId === machine.id;
  const starts = !!commands && startsIn(machine, hereId) && !leaving;
  const idle = here && !leaving ? rows.find((r) => r.session && r.glyph === "ready") : undefined;
  const peeking = usePeeking();
  const run = workspace.factory;
  const showPr = onScreen && !leaving && workspace.factory?.prUrl === undefined;
  const clickTerminal = (terminal: string) =>
    peeking
      ? peekOnClick(peeking, terminal)
      : onNavigate
        ? (event: React.MouseEvent) => {
            if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
            event.preventDefault();
            onNavigate(terminal);
          }
        : undefined;
  const opener = (text: string) =>
    lead ? (
      <a href={`/terminals/${encodeURIComponent(lead.terminal)}`} {...PEEKS} onClick={clickTerminal(lead.terminal)} className="hover:underline hover:decoration-neutral-600 hover:underline-offset-4">
        {text}
      </a>
    ) : (
      text
    );
  const archive = commands && (
    <button
      type="button"
      aria-label={`Archive ${workspace.name}`}
      title={words.archive}
      onClick={() => commands.archive(workspace.id)}
      className="-my-1 grid size-6 shrink-0 place-items-center self-center rounded text-neutral-500 hover:bg-neutral-800 hover:text-neutral-100 pointer-fine:opacity-0 pointer-fine:group-focus-within/card:opacity-100 pointer-fine:group-hover/card:opacity-100"
    >
      <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
        <path d={ARCHIVE_ICON} />
      </svg>
    </button>
  );
  return (
    <WorkspaceMenu workspace={workspace} machine={machine} leaving={leaving}>
    <article
      ref={ref}
      {...(run ? { "aria-label": workspace.name } : { "aria-labelledby": id })}
      data-arrived={arrived || undefined}
      className={`group/card relative flex flex-col overflow-hidden rounded-xl border border-neutral-800 bg-neutral-900/60 transition-colors [content-visibility:auto] [contain-intrinsic-size:auto_132px] hover:border-neutral-700 ${arrived ? "motion-safe:animate-arrive" : ""}`}
    >
      <span aria-hidden="true" className={`absolute inset-y-0 left-0 w-1 ${lead ? glyphFill[lead.glyph] : "bg-neutral-800"}`} />
      {run ? (
        <header className="flex flex-col gap-1 px-4 pt-3 pb-2">
          <div className="flex items-center gap-2">
            <ProjectFace project={workspace.project} />
            <h3 id={id} className="min-w-0 flex-1 truncate text-[15px] font-semibold text-neutral-100">
              {opener(workspace.project)}
            </h3>
            {archive}
          </div>
          <p className="flex min-w-0 items-center gap-2 text-xs text-neutral-500">
            <FactoryMark run={run} compact />
            <RunPr run={run} />
            {showPr && <CardPrBadge card={card} leaving={leaving} known={!commands || knownHere} />}
            <span className="truncate" title={`Runs on ${machine.id}`}>
              {machine.name}
            </span>
          </p>
        </header>
      ) : (
        <header className="flex flex-col gap-0.5 px-4 pt-3 pb-2">
          <div className="flex items-baseline gap-2">
            <h3 id={id} className="min-w-0 flex-1 truncate text-[15px] font-semibold text-neutral-100">
              {opener(workspace.name)}
            </h3>
            {showPr && <CardPrBadge card={card} leaving={leaving} known={!commands || knownHere} />}
            {showMachine && (
              <span className="shrink-0 text-xs text-neutral-500" title={`Runs on ${machine.id}`}>
                {machine.name}
              </span>
            )}
            {archive}
          </div>
          <p className="flex min-w-0 items-center gap-1.5 font-mono text-xs text-neutral-500">
            <ProjectFace project={workspace.project} />
            <span className="truncate">
              {workspace.project} · {branchOf(workspace)}
            </span>
          </p>
        </header>
      )}
      <ul className="flex flex-col px-2 pb-2">
        {shown.map((row) => (
          <li key={row.terminal}>
            <TerminalMenu id={row.terminal}>
              <a
                href={`/terminals/${encodeURIComponent(row.terminal)}`}
                title={row.title ? `${row.name}: ${row.title}` : undefined}
                {...PEEKS}
                onClick={clickTerminal(row.terminal)}
                aria-current={peeking?.peeked === row.terminal ? "true" : undefined}
                className={`flex items-start gap-2.5 rounded-md px-2 py-1 text-sm hover:bg-neutral-800/80 ${peeking?.peeked === row.terminal ? "bg-neutral-800 shadow-[inset_2px_0_0] shadow-sky-400" : ""} ${row.glyph === "done" || row.glyph === "away" ? "text-neutral-500" : "text-neutral-200"}`}
              >
                <span className="flex h-5 shrink-0 items-center">
                  <StateGlyph glyph={row.glyph} />
                </span>
                <span className="min-w-0 flex-1">
                  <span className="flex items-baseline gap-2 leading-5">
                    <Named name={row.name} title={row.title} />
                    <StateLabel of={row} className={`shrink-0 text-xs ${glyphText[row.glyph]}`} />
                    {row.since !== undefined && <InState since={row.since} glyph={row.glyph} />}
                  </span>
                  {row.now && <Now step={row.now} />}
                </span>
              </a>
            </TerminalMenu>
            {row.said && <Said said={row.said} name={row.name} terminal={row.terminal} canReply={row.glyph === "ready"} />}
            {onScreen && row === idle && <CardIdleSteps card={card} row={row} leaving={leaving} statesKey={rows.map((r) => r.glyph).join(" ")} />}
          </li>
        ))}
        {rows.length > shown.length && <li className="px-2 py-1 text-xs text-neutral-500">+{rows.length - shown.length} more</li>}
        {rows.length === 0 && workspace.ended && <EndedRow ended={workspace.ended} />}
        {rows.length === 0 && (!workspace.ended || starts) && (
          <li className="flex flex-wrap items-baseline gap-x-3 px-2 py-1 text-xs text-neutral-500">
            {!workspace.ended && "No terminals"}
            {starts && (
              <>
                <button type="button" aria-label={`New session in ${workspace.name}`} onClick={() => commands.onNewSession(workspace.id, workspace.name)} className="text-sky-400 hover:text-sky-300">
                  New session
                </button>
                <button type="button" aria-label={`New shell in ${workspace.name}`} onClick={() => commands.shell(workspace.id)} className="text-sky-400 hover:text-sky-300">
                  New shell
                </button>
              </>
            )}
          </li>
        )}
      </ul>
      {commands && here && !leaving ? (
        onScreen ? (
          <ShipLine
            workspace={workspace.id}
            name={workspace.name}
            enabled
            onArchive={() => commands.archive(workspace.id)}
            className="mt-auto border-t border-neutral-800/70 bg-neutral-950/40 px-4 py-2"
          />
        ) : null
      ) : (
        leaving && <p className="mt-auto border-t border-neutral-800 bg-neutral-950/40 px-4 py-2.5 text-xs text-neutral-500">Archiving…</p>
      )}
    </article>
    </WorkspaceMenu>
  );
}, sameCardProps);

function EndedRow({ ended }: { ended: EndedSession }) {
  const glyph = sessionGlyph[ended.state];
  const label = sessionLabel[ended.state];
  return (
    <li aria-label={`${ended.model} ${label}`} className="flex items-baseline gap-2.5 px-2 py-1 text-sm text-neutral-500">
      <span className="flex h-5 shrink-0 items-center self-start">
        <StateGlyph glyph={glyph} still />
      </span>
      <span className="min-w-0 flex-1 truncate">{ended.model}</span>
      <span className={`shrink-0 text-xs ${glyphText[glyph]}`}>{label}</span>
      {ended.since !== undefined && <InState since={ended.since} glyph={glyph} />}
    </li>
  );
}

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

export function MachinesIcon() {
  return (
    <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
      <rect x="2" y="3" width="12" height="4" rx="1" />
      <rect x="2" y="9" width="12" height="4" rx="1" />
      <path d="M4.5 5h.01M4.5 11h.01" />
    </svg>
  );
}

export function BoardIcon() {
  return (
    <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <rect x="2" y="2.5" width="5" height="11" rx="1" />
      <rect x="9" y="2.5" width="5" height="6.5" rx="1" />
    </svg>
  );
}

export function TimelineIcon() {
  return (
    <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
      <path d="M2 4h6M5 8h8M3 12h4" />
    </svg>
  );
}

const LONG_WAIT = 30 * 60_000;
const sinceFormat = new Intl.DateTimeFormat(undefined, {
  year: "numeric",
  month: "numeric",
  day: "numeric",
  hour: "numeric",
  minute: "2-digit",
  second: "2-digit",
});
const sinceText = new Map<number, string>();

function formatSince(since: number): string {
  let text = sinceText.get(since);
  if (text === undefined) {
    if (sinceText.size >= 2000) sinceText.clear();
    text = `Since ${sinceFormat.format(since)}`;
    sinceText.set(since, text);
  }
  return text;
}

function InState({ since, glyph }: { since: number; glyph: Glyph }) {
  const now = useNow(30_000);
  const long = needsYou.includes(glyph) && now - since >= LONG_WAIT;
  return (
    <span
      data-in-state
      data-long={long || undefined}
      title={formatSince(since)}
      className={`shrink-0 font-mono text-[11px] tabular-nums ${long ? `font-medium ${glyphText[glyph]}` : "text-neutral-500"}`}
    >
      {inState(since, now)}
    </span>
  );
}
