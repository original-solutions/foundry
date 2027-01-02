import type { AnyRecord, FactoryStatus, FactoryWaiting, HeldUp, HostSession, IssueKey, LiveRun, ManualWorkspace, Priority, Project, ProjectFactory, SessionState, Shipping, TerminalState } from "../api";
import { type AttentionItem, runOfItem } from "../attention/attention";
import { cardKey, heldCard, itemCard, waitCard } from "../cards";
import { atBuildingStep, branchIssue, byIssue, gateWorkspace, inRepo, issueShown, issueUrl, namesRun, readyBlocked, runParts, shadowWorkspace, stepStage, type StepStage, upNext } from "../factory";
import { buildRecorded, type EndedSession, gateUnsaid, type MachineView, newestHostSessions, relayOwner, relayState, settledIn, type WorkspaceView } from "../fleet";
import { githubRepo } from "../integrations";
import type { IssueRef, Provider, RunQueueState } from "../generated/wire";
import { type Glyph, sessionGlyph, terminalGlyph, urgency } from "../labels";
import { runDead } from "../slots";

export type Column = "need" | "next" | "building" | "gate" | "merge";

export const COLUMNS: Column[] = ["need", "next", "building", "gate", "merge"];

export const BUILDING_SHOWN = 6;

export const COLUMN_NAMES: Record<Column, string> = { need: "Need you", next: "Up next", building: "Building", gate: "Gate", merge: "Ready for merge" };

export interface FlowInput {
  machines: MachineView[];
  statuses: Record<string, FactoryStatus> | undefined;
  attention: AttentionItem[] | undefined;
  hostSessions: HostSession[] | undefined;
  hostWorkspaces: ManualWorkspace[] | undefined;
  prs: Record<string, Shipping | "pending" | "failed">;
  projects: Project[];
  projectFactory: Record<string, ProjectFactory> | undefined;
  versions: Map<string, number>;
  records: AnyRecord[];
  synced: boolean;
  onHost: Record<string, boolean>;
  dismissed?: string[];
}

export type FlowRun = { item: LiveRun; held?: undefined } | { item: HeldUp; held: HeldUp["kind"] };

export type FlowTerminal =
  | { kind: "session"; terminal: string; session: string; state: SessionState; since?: number; provider?: Provider; model?: string; machine?: MachineView; workspace: string; run?: string; relay?: true; settled?: true; seat?: string; council?: string }
  | { kind: "shell"; terminal: string; state: TerminalState; exitCode: number | null; machine?: MachineView; workspace: string };

export interface FlowWorkspace {
  workspace: WorkspaceView;
  machine?: MachineView;
}

export type FlowSession = Extract<FlowTerminal, { kind: "session" }>;

export interface FlowShadow {
  number: number;
  workspace: string;
  seats: FlowSession[];
  top: FlowSession;
}

export type FlowEnded = Omit<EndedSession, "named"> & { workspace: string; council?: string };

export interface FlowCard {
  key: string;
  kind: "run" | "manual" | "alert" | "ready";
  column: Column;
  project?: string;
  issue?: IssueKey;
  issueUrl?: string;
  prUrl?: string;
  prReadFailed?: true;
  unlistedPrOpen?: true;
  title: string;
  run?: FlowRun;
  resumable?: true;
  workspaces: FlowWorkspace[];
  terminals: FlowTerminal[];
  shadows?: FlowShadow[];
  ended?: FlowEnded;
  lead?: FlowTerminal;
  items: AttentionItem[];
  reasons?: string[];
  hidden?: string[];
  feedbackWaiting: boolean;
  dead: boolean;
  waitsForGateSlot: boolean;
  ready?: FactoryWaiting;
  blocked: boolean;
}

export const liveOf = (card: FlowCard): LiveRun | undefined => (card.run && card.run.held === undefined ? card.run.item : undefined);

export const attemptOf = (live: LiveRun): number => live.gate_attempt ?? live.gate_retries_used + 1;

export const relayed = (card: FlowCard, workspace: string): boolean => card.terminals.some((t) => t.kind === "session" && t.relay === true && t.workspace === workspace);

export const stoppable = (card: FlowCard): boolean =>
  card.kind === "run" && card.issue !== undefined && card.run !== undefined && card.run.held === undefined && atBuildingStep(card.run.item);

