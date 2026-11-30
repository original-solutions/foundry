import { useMutation, useMutationState, useQuery, type MutationState } from "@tanstack/react-query";
import { Link, useNavigate, useRouterState } from "@tanstack/react-router";
import { ARCHIVE_ICON, TerminalMenu, useTerminalActions } from "./TerminalMenu";
import { Children, useCallback, useId, useState } from "react";
import { cards, glance, lanes, openPrs, topFiles, type Card, type Lane, type OpenPr } from "./lanes";
import { viewLook } from "./Modal";
import { StepChips } from "./NextSteps";
import { nextSteps } from "./next";
import { needing } from "./needing";
import { shipLanes, useStaged, type ShipLane } from "./staged";
import { useArchive, useLeaving } from "./Archive";
import { ended } from "./ends";
import { changesQuery } from "./ChangesPanel";
import { ShipLine, shippingQuery } from "./Shipping";
import { splitPath, totals } from "./changes";
import { branchOf, factoryLetsGo, locate, rows as rowsOf, type FactoryRun, type MachineView } from "./fleet";
import { MD, useMediaQuery } from "./media";
import type { FactoryStatus, Project } from "./api";
import { FactoryMark, OpenPrLink, RunPr } from "./FactoryMark";
import { BoardPeek, BoardPeeking, PEEKS, peekOnClick, usePeeking } from "./BoardPeek";
import { Composer, useCreateWorkspace } from "./Composer";
import { couldNot, plural, words, type Glyph } from "./labels";
import { glyphFill, glyphText, StateGlyph, StateLabel } from "./StateGlyph";
import { Named, Now } from "./Now";
import { reply } from "./reply";
import { Said } from "./Said";
import { BOARD_BUSY_EVERY } from "./poll";
import { useCardChanges, useCardPr, useOnScreen } from "./cardChanges";
import { LayoutSwitch, loadLayout, saveLayout, WorkspaceLine, type Layout } from "./BoardList";
import { Timeline } from "./Timeline";
import { ProjectFace } from "./ProjectFace";
import { FleetAlerts, SectionHead, useFleetAlerts } from "./attention/AttentionList";
import { WaitingList } from "./placement/WaitingList";

/**
 * How the board is read, and where: the lanes by what each workspace needs (`/`), the same cards
 * grouped by how far their work has shipped (`/shipping`), or the timeline of every session's turns
 * (`/timeline`). The route is the only place it is kept, so a reload or a shared link lands on it.
 */
export type Lens = "lanes" | "shipping" | "timeline";

/** The board's paths, one per lens: the one place they are named. */
const lenses = [
  { lens: "lanes", name: "Lanes", to: "/" },
  { lens: "shipping", name: "Shipping", to: "/shipping" },
  { lens: "timeline", name: "Timeline", to: "/timeline" },
] as const;

/** The lens a path shows: the board's own paths (`/`, `/shipping`, `/timeline`) name one; any other path is not the board. */
export function lensOf(path: string): Lens | undefined {
  return lenses.find((l) => l.to === path)?.lens;
}

export { BOARD_BUSY_EVERY };

/** A card shows this many terminals, then says how many more. */
const ROWS_SHOWN = 4;