export interface FlowBoard {
  columns: Record<Column, FlowCard[]>;
  offBoard: string[];
  dismissed?: FlowCard[];
  reading?: true;
}

export interface Header {
  count: number;
  qualifier?: string;
}

const NEEDING: SessionState[] = ["waiting_for_you", "stuck", "failed"];
export const QUIET: SessionState[] = ["idle", "finished", "unreachable"];
const ACTIVE: SessionState[] = ["starting", "working"];
const COLUMN_OF: Record<StepStage, Column> = { triage: "building", building: "building", gate: "gate", review: "merge" };
const WEIGHT: Record<Priority, number> = { high: 4, normal: 2, low: 1 };

type Draft = Omit<FlowCard, "column" | "lead"> & { column?: Column; gating?: boolean };

const sessionsOf = (card: { terminals: FlowTerminal[] }) => card.terminals.flatMap((t) => (t.kind === "session" ? [t] : []));

const glyphOf = (t: FlowTerminal): Glyph => (t.kind === "session" ? sessionGlyph[t.state] : terminalGlyph(t.state, t.exitCode));

const versionOf = (versions: Map<string, number>, id: string | undefined): number => (id === undefined ? Infinity : (versions.get(id) ?? Infinity));

function byVersion<T>(list: T[], versions: Map<string, number>, id: (t: T) => string): T[] {
  return list
    .map((t, i) => ({ t, i, v: versionOf(versions, id(t)) }))
    .sort((a, b) => a.v - b.v || a.i - b.i)
    .map(({ t }) => t);
}

function mostUrgent(sessions: FlowSession[], versions: Map<string, number>): FlowSession {
  return sessions.reduce((best, s) => {
    const rank = urgency.indexOf(glyphOf(s)) - urgency.indexOf(glyphOf(best));
    return rank < 0 || (rank === 0 && versionOf(versions, s.session) < versionOf(versions, best.session)) ? s : best;
  });
}

function leadOf(terminals: FlowTerminal[], versions: Map<string, number>): FlowTerminal | undefined {
  const sessions = sessionsOf({ terminals });
  return sessions.length === 0 ? terminals[0] : mostUrgent(sessions, versions);
}

const SEATS = ["correctness", "shipping risk", "intent"];

function seatOrder(a: FlowSession, b: FlowSession): number {
  const [lensA, numberA] = seatRank(a);
  const [lensB, numberB] = seatRank(b);
  return lensA - lensB || numberA - numberB;
}

function seatRank(seat: FlowSession): [number, number] {
  const [, lens = "", number = "0"] = /^(.*?)(?: (\d+))?$/.exec(seat.seat ?? "") ?? [];
  const at = SEATS.indexOf(lens);
  return [at < 0 ? SEATS.length : at, Number(number)];
}

function councilSeat(workspace: string, named: string | undefined): { council?: string } {
  return named !== undefined && gateWorkspace(workspace) && SEATS.includes(named.replace(/ \d+$/, "")) ? { council: named } : {};
}

function shadowsOf(workspaces: FlowWorkspace[], versions: Map<string, number>): { shadows?: FlowShadow[] } {
  const shadows = workspaces.flatMap((at): FlowShadow[] => {
    const number = shadowWorkspace(at.workspace.name)?.shadow;
    const seats = sessionsOf({ terminals: terminalsOf([at], [], versions) });
    if (number === undefined || seats.length === 0) return [];
    return [{ number, workspace: at.workspace.id, seats: seats.sort(seatOrder), top: mostUrgent(seats, versions) }];
  });
  return shadows.length === 0 ? {} : { shadows: shadows.sort((a, b) => a.number - b.number) };
}

function terminalsOf(workspaces: FlowWorkspace[], relays: FlowTerminal[], versions: Map<string, number>, settled: FlowTerminal[] = []): FlowTerminal[] {
  const sessions: FlowTerminal[] = [
    ...settled,
    ...workspaces.flatMap(({ workspace, machine }) =>
      workspace.sessions.map(
        (s): FlowTerminal => ({
          kind: "session",
          terminal: s.terminal,
          session: s.id,
          state: s.state,
          ...(s.since !== undefined && { since: s.since }),
          ...(s.provider && { provider: s.provider }),
          model: s.model,
          machine,
          workspace: workspace.id,
          ...(s.run !== undefined && { run: s.run }),
          ...(shadowWorkspace(workspace.name) && { seat: s.named || "seat" }),
          ...councilSeat(workspace.name, s.named),
        }),
      ),
    ),
    ...relays,
  ];
  const shells = workspaces.flatMap(({ workspace, machine }) => workspace.shells.map((s): FlowTerminal => ({ kind: "shell", terminal: s.id, state: s.state, exitCode: s.exitCode, machine, workspace: workspace.id })));
  return [...byVersion(sessions, versions, (t) => (t.kind === "session" ? t.session : t.terminal)), ...byVersion(shells, versions, (t) => t.terminal)];
}

export function newestGate(workspaces: FlowWorkspace[]): FlowWorkspace | undefined {
  return workspaces.reduce<{ at: FlowWorkspace; gate: number } | undefined>((best, at) => {
    const gate = gateWorkspace(at.workspace.name)?.gate;
    return gate === undefined || (best !== undefined && best.gate >= gate) ? best : { at, gate };
  }, undefined)?.at;
}

function endedGate(workspaces: FlowWorkspace[]): { ended?: FlowEnded } {
  const gate = newestGate(workspaces)?.workspace;
  if (gate?.ended === undefined || gate.sessions.length > 0) return {};
  const { named, ...ended } = gate.ended;
  return { ended: { ...ended, workspace: gate.id, ...councilSeat(gate.name, named) } };
}

function settledRows(machines: MachineView[], run: string): FlowTerminal[] {
  return machines.flatMap((machine) =>
    (machine.settled ?? [])
      .filter((s) => s.run === run)
      .map((s): FlowTerminal => ({ kind: "session", terminal: s.terminal, session: s.id, state: s.state, ...(s.since !== undefined && { since: s.since }), ...(s.provider && { provider: s.provider }), model: s.model, machine, workspace: s.workspaceId, settled: true })),
  );
}

function relayTerminal(session: HostSession, machines: MachineView[]): FlowTerminal {
  const machine = relayOwner(session, machines);
  return { kind: "session", terminal: session.session, session: session.session, state: relayState(session, machines), machine, workspace: session.workspace, relay: true, ...(session.since !== undefined && { since: session.since }) };
}

const blank = () => ({ items: [] as AttentionItem[], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false });

function runCards(input: FlowInput, hosts: HostSession[]): Draft[] {
  const { machines, statuses, versions } = input;
  return Object.values(statuses ?? {}).flatMap((status) => {
    const all: FlowRun[] = [...status.runs.map((item): FlowRun => ({ item })), ...status.held_up.map((item): FlowRun => ({ item, held: item.kind }))];
    return all.map((run): Draft => {
      const id = run.item.run;
      const parts = runParts(run.item);
      const joined = machines.flatMap((machine) => machine.workspaces.filter((w) => w.factory?.run === id).map((workspace) => ({ workspace, machine })));
      const workspaces = joined.filter((w) => !shadowWorkspace(w.workspace.name));
      const relays = hosts.filter((h) => h.task.kind === "factory" && h.task.run === id).map((h) => relayTerminal(h, machines));
      const prUrl = run.item.pr_url ?? undefined;
      const url = parts && issueUrl(parts);
      const live = run.held === undefined ? run.item : undefined;
      const unsaid = live !== undefined && gateUnsaid({ run: id, step: live.step, gating: live.gating, prUrl }) && workspaces.some((w) => gateWorkspace(w.workspace.name) !== undefined && w.machine.status !== "offline");
      return {
        ...blank(),
        key: id,
        kind: "run",
        project: status.project,
        ...(parts && { issue: parts.issue }),
        ...(url && { issueUrl: url }),
        ...(prUrl && { prUrl }),
        title: run.held === undefined ? run.item.title : (run.item.title ?? ""),
        run,
        ...(run.held === "stuck" && buildRecorded(input.records, id) && { resumable: true as const }),
        workspaces,
        terminals: terminalsOf(workspaces, relays, versions, run.held === "stuck" ? settledRows(machines, id) : []),
        ...shadowsOf(joined, versions),
        ...endedGate(workspaces),
        dead: live !== undefined && runDead(live, input.records, input.synced, input.onHost[status.project] ?? false),
        feedbackWaiting: status.feedback_waiting.some((f) => (f.run === null ? parts !== undefined && f.issue === parts.issue : f.run === id)),
        gating: live?.gating === true || unsaid,
      };
    });
  });
}