const laneTitle: Record<Lane, string> = { needs: "Needs you", triage: "Triage", building: "Building", gate: "Gate", review: "Ready for review", working: "Working", quiet: "Quiet" };
const laneHint: Record<Lane, string> = {
  needs: "Asked you something, stuck or failed",
  triage: "The factory claimed the issue and is setting up its workspace",
  building: "An agent builds the issue, or fixes what the gate or a review sent back",
  gate: "The draft pull request is being gated, or waits on its required checks",
  review: "Done on the factory's side: gate and checks passed, out of draft. An instructor's comment sends it back to Building",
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

/**
 * The view with nothing open: every workspace in the fleet as a card, in lanes by what it needs
 * (you; a live factory run's by its run's step, Triage, Building, Gate or Ready for review; its
 * agents, or nothing; a held-up factory run's with nothing to answer is on the Factory view
 * instead), each with its terminals' live states and what it has changed since its base. A run
 * ready for review whose build has left the board has a card of its own from its status
 * (`openPrs`, `PrRun`). The Needs-you section shows while a terminal needs you or the fleet has an
 * alert, and counts the terminals; under its cards sits the Fleet alerts group (`FleetAlerts`),
 * counted on its own. A plain click on a card's terminal or its title peeks at that terminal
 * in a panel over the board's right side (`BoardPeek`); a click with a modifier opens it. Its changes open the changes
 * sheet. A fleet with no workspaces yet opens on the first-run page instead (`Launchpad`).
 *
 * At the top, a one-line box gives Claude its next task (`Composer`), beside the way to jump; under
 * it, the creates waiting for a machine (`WaitingList`), on every lens.
 * An optional `machine` search param narrows every lens, and its counts, to that machine's
 * workspaces. A chip beside the lens links names the machine, and its remove button drops the
 * param; an id the fleet does not hold shows the whole fleet. The task box's workspace list, the
 * fleet alerts and whether cards name their machine stay fleet-wide.
 * The Quiet lane's header carries the board's one sweep, across every machine it shows: Clear N
 * ended clears every terminal that ended, and Archive N empty archives every workspace left with no
 * terminals (`Tidy`). The lane shows, with no cards if it has none, while either has something to do.
 * Three links beside the counts choose the lens (`Lens`): the lanes, the shipping grouping or the
 * timeline. The lenses share this head, kept mounted, so it never moves and a task half typed
 * survives a change of lens. In the shipping grouping the cards are grouped by how far each
 * workspace's work has gone on its way to main (`useStaged`), counted and summed; either way an idle session of this
 * machine is offered the step that takes its work further, under it on its card. Beside the
 * grouping, the cards can be drawn as a list instead, one line per workspace (`WorkspaceLine`).
 *
 * On a phone a line above the task box says what needs you, what works and what rests.
 */
export function Board({
  machines: fleetWide,
  projects,
  factory,
  onJump,
  onChanges,
  onSteps,
  onCreated,
  traced,
  stale = false,
}: {
  machines: MachineView[];
  /** The fleet's projects, which a new task is started in. */
  projects: Project[];
  /** Each project's factory status, for the runs whose pull request is open and whose build has left the board. */
  factory?: Record<string, FactoryStatus>;
  onJump: () => void;
  /** Called with the session a new task started, so the layout lands in it, and the daemon's warning about its create, if any. */
  onCreated: (session: string, warning: string | null) => void;
  onChanges: (workspace: string) => void;
  /** Opens a terminal with its steps column. */
  onSteps: (terminal: string) => void;
  /** The sessions this machine keeps steps for, which the timeline reads. */
  traced: Set<string>;
  /** Whether the fleet shown is not the daemon's live word (remembered, or the link is lost): the sweep waits for it. */
  stale?: boolean;
}) {
  const lens = useRouterState({ select: (s) => lensOf(s.location.pathname) ?? "lanes" });
  const search = useRouterState({ select: (s) => s.location.search }) as { machine?: unknown };
  // The route's JSON-parsing search reads `?machine=123` as a number, so the id is compared as text.
  const only = search.machine === undefined ? undefined : fleetWide.find((m) => m.id === String(search.machine));
  const machines = only ? [only] : fleetWide;
  const workspaces = machines.flatMap((m) => m.workspaces);
  const sessions = workspaces.reduce((n, w) => n + w.sessions.length, 0);
  const shells = workspaces.reduce((n, w) => n + w.shells.length, 0);
  const offline = machines.filter((m) => m.status === "offline").length;
  const counts = [plural(sessions, "session"), plural(shells, "shell"), plural(workspaces.length, "workspace"), plural(machines.length, "machine"), ...(offline ? [`${offline} offline`] : [])].join(" · ");
  const launch = useCreateWorkspace();
  // Every card once, sorted once: the lanes, the needs-you count and the shipping grouping all read it.
  const all = cards(machines);
  // A run whose pull request is open has had its build archived: it shows in Ready for review by its run. Filtered to
  // one machine, a run's workspace can be on another, so every machine's cards say which runs still have one.
  const prs = openPrs(factory, only ? cards(fleetWide) : all, projects).filter((pr) => !only || pr.machine === only.id);
  const board = lanes(machines, all, prs);
  const needs = board.find((l) => l.lane === "needs")?.cards.length ?? 0;
  const waiting = needing(machines, board).length;
  const alerts = useFleetAlerts();
  // `lanes` leaves out an empty lane; the Needs-you section stays while the fleet has an alert, or a read of the alerts failed.
  const withAlerts = alerts.present && !board.some((l) => l.lane === "needs") ? [{ lane: "needs" as const, cards: [] as Card[], runs: [] }, ...board] : board;
  // The sweep is in the Quiet lane's header, so the lane stays while it has something to do, though no card is quiet.
  const over = workspaces.flatMap(ended);
  const sweep = useSweep();
  // A workspace already being archived (`archiveOf`'s key), by the sweep or from its card, is not offered again.
  const archiving = new Set(useMutationState({ filters: { mutationKey: ["archive"], status: "pending" }, select: (m) => String(m.options.mutationKey?.[1]) }));
  const empty = workspaces.filter((w) => rowsOf(w).length === 0 && factoryLetsGo(w) && !archiving.has(w.id)).map((w) => w.id);
  const shown = (over.length > 0 || empty.length > 0) && !withAlerts.some((l) => l.lane === "quiet") ? [...withAlerts, { lane: "quiet" as const, cards: [] as Card[], runs: [] }] : withAlerts;
  const [layout, setLayout] = useState(loadLayout);
  const relayout = (next: Layout) => {
    setLayout(next);
    saveLayout(next);
  };
  const Shown = layout === "list" ? WorkspaceLine : WorkspaceCard;
  const leaving = new Set(
    useMutationState({
      filters: { mutationKey: ["archive"], predicate: (m) => m.state.status === "pending" || (m.state.status === "success" && m.state.data === null) },
      select: (m) => String(m.options.mutationKey?.[1]),
    }),
  );
  const here = useTerminalActions()?.here;
  const staged = useStaged(
    all,
    here,
    lens === "shipping",
    leaving,
  );

  const several = fleetWide.length > 1;
  // The terminal peeked at from a card, if any: the board stays behind it.
  const [peeked, setPeeked] = useState<string>();
  const closePeek = useCallback(() => setPeeked(undefined), []);
  // On a narrow screen the peek covers the board: the cards behind it take no keyboard or reader.
  const wide = useMediaQuery(MD, true);
  const covered = !wide && peeked !== undefined && locate(fleetWide, peeked) !== undefined;
  return (
    <BoardPeeking.Provider value={{ peeked, peek: setPeeked }}>
    <div className="absolute inset-0 flex flex-col">
      <div className="min-h-0 flex-1 overflow-y-auto" inert={covered || undefined}>
        <div className="mx-auto flex max-w-7xl flex-col gap-7 px-4 pt-4 pb-16 md:px-6 md:pt-6">
          <div className="flex flex-col gap-2">
            <p className={`flex items-center gap-2 px-1 pb-1 text-sm font-medium md:hidden ${needs ? "text-amber-300" : "text-neutral-400"}`}>
              <StateGlyph glyph={needs ? "waiting" : "ready"} still />
              {glance(board, waiting)}
            </p>
            <Composer mode="bar" id="board-task" projects={projects} workspaces={fleetWide.flatMap((m) => m.workspaces)} launch={launch} onCreated={(session, warning) => onCreated(session, warning)} onJump={onJump} doneLabel="Clear" />
            <WaitingList />
            {/* The counts need room; the lens links, which the phone bar does not carry, show at every width. */}
            <div className="flex items-center gap-3 px-1">
              <p className="hidden min-w-0 flex-1 text-xs text-neutral-500 md:block">{counts}</p>
              {only && <MachineChip machine={only} lens={lens} />}
              <LensLinks lens={lens} />
            </div>
          </div>
          {lens === "timeline" ? (
            <Timeline machines={machines} traced={traced} onSteps={onSteps} />
          ) : (
            <>
              <GroupBar shipping={lens === "shipping"} staged={staged} layout={layout} onLayout={relayout} />
              {lens === "shipping"
                ? staged.lanes.map(({ lane, cards }) => {
                    const { name, hint, tone } = shipLanes.find((l) => l.lane === lane)!;
                    return (
                      <LaneSection key={lane} title={name} hint={hint} tone={tone} icon={<StageMark lane={lane} />} count={cards.length} list={layout === "list"}>
                        {cards.map((card) => (
                          <Shown key={`${card.workspace.id}:${lane}`} card={card} showMachine={several} onChanges={onChanges} arrived={staged.arrived[card.workspace.id] === lane} />
                        ))}
                      </LaneSection>
                    );
                  })
                : shown.map(({ lane, cards, runs }) => (
                    <LaneSection
                      key={lane}
                      title={laneTitle[lane]}
                      hint={laneHint[lane]}
                      tone={laneTone[lane]}
                      icon={<StateGlyph glyph={laneGlyph[lane]} still />}
                      count={lane === "needs" ? waiting : cards.length + runs.length}
                      list={layout === "list"}
                      after={lane === "needs" ? <FleetAlerts {...alerts} /> : undefined}
                      actions={lane === "quiet" ? <Tidy over={over} empty={empty} stale={stale} sweep={sweep} /> : undefined}
                    >
                      {[
                        ...cards.map((card) => <Shown key={card.workspace.id} card={card} showMachine={several} onChanges={onChanges} />),
                        ...runs.map((pr) => <PrRun key={pr.run} pr={pr} machine={several ? fleetWide.find((m) => m.id === pr.machine)?.name : undefined} list={layout === "list"} />),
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

/**
 * A factory run whose pull request is open, from its status: its build workspace is archived, so
 * there is no terminal to open. Its issue title, its project, the machine it built on and the
 * minutes it took; its title and `PR #N` open its pull request, when its status names one, and its
 * mark opens its issue. A card, or a line in the list.
 */
function PrRun({ pr, machine, list }: { pr: OpenPr; machine?: string; list: boolean }) {
  const id = useId();
  // Marked as every factory card is: the run's issue and its pull request.
  const run: FactoryRun = { run: pr.run, issue: pr.issue, url: pr.url, step: "pr-open", ...(pr.pr && { prUrl: pr.pr.url }) };
  const issue = <FactoryMark run={run} compact />;
  const name = pr.title || `Issue ${pr.issue}`;
  // The pull request is the factory's finished work: its title opens it, and so does its number.
  const title = pr.pr ? (
    <a href={pr.pr.url} target="_blank" rel="noreferrer" className="hover:underline hover:decoration-neutral-600 hover:underline-offset-4">
      {name}
    </a>
  ) : (
    name
  );
  const project = (
    <span className="flex min-w-0 items-center gap-1.5">
      <ProjectFace project={pr.project} />
      <span className="truncate">{pr.project}</span>
    </span>
  );
  const facts = (
    <>
      {pr.pr && <RunPr run={run} />}
      {pr.pr && <span className="text-neutral-600">·</span>}
      <span className="shrink-0">{plural(pr.minutes, "min")}</span>
      {machine && <span className="shrink-0">· {machine}</span>}
    </>
  );
  if (list)
    return (
      <article aria-labelledby={id} className="flex items-center gap-3 px-4 py-2.5">
        <h3 id={id} className="min-w-0 flex-1 truncate text-sm font-medium text-neutral-100" title={pr.title}>
          {title}
        </h3>
        {issue}
        <span className="hidden min-w-0 items-center gap-1.5 text-xs text-neutral-500 sm:flex">
          {project}
          <span className="text-neutral-600">·</span>
          {facts}
        </span>
      </article>
    );
  return (
    <article aria-labelledby={id} className="relative flex flex-col gap-1 overflow-hidden rounded-xl border border-neutral-800 bg-neutral-900/60 px-4 py-3">
      <span aria-hidden="true" className="absolute inset-y-0 left-0 w-1 bg-emerald-500/70" />
      <div className="flex items-baseline gap-2">
        <h3 id={id} className="line-clamp-2 min-w-0 flex-1 text-[15px] font-semibold text-neutral-100" title={pr.title}>
          {title}
        </h3>
        {issue}
      </div>
      {/* The project on a line of its own, so the pull request, the minutes and the machine never cut it short. */}
      <span className="flex min-w-0 flex-col gap-0.5 text-xs text-neutral-500">
        {project}
        <span className="flex min-w-0 items-center gap-1.5">{facts}</span>
      </span>
    </article>
  );
}

/**
 * Above the board's lanes: while grouped by shipping, the work on its way to main summed, and the
 * switch between the cards and a list of lines.
 */
function GroupBar({ shipping, staged, layout, onLayout }: { shipping: boolean; staged: ReturnType<typeof useStaged>; layout: Layout; onLayout: (layout: Layout) => void }) {
  const { sum, reading } = staged;
  // The work on its way to main, counted stage by stage as a scoreboard, then summed.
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

/** A shipping lane's mark: a short bar in its colour, solid once the work left the machine. */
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
  /** Whether its workspaces are lines of one list rather than cards in a grid. */
  list?: boolean;
  /** Under its cards, in the section. */
  after?: React.ReactNode;
  /** In its header, after its name and count. */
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

/** The sweep's key: one sweep at a time, whichever view started it. */
const SWEEP = ["sweep"];

/** What a sweep did: of how many, how many the daemon kept, how many failed and the first failure. */
interface Swept {
  of: number;
  kept: number;
  failed: number;
  why: unknown;
}

/**
 * Archiving every empty workspace in one go, under `SWEEP`'s key, so its state outlives the lane
 * that started it: leaving the lanes or the board mid-sweep and coming back still finds it under
 * way (`pending`, of `count`), then what it kept and could not archive (`said`).
 */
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

/**
 * The board's sweep, in the Quiet lane's header: clear every terminal that ended (`over`), and
 * archive every workspace left with no terminals (`empty`), on every machine the board shows.
 * Archiving is not forced, so the daemon keeps any workspace with work it would lose, and the line
 * says how many it kept. Each archive runs as a single one does (`useArchive`), so every view sees
 * it under way; one that fails leaves the others to finish, and the line says how many could not
 * be archived and why. While the fleet shown is not the daemon's live word (`stale`), both wait:
 * what it lists as ended or empty may not be.
 */
function Tidy({ over, empty, stale, sweep }: { over: string[]; empty: string[]; stale: boolean; sweep: ReturnType<typeof useSweep> }) {
  const terminals = useTerminalActions();
  const action = "rounded px-1.5 py-0.5 text-xs text-neutral-400 hover:bg-neutral-800 hover:text-neutral-200 disabled:opacity-50";
  // What was kept or could not be archived is still empty, so the line stays until those go too.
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
        // One click and no confirm: the archive is never forced, so the daemon keeps any workspace with work to lose, and branches stay.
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

function WorkspaceCard({ card, showMachine, onChanges, arrived = false }: { card: Card; showMachine: boolean; onChanges: (workspace: string) => void; arrived?: boolean }) {
  const id = useId();
  const [ref, onScreen] = useOnScreen<HTMLElement>();
  const { workspace, machine, rows, lead } = card;
  const shown = rows.slice(0, ROWS_SHOWN);
  const terminals = useTerminalActions();
  const leaving = useLeaving(workspace.id);
  const here = terminals?.here === machine.id;
  // Every card marks its reads out of date as its terminals change state; only this machine's reads its changes.
  const changes = useCardChanges(card, here && onScreen);
  const pr = useCardPr(card, onScreen);
  // The session offered the next step: the first idle one, on this machine, which can type into it.
  const idle = here && !leaving ? rows.find((r) => r.session && r.glyph === "ready") : undefined;
  const peeking = usePeeking();
  const run = workspace.factory;
  // What opens the card's most urgent terminal in a peek: its head's name.
  const opener = (text: string) =>
    lead ? (
      <Link to="/terminals/$terminalId" params={{ terminalId: lead.terminal }} {...PEEKS} onClick={peekOnClick(peeking, lead.terminal)} className="hover:underline hover:decoration-neutral-600 hover:underline-offset-4">
        {text}
      </Link>
    ) : (
      text
    );
  const archive = terminals && (
    <button
      type="button"
      aria-label={`Archive ${workspace.name}`}
      title={words.archive}
      onClick={() => terminals.archive(workspace.id)}
      className="-my-1 grid size-6 shrink-0 place-items-center self-center rounded text-neutral-500 hover:bg-neutral-800 hover:text-neutral-100 pointer-fine:opacity-0 pointer-fine:group-focus-within/card:opacity-100 pointer-fine:group-hover/card:opacity-100"
    >
      <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
        <path d={ARCHIVE_ICON} />
      </svg>
    </button>
  );
  return (
    <article
      ref={ref}
      // A factory run's card shows no workspace name (`fac/<issue>-<attempt>` repeats its issue), but
      // it is still its accessible name, so a run's gate card and build card are told apart.
      {...(run ? { "aria-label": workspace.name } : { "aria-labelledby": id })}
      data-arrived={arrived || undefined}
      className={`group/card relative flex flex-col overflow-hidden rounded-xl border border-neutral-800 bg-neutral-900/60 transition-colors hover:border-neutral-700 ${arrived ? "motion-safe:animate-arrive" : ""}`}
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
            <OpenPrLink pr={pr} />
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
            <OpenPrLink pr={pr} />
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
              <Link
                to="/terminals/$terminalId"
                params={{ terminalId: row.terminal }}
                title={row.title ? `${row.name}: ${row.title}` : undefined}
                {...PEEKS}
                onClick={peekOnClick(peeking, row.terminal)}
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
                  </span>
                  {row.now && <Now step={row.now} />}
                </span>
              </Link>
            </TerminalMenu>
            {row.said && <Said said={row.said} name={row.name} terminal={row.terminal} canReply={row.glyph === "ready"} />}
            {row === idle && <CardSteps key={rows.map((r) => r.glyph).join(" ")} workspace={workspace.id} row={row} />}
          </li>
        ))}
        {rows.length > shown.length && <li className="px-2 py-1 text-xs text-neutral-500">+{rows.length - shown.length} more</li>}
        {rows.length === 0 && (
          <li className="flex flex-wrap items-baseline gap-x-3 px-2 py-1 text-xs text-neutral-500">
            No terminals
            {/* An empty workspace of this machine says what can start in it, as its menu does, until it is archiving. */}
            {here && !leaving && (
              <>
                <button type="button" aria-label={`New session in ${workspace.name}`} onClick={() => terminals.onNewSession(workspace.id, workspace.name)} className="text-sky-400 hover:text-sky-300">
                  New session
                </button>
                <button type="button" aria-label={`New shell in ${workspace.name}`} onClick={() => terminals.shell(workspace.id)} className="text-sky-400 hover:text-sky-300">
                  New shell
                </button>
              </>
            )}
          </li>
        )}
      </ul>
      {terminals && here ? (
        <>
          <ChangesFooter name={workspace.name} changes={changes} onOpen={() => onChanges(workspace.id)} />
          <ShipLine
            workspace={workspace.id}
            name={workspace.name}
            enabled={onScreen && !leaving}
            onArchive={() => terminals.archive(workspace.id)}
            className="border-t border-neutral-800/70 bg-neutral-950/40 px-4 py-2"
          />
        </>
      ) : (
        // Another machine's workspace: none of its changes are read from here, but its archive shows.
        leaving && <p className="mt-auto border-t border-neutral-800 bg-neutral-950/40 px-4 py-2.5 text-xs text-neutral-500">Archiving…</p>
      )}
    </article>
  );
}

/**
 * The step that takes the workspace's work further (commit, push and open a pull request, fix
 * failing checks, answer a review), offered to its idle session `row` and typed into its terminal.
 * Drawn from the reads the card's footer and pull request line already made; it asks for nothing.
 */
function CardSteps({ workspace, row }: { workspace: string; row: Card["rows"][number] }) {
  const { data: changes } = useQuery({ ...changesQuery(workspace), enabled: false });
  const { data: shipping } = useQuery({ ...shippingQuery(workspace), enabled: false });
  const steps = changes ? nextSteps(changes, shipping) : [];
  if (steps.length === 0) return null;
  return (
    <div className="pt-1 pb-1.5 pl-9">
      <StepChips steps={steps} name={row.name} send={(prompt) => reply(row.terminal, prompt)} look="card" />
    </div>
  );
}

/**
 * What the workspace changed since its base, at the foot of its card, read as `useCardChanges` says.
 * Only a card of this machine's workspace has one.
 */
function ChangesFooter({ name, changes, onOpen }: { name: string; changes: ReturnType<typeof useCardChanges>; onOpen: () => void }) {
  const { data, error, leaving } = changes;

  let body: React.ReactNode;
  if (leaving) body = <span className="text-neutral-500">Archiving…</span>;
  else if (error) body = <span className="text-neutral-500">{words.unreadable}</span>;
  else if (!data) body = <span className="text-neutral-600">Reading changes…</span>;
  else if (data.files.length === 0 && data.commits.length === 0) body = <span className="text-neutral-500">{words.noChanges}</span>;
  else {
    const t = totals(data);
    const top = topFiles(data, 3);
    const newest = data.commits.at(0);
    body = (
      <>
        <span className="flex flex-wrap items-center gap-x-2.5 gap-y-0.5 text-neutral-400">
          <span className="font-mono">
            <span className="text-emerald-400">+{t.added}</span> <span className={t.removed ? "text-red-400" : "text-neutral-600"}>−{t.removed}</span>
          </span>
          <span>{plural(t.files, "file")}</span>
          {t.uncommitted > 0 && <span className="text-amber-300">{t.uncommitted} uncommitted</span>}
          {data.commits.length > 0 && <span>{plural(data.commits.length, "commit")}</span>}
        </span>
        {top.names.length > 0 && (
          <span className="flex min-w-0 flex-wrap gap-1">
            {top.names.map((path) => (
              <span key={path} title={path} className="max-w-full truncate rounded bg-neutral-800/80 px-1.5 py-px font-mono text-[11px] text-neutral-300">
                {splitPath(path).name}
              </span>
            ))}
            {top.more > 0 && <span className="px-1 py-px text-[11px] text-neutral-500">+{top.more} more</span>}
          </span>
        )}
        {newest && (
          <span className="flex min-w-0 items-baseline gap-1.5">
            <span className="shrink-0 font-mono text-[11px] text-neutral-600">{newest.hash}</span>
            <span className="truncate text-neutral-300">{newest.subject}</span>
          </span>
        )}
      </>
    );
  }
  return (
    <button
      type="button"
      onClick={onOpen}
      aria-label={`Changes in ${name}`}
      title={error ? String(error.message) : words.changes}
      className="mt-auto flex flex-col gap-1.5 border-t border-neutral-800 bg-neutral-950/40 px-4 py-2.5 text-left text-xs transition-colors hover:bg-neutral-800/50"
    >
      {body}
    </button>
  );
}

/** The machine the board is filtered to, named, with the button that shows every machine again. */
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

/** The three links that choose how the board is read: its lanes, its shipping grouping and its timeline. */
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