function manualCards(input: FlowInput, runs: Set<string>, hosts: HostSession[], offBoard: string[]): Draft[] {
  const { machines, versions, prs } = input;
  const prUrl = (id: string) => {
    const read = prs[id];
    if (read === "failed") return { prReadFailed: true as const };
    return typeof read === "object" && read.pr ? { prUrl: read.pr.url } : {};
  };
  const fleet = machines.flatMap((machine) =>
    machine.workspaces
      .filter((w) => w.factory === undefined || !runs.has(w.factory.run))
      .map((workspace): Draft => {
        const workspaces = [{ workspace, machine }];
        const shadow = shadowWorkspace(workspace.name);
        const title = shadow ? `Shadow council ${shadow.shadow} · ${issueShown(shadow.issue)}` : workspace.name;
        return { ...blank(), key: workspace.id, kind: "manual", project: workspace.projectId, ...prUrl(workspace.id), title, workspaces, terminals: terminalsOf(workspaces, [], versions), ...shadowsOf(workspaces, versions) };
      }),
  );
  const relays = hosts.flatMap((session): Draft[] => {
    const made = input.hostWorkspaces?.find((w) => w.workspace === session.workspace);
    if (session.task.kind !== "manual" || !made) return [];
    if (made.removed === true || made.removal_asked === true) {
      offBoard.push(made.workspace);
      return [];
    }
    const machine = relayOwner(session, machines);
    const workspace: WorkspaceView = { id: made.workspace, name: made.name, branch: made.branch, base: "", project: made.project, projectId: session.project, sessions: [], shells: [] };
    const workspaces = [{ workspace, machine }];
    return [{ ...blank(), key: made.workspace, kind: "manual", project: session.project, ...prUrl(made.workspace), title: made.name, workspaces, terminals: terminalsOf(workspaces, [relayTerminal(session, machines)], versions) }];
  });
  return [...fleet, ...relays];
}

function readyCards(input: FlowInput): Draft[] {
  const position = (project: string) => {
    const at = input.projects.findIndex((p) => p.id === project);
    return at < 0 ? Infinity : at;
  };
  const claimants = Object.values(input.statuses ?? {}).map((status) => {
    const repo = githubRepo(input.projects.find((p) => p.id === status.project)?.repo ?? "");
    const cards = upNext(status).map((entry): Draft => {
      const parts = runParts(entry);
      const url = parts ? issueUrl(parts) : repo && issueUrl({ ...repo, issue: entry.issue });
      return { ...blank(), key: `${status.project}#${entry.issue}`, kind: "ready", project: status.project, issue: entry.issue, ...(url && { issueUrl: url }), title: entry.title, workspaces: [], terminals: [], ready: entry, blocked: readyBlocked(entry) };
    });
    return {
      project: status.project,
      position: position(status.project),
      weight: WEIGHT[input.projectFactory?.[status.project]?.priority ?? "normal"] ?? WEIGHT.normal,
      runs: status.runs.filter((r) => r.holds_slot === true).length,
      cards,
    };
  });
  const claim = (pick: (card: Draft) => boolean): Draft[] => {
    const queues = claimants.map((c) => ({ claimant: c, queue: c.cards.filter(pick) }));
    const out: Draft[] = [];
    for (;;) {
      const open = queues.filter((q) => q.queue.length > 0);
      if (open.length === 0) return out;
      const best = open.reduce((a, b) => {
        const x = a.claimant;
        const y = b.claimant;
        const strength = (x.runs + 1) * y.weight - (y.runs + 1) * x.weight;
        return strength < 0 || (strength === 0 && (x.runs < y.runs || (x.runs === y.runs && x.position < y.position))) ? a : b;
      });
      out.push(best.queue.shift() as Draft);
      best.claimant.runs += 1;
    }
  };
  return [...claim((c) => !c.blocked && !postponed(c)), ...claim(postponed), ...claim((c) => c.blocked && !postponed(c))];
}

const postponed = (card: { ready?: FactoryWaiting }) => card.ready?.postponed === true;

export interface UpNextGroups {
  claimable: FlowCard[];
  postponed: FlowCard[];
  waiting: FlowCard[];
}

export function upNextGroups(next: FlowCard[]): UpNextGroups {
  return {
    claimable: next.filter((c) => !c.blocked && !postponed(c)),
    postponed: next.filter(postponed),
    waiting: next.filter((c) => c.blocked && !postponed(c)),
  };
}

export function blockerKeys(card: FlowCard, ref: IssueRef, projects: Project[]): string[] {
  const repoOf = (project: string | undefined) => {
    const repo = githubRepo(projects.find((p) => p.id === project)?.repo ?? "");
    return repo && `${repo.owner}/${repo.repo}`.toLowerCase();
  };
  const repo = ref.repo?.toLowerCase();
  if (!repo || repo === repoOf(card.project)) return [`${card.project}#${ref.number}`];
  return projects.filter((p) => repoOf(p.id) === repo).map((p) => `${p.id}#${ref.number}`);
}

export function blockersOf(card: FlowCard, projects: Project[]): Set<string> {
  return new Set((card.ready?.blocked_by ?? []).flatMap((ref) => blockerKeys(card, ref, projects)));
}

export function unlocks(next: FlowCard[], projects: Project[]): Map<string, number> {
  const counts = new Map<string, number>();
  for (const card of next) {
    for (const key of blockersOf(card, projects)) if (key.startsWith(`${card.project}#`) && next.some((c) => c.key === key && c !== card)) counts.set(key, (counts.get(key) ?? 0) + 1);
  }
  return counts;
}

export function topBlocker(waiting: FlowCard[]): { blocker: string; count: number } | undefined {
  const counts = new Map<string, { blocker: string; number: IssueKey; count: number }>();
  for (const card of waiting) {
    const named = new Map((card.ready?.blocked_by ?? []).map((b) => [b.repo ? `${b.repo}#${b.number}` : `${card.project}#${b.number}`, { blocker: inRepo(b.repo, b.number), number: b.number }]));
    for (const [key, ref] of named) counts.set(key, { ...ref, count: (counts.get(key)?.count ?? 0) + 1 });
  }
  const top = [...counts.values()].reduce<{ blocker: string; number: IssueKey; count: number } | undefined>((a, b) => (a === undefined || b.count > a.count || (b.count === a.count && byIssue(b.number, a.number) < 0) ? b : a), undefined);
  return top && { blocker: top.blocker, count: top.count };
}

const RUN_ITEMS = ["run_stuck", "run_needs_info", "gate_infra", "director_token_missing"];

export const fromFactory = (card: FlowCard): boolean => card.kind === "run" || card.kind === "ready" || card.workspaces.some(({ workspace }) => workspace.factory !== undefined) || (card.kind === "alert" && card.items.some((item) => RUN_ITEMS.includes(item.kind)));

const OVER_LIMIT = "scheduled_over_limit";

export const overLimitSession = (item: AttentionItem, machines: MachineView[]): ReturnType<typeof settledIn> =>
  item.kind === OVER_LIMIT ? settledIn(machines, item.id.slice(OVER_LIMIT.length + 1)) : undefined;

function joinItems(cards: Draft[], attention: AttentionItem[], hosts: HostSession[], machines: MachineView[]): Draft[] {
  const byTerminal = new Map(cards.flatMap((c) => c.terminals.map((t): [string, Draft] => [t.terminal, c])));
  const byKey = new Map(cards.map((c) => [c.key, c]));
  const byRun = new Map(cards.flatMap((c): [string, Draft][] => (c.kind === "run" ? [[c.key, c]] : [])));
  const joinedSeats = new Set(cards.flatMap((c) => (c.kind === "run" ? (c.shadows ?? []) : [])).flatMap((s) => s.seats.map((seat) => seat.terminal)));
  const alerts: Draft[] = [];
  for (const item of attention) {
    if (item.terminal !== null && joinedSeats.has(item.terminal)) continue;
    const colon = item.id.indexOf(":");
    const host = colon < 0 ? undefined : hosts.find((h) => h.session === item.id.slice(colon + 1));
    const run = RUN_ITEMS.includes(item.kind) ? runOfItem(item) : undefined;
    const settled = overLimitSession(item, machines)?.session;
    const card =
      (item.terminal === null ? undefined : byTerminal.get(item.terminal)) ??
      (run === undefined ? undefined : byRun.get(run)) ??
      (host === undefined ? undefined : byKey.get(host.task.kind === "factory" ? host.task.run : host.workspace)) ??
      (settled === undefined ? undefined : cards.find((c) => c.workspaces.some((w) => w.workspace.id === settled.workspaceId)));
    if (card) card.items.push(item);
    else alerts.push({ ...blank(), key: item.id, kind: "alert", ...(item.project && { project: item.project }), title: item.what, workspaces: [], terminals: [], items: [item] });
  }
  return alerts;
}

const waitKey = ({ session, state, since }: { session: string; state: SessionState; since?: number }) => waitCard({ id: session, state, since });

const waitsOf = (terminals: FlowTerminal[]) => sessionsOf({ terminals }).filter((t) => NEEDING.includes(t.state));

function prOf(card: Draft, prs: FlowInput["prs"]): { open: boolean; unlistedOpen: boolean; shipped: boolean } {
  const read = card.kind === "manual" ? prs[card.key] : undefined;
  const factoryMade = card.workspaces.some(({ workspace }) => namesRun(workspace.name));
  const ready = typeof read === "object" && read.pr?.state === "open" && read.pr.draft === false;
  const shipped = typeof read === "object" && read.pr?.state === "merged" && read.pushed === true && read.unpushed === 0 && read.at_head === true;
  return { open: ready && !factoryMade, unlistedOpen: ready && factoryMade, shipped };
}

const HELD_ITEMS = ["run_stuck", "run_needs_info"];

function startedByAPerson(card: Draft): FlowSession[] {
  const gates = new Set(card.workspaces.filter(({ workspace }) => gateWorkspace(workspace.name)).map(({ workspace }) => workspace.id));
  return sessionsOf(card).filter((t) => t.run === undefined && !t.settled && !t.relay && !gates.has(t.workspace));
}

const personWorking = (card: Draft): FlowSession[] => (card.run?.held === undefined ? [] : startedByAPerson(card).filter((t) => ACTIVE.includes(t.state)));

function heldReasons(card: Draft): Set<string> {
  const items = card.items.filter((item) => HELD_ITEMS.includes(item.kind)).map(itemCard);
  return new Set(card.run?.held === undefined ? [] : [heldCard(card.run.item), ...items]);
}

function reasonsOf(card: Draft, prs: FlowInput["prs"]): string[] {
  const keys = card.items.map(itemCard);
  if (card.run?.held !== undefined) keys.push(heldCard(card.run.item));
  if (personWorking(card).length > 0) keys.push(...waitsOf(startedByAPerson(card)).map(waitKey));
  if (card.kind === "manual") {
    const sessions = sessionsOf(card);
    const { open, shipped } = prOf(card, prs);
    keys.push(...waitsOf(card.terminals).map(waitKey));
    if (sessions.length > 0 && sessions.every((t) => QUIET.includes(t.state)) && !open && !shipped) keys.push(cardKey("workspace_idle", card.key));
  }
  return [...new Set(keys)];
}

function placeOf(card: Draft, prs: FlowInput["prs"], needs: boolean): Column | undefined {
  if (card.kind === "ready") return "next";
  if (needs) return "need";
  if (card.kind === "alert") return undefined;
  if (card.kind === "manual") {
    if (sessionsOf(card).some((t) => ACTIVE.includes(t.state))) return "building";
    return prOf(card, prs).open ? "merge" : undefined;
  }
  const run = card.run as FlowRun;
  if (run.held !== undefined) return personWorking(card).length > 0 ? "building" : undefined;
  const stage = stepStage({ step: run.item.step, gating: card.gating });
  return stage && COLUMN_OF[stage];
}

const QUEUE_ORDER: Record<RunQueueState, number> = { testing: 0, waiting: 1, person: 2, out: 3, unknown: 4 };

function queueOrder(a: FlowCard, b: FlowCard): number {
  const at = (card: FlowCard): [number, number] => {
    const queue = liveOf(card)?.queue;
    if (queue === undefined) return [5, 0];
    const placed = queue.state === "testing" || queue.state === "waiting";
    return [QUEUE_ORDER[queue.state], placed ? (queue.place ?? Number.MAX_SAFE_INTEGER) : 0];
  };
  const [aState, aPlace] = at(a);
  const [bState, bPlace] = at(b);
  return aState - bState || aPlace - bPlace;
}

function runOrder(projects: Project[], within: (a: FlowCard, b: FlowCard) => number = () => 0): (a: FlowCard, b: FlowCard) => number {
  const at = (p: string | undefined) => {
    const i = projects.findIndex((x) => x.id === p);
    return i < 0 ? Infinity : i;
  };
  return (a, b) => {
    const x = runParts(a.run?.item ?? {});
    const y = runParts(b.run?.item ?? {});
    const project = at(a.project) - at(b.project);
    if (project !== 0 && !Number.isNaN(project)) return project;
    const queue = within(a, b);
    if (queue !== 0) return queue;
    if (x && y && x.issue !== y.issue) return byIssue(x.issue, y.issue);
    if (x && y && x.attempt !== y.attempt) return x.attempt - y.attempt;
    return a.key < b.key ? -1 : a.key > b.key ? 1 : 0;
  };
}

function stable<T>(list: T[], compare: (a: T, b: T) => number): T[] {
  return list
    .map((t, i) => ({ t, i }))
    .sort((a, b) => compare(a.t, b.t) || a.i - b.i)
    .map(({ t }) => t);
}

function ordered(column: Column, cards: FlowCard[], input: FlowInput): FlowCard[] {
  if (column === "next") return cards;
  const byRun = runOrder(input.projects, column === "merge" ? queueOrder : undefined);
  const leadVersion = (c: FlowCard) => versionOf(input.versions, c.lead?.kind === "session" ? c.lead.session : undefined);
  const kindRank = (c: FlowCard) => (c.kind === "run" ? 0 : c.kind === "manual" ? 1 : 2);
  const groupOrder = (a: FlowCard, b: FlowCard) => kindRank(a) - kindRank(b) || (a.kind === "run" && b.kind === "run" ? byRun(a, b) : a.kind === "manual" && b.kind === "manual" ? leadVersion(a) - leadVersion(b) || 0 : 0);
  if (column !== "need") return stable(cards, groupOrder);
  const glyphRank = (c: FlowCard) => (c.lead?.kind === "session" ? urgency.indexOf(glyphOf(c.lead)) : Infinity);
  return stable(cards, (a, b) => {
    const ga = glyphRank(a);
    const gb = glyphRank(b);
    if (ga !== gb) return ga < gb ? -1 : 1;
    if (ga !== Infinity) return leadVersion(a) - leadVersion(b) || 0;
    return groupOrder(a, b);
  });
}

export function flowBoard(input: FlowInput): FlowBoard {
  const hosts = newestHostSessions(input.hostSessions);
  const offBoard: string[] = [];
  const runs = runCards(input, hosts);
  const manual = manualCards(input, new Set(runs.map((c) => c.key)), hosts, offBoard);
  const ready = readyCards(input);
  const alerts = joinItems([...runs, ...manual], input.attention ?? [], hosts, input.machines);
  const columns: Record<Column, FlowCard[]> = { need: [], next: [], building: [], gate: [], merge: [] };
  const gone = new Set(input.dismissed);
  const dismissed: FlowCard[] = [];
  for (const draft of [...runs, ...manual, ...alerts, ...ready]) {
    const all = reasonsOf(draft, input.prs);
    const open = all.filter((key) => !gone.has(key));
    const working = personWorking(draft);
    const held = heldReasons(draft);
    const reasons = working.length > 0 && open.every((key) => held.has(key)) ? [] : open;
    const hidden = all.filter((key) => gone.has(key));
    const column = placeOf(draft, input.prs, reasons.length > 0);
    const rest = { ...draft, items: draft.items.filter((item) => reasons.includes(itemCard(item))), reasons, ...(hidden.length > 0 && { hidden }), ...(prOf(draft, input.prs).unlistedOpen && { unlistedPrOpen: true as const }) };
    delete rest.gating;
    const dismissedWaits = waitsOf(draft.terminals).filter((t) => hidden.includes(waitKey(t)));
    if (hidden.length > 0) {
      const lead = leadOf(dismissedWaits.length > 0 ? dismissedWaits : draft.terminals, input.versions);
      dismissed.push({ ...rest, column: "need", items: draft.items.filter((item) => gone.has(itemCard(item))), reasons: hidden, ...(lead && { lead }) });
    }
    if (column === undefined) {
      offBoard.push(...(draft.workspaces.length > 0 ? draft.workspaces.map((w) => w.workspace.id) : [draft.key]));
      continue;
    }
    const others = rest.terminals.filter((t) => !dismissedWaits.some((wait) => wait === t));
    const lead = leadOf(column === "building" && working.length > 0 ? working : others.length > 0 ? others : rest.terminals, input.versions);
    const live = rest.run?.held === undefined ? rest.run?.item : undefined;
    columns[column].push({ ...rest, column, ...(lead && { lead }), waitsForGateSlot: live?.activity === "gate_slot" });
  }
  for (const column of COLUMNS) columns[column] = ordered(column, columns[column], input);
  return { columns, offBoard, dismissed };
}

function minutes(ms: number): number {
  return Math.floor(Math.max(0, ms) / 60_000);
}

export function ageText(ms: number): string {
  const m = minutes(ms);
  return m < 60 ? `${m}m` : `${Math.floor(m / 60)}h ${String(m % 60).padStart(2, "0")}m`;
}

export const minutesText = (minutes: number): string => ageText(minutes * 60_000);

export function qualifierAge(ms: number): string {
  const m = minutes(ms);
  return m < 60 ? `${m}m` : `${Math.floor(m / 60)} h`;
}

function oldest(now: number, times: number[], text: (ms: number) => string): { qualifier?: string } {
  return times.length === 0 ? {} : { qualifier: `oldest ${text(now - Math.min(...times))}` };
}

export function waitedSince(card: FlowCard): number | undefined {
  const hidden = (key: string) => card.hidden?.includes(key) === true;
  const times = [
    ...(card.run?.held !== undefined && card.run.item.held_since !== undefined && !hidden(heldCard(card.run.item)) ? [card.run.item.held_since] : []),
    ...sessionsOf(card).flatMap((t) => (NEEDING.includes(t.state) && t.since !== undefined && !hidden(waitKey(t)) ? [t.since] : [])),
  ];
  return times.length === 0 ? undefined : Math.min(...times);
}

export function headers(board: FlowBoard, now: number, maxGates?: number): Record<Column, Header> {
  const { need, next, building, gate, merge } = board.columns;
  const runsOf = (card: FlowCard) => liveOf(card) ?? [];
  const waited = need.flatMap((c) => waitedSince(c) ?? []);
  const groups = upNextGroups(next);
  const queued = [groups.postponed.length > 0 && `${groups.postponed.length} postponed`, groups.waiting.length > 0 && `${groups.waiting.length} blocked`].filter(Boolean).join(" · ");
  const minutesUsed = building.flatMap(runsOf).map((r) => r.minutes_used);
  const held = gate.flatMap(runsOf).filter((r) => r.holds_gate === true).length;
  const built = merge.flatMap(runsOf).flatMap((r) => (r.built_at === undefined ? [] : [r.built_at]));
  return {
    need: { count: need.length, ...oldest(now, waited, qualifierAge) },
    next: { count: groups.claimable.length, ...(queued !== "" && { qualifier: `+${queued}` }) },
    building: { count: building.length, ...(minutesUsed.length > 0 && { qualifier: `avg ${Math.round(minutesUsed.reduce((a, b) => a + b, 0) / minutesUsed.length)} min` }) },
    gate: { count: gate.length, ...(maxGates !== undefined && { qualifier: `gates ${held} of ${maxGates}` }) },
    merge: { count: merge.length, ...oldest(now, built, ageText) },
  };
}

export function issueOf(card: FlowCard, projects: Project[]): { issue: IssueKey; url?: string } | undefined {
  if (card.issue !== undefined) return { issue: card.issue, url: card.issueUrl };
  if (card.kind !== "manual") return undefined;
  const found = branchIssue(card.workspaces[0]?.workspace.branch ?? "");
  if (found === undefined) return undefined;
  const repo = githubRepo(projects.find((p) => p.id === card.project)?.repo ?? "");
  return { issue: found, url: repo && issueUrl({ ...repo, issue: found }) };
}
