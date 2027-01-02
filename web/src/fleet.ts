import { limitsInEffect } from "./machineLimits";
import type { AnyRecord, Capabilities, CliUpdate, FactoryStatus, HeldUp, HostSession, IssueKey, MachineStatus, ManualWorkspace, RunParts, MachineHeld, ProjectFactory, Briefs, Limits, MachineSample, SessionState, SharedSettings, Step, TerminalState, UiMessage } from "./api";
import type { AccountRecord, Provider, ReviewSession } from "./generated/wire";
import { followCliRuns } from "./cliRuns";
import { STUCK_AFTER_SECONDS } from "./generated/limits";
import { atBuildingStep, gateWorkspace, inReview, issueUrl, parseRun, runParts, runWorkspace, shadowWorkspace, workspaceName } from "./factory";
import { busy, needsYou, sessionEnded, sessionLabel, sessionGlyph, terminalLabel, terminalGlyph, urgency, type Glyph } from "./labels";
import { modelName } from "./modelName";

export interface FleetState {
  records: AnyRecord[];
  settings: SharedSettings;
  synced: boolean;
  online?: string[];
  factory?: Record<string, FactoryStatus>;
  held: Record<string, MachineHeld>;
  capabilities: Record<string, Capabilities>;
  status?: Record<string, MachineStatus>;
  acting?: string;
  hostSessions?: HostSession[];
  hostWorkspaces?: ManualWorkspace[];
  hostsWithheld?: boolean;
  accounts?: AccountRecord[];
  protocols?: Record<string, number>;
  protocol?: number;
}

export const emptyState: FleetState = {
  records: [],
  settings: { seq: 0, machines: [], priority: [], projects: [], limits: {}, stamps: {}, seen: {}, overwritten: {}, numbered: {} },
  synced: false,
  held: {},
  capabilities: {},
};

export const recordKey = (record: AnyRecord) => (record.kind === "machine_sample" ? `sample:${record.owner}` : `${record.kind}:${record.body.id}`);

const recordIndexCache = new WeakMap<AnyRecord[], Map<string, number>>();

function recordIndex(records: AnyRecord[]): Map<string, number> {
  const cached = recordIndexCache.get(records);
  if (cached) return cached;
  const map = new Map<string, number>();
  for (let i = 0; i < records.length; i += 1) {
    map.set(recordKey(records[i]), i);
  }
  recordIndexCache.set(records, map);
  return map;
}

export const supersedes = (next: { owner: string; version: number }, held: { owner: string; version: number }): boolean => next.owner === held.owner && next.version > held.version;

export function apply(state: FleetState, message: UiMessage): FleetState {
  switch (message.type) {
    case "state":
      return {
        records: message.records,
        settings: message.settings,
        synced: true,
        online: message.online,
        factory: {},
        held: message.held ?? {},
        capabilities: message.capabilities ?? {},
        status: message.status,
        acting: message.acting,
        accounts: message.accounts,
        protocols: message.protocols,
        protocol: message.protocol,
        hostsWithheld: message.hosts_withheld,
        ...(message.hosts_withheld && { hostSessions: state.hostSessions, hostWorkspaces: state.hostWorkspaces }),
      };
    case "held":
      followCliRuns(state.held[message.machine], message.held);
      return { ...state, held: { ...state.held, [message.machine]: message.held } };
    case "factory_status":
      return { ...state, factory: { ...state.factory, [message.status.project]: message.status } };
    case "host_records":
      return { ...state, hostSessions: message.sessions, hostWorkspaces: message.workspaces, hostsWithheld: undefined };
    case "settings":
      return { ...state, settings: message.settings, acting: message.acting ?? state.acting };
    case "record":
      return applyRecords(state, [message.record]);
    default:
      return state;
  }
}

function applyRecords(state: FleetState, incoming: AnyRecord[]): FleetState {
  const index = recordIndex(state.records);
  let records: AnyRecord[] | undefined;
  let grown: Map<string, number> | undefined;
  for (const next of incoming) {
    const nextKey = recordKey(next);
    const at = (grown ?? index).get(nextKey);
    if (at !== undefined && !supersedes(next, (records ?? state.records)[at])) continue;
    records ??= state.records.slice();
    if (at === undefined) {
      grown ??= new Map(index);
      grown.set(nextKey, records.length);
      records.push(next);
    } else {
      records[at] = next;
    }
  }
  if (!records) return state;
  recordIndexCache.set(records, grown ?? index);
  return { ...state, records };
}

export function applyBatch(state: FleetState, messages: UiMessage[]): FleetState {
  let current = state;
  let run: AnyRecord[] = [];
  const settle = () => {
    if (run.length === 0) return;
    current = applyRecords(current, run);
    run = [];
  };
  for (const message of messages) {
    if (message.type === "record") {
      run.push(message.record);
      continue;
    }
    settle();
    current = apply(current, message);
  }
  settle();
  return current;
}

export function terminalRunning(state: FleetState, id: string): boolean | undefined {
  if (!state.synced) return undefined;
  if (state.records.some((r) => r.kind === "terminal" && r.body.id === id && !r.deleted)) {
    return state.records.some((r) => r.kind === "terminal" && r.body.id === id && !r.deleted && r.body.state === "running");
  }
  const relay = newestHostSession(state.hostSessions, id);
  if (relay) return !sessionEnded(relay.state);
  return false;
}

export const relayOwner = (session: HostSession, machines: MachineView[]): MachineView | undefined => machines.find((m) => m.id === session.owner);

export const stateOn = (state: SessionState, machine: MachineView | undefined): SessionState => (machine?.status === "offline" ? "unreachable" : state);

export const relayState = (session: HostSession, machines: MachineView[]): SessionState => stateOn(session.state, relayOwner(session, machines));

export function newestHostSessions(sessions: HostSession[] | undefined): HostSession[] {
  const newest = new Map<string, HostSession>();
  for (const s of sessions ?? []) {
    const had = newest.get(s.session);
    if (!had || s.generation > had.generation) newest.set(s.session, s);
  }
  return [...newest.values()];
}

function newestHostSession(sessions: HostSession[] | undefined, id: string): HostSession | undefined {
  return newestHostSessions(sessions).find((s) => s.session === id);
}

export interface SessionView {
  id: string;
  provider?: Provider;
  model: string;
  ranModel?: string;
  name: string;
  state: SessionState;
  terminal: string;
  title?: string;
  named?: string;
  now?: Step;
  said?: string;
  since?: number;
}
export type ReviewerView = SessionView & { review: ReviewSession };
export interface ShellView {
  id: string;
  name: string;
  state: TerminalState;
  exitCode: number | null;
}
export interface EndedSession {
  model: string;
  state: SessionState;
  named?: string;
  since?: number;
}

export const providerOf = (s: { provider?: Provider }): { provider?: Provider } => (s.provider ? { provider: s.provider } : {});

const ranOf = (s: { ran_model?: string }): { ranModel?: string } => (s.ran_model ? { ranModel: s.ran_model } : {});

function endedOf(s: { name?: string | null; model: string; ran_model?: string; provider?: Provider; state: SessionState; since?: number | null } | undefined): { ended?: EndedSession } {
  return s ? { ended: { model: modelName(s), state: s.state, ...(s.name && { named: s.name }), ...(s.since == null ? {} : { since: s.since }) } } : {};
}

export const SETTLED_FOR = 7 * 24 * 60 * 60 * 1000;

export interface SettledSession {
  id: string;
  terminal: string;
  provider?: Provider;
  model: string;
  ranModel?: string;
  name: string;
  workspace: string;
  workspaceId: string;
  archived?: true;
  review?: true;
  state: SessionState;
  since?: number;
  run?: string;
  project?: string;
  replaced?: string;
  stuck?: string;
}

export type SettledRecord = SettledSession & { owner: string; version: number };

const approved = (held: HeldUp): boolean => held.approved_at != null;

export const canResume = (held: HeldUp): boolean => held.kind === "stuck" && held.sessions.length > 0 && approved(held) && (held.retryable || held.code === undefined);

const canRetry = (held: HeldUp): boolean => held.retryable && approved(held);

export function stuckBuildText(held: HeldUp): string {
  if (canResume(held)) return canRetry(held) ? "Stuck. Resume it, or retry for a fresh run." : "Stuck. Resume it.";
  return canRetry(held) ? "Stuck. Retry for a fresh run." : "Stuck. Set factory:ready to start a fresh run.";
}

export const RUN_ENDED = "Ended. It resumes through its run.";

export const settledUntil = (session: Pick<SettledSession, "state" | "since">): number | undefined =>
  sessionEnded(session.state) && session.since !== undefined ? session.since + SETTLED_FOR : undefined;

export function settledIn(machines: MachineView[], id: string): { machine: MachineView; session: SettledSession } | undefined {
  for (const machine of machines) {
    const session = machine.settled?.find((s) => s.id === id);
    if (session) return { machine, session };
  }
  return undefined;
}

export const resumesHere = (session: Pick<SettledSession, "id" | "run">, unreachable: boolean, resuming: ReadonlyMap<string, string>): boolean =>
  !unreachable && session.run === undefined && !resuming.has(session.id);

function replacedRun(body: { run?: string; resumed_from?: string }): string | undefined {
  const parts = body.run && body.resumed_from ? parseRun(body.run) : undefined;
  return parts && parts.attempt > 1 ? `${parts.owner}__${parts.repo}__${parts.issue}__${parts.attempt - 1}` : undefined;
}

export function stuckBuild(records: AnyRecord[], statuses: Record<string, FactoryStatus> | undefined, terminal: string): HeldUp | undefined {
  const session = records.find((r) => r.kind === "session" && !r.deleted && r.body.terminal === terminal);
  if (session?.kind !== "session" || !session.body.run) return undefined;
  const held = Object.values(statuses ?? {}).flatMap((s) => s.held_up).filter((h) => h.kind === "stuck");
  const replaced = replacedRun(session.body);
  return held.find((h) => h.run === session.body.run) ?? held.find((h) => h.run === replaced);
}

export const buildRecorded = (records: AnyRecord[], run: string): boolean =>
  records.some((r) => r.kind === "session" && !r.deleted && r.body.conversation != null && (r.body.run === run || replacedRun(r.body) === run));

const settledCache = new WeakMap<AnyRecord[], SettledRecord[]>();

function allSettled(records: AnyRecord[]): SettledRecord[] {
  const cached = settledCache.get(records);
  if (cached) return cached;
  const closed = new Set<string>();
  const workspaces = new Map<string, { name: string; deleted: boolean; project: string }>();
  for (const r of records) {
    if (r.kind === "terminal" && r.deleted) closed.add(r.body.id);
    if (r.kind === "workspace") workspaces.set(r.body.id, { name: workspaceName(r.body), deleted: r.deleted, project: r.body.project });
  }
  const found: SettledRecord[] = [];
  for (const r of records) {
    if (r.kind !== "session" || r.deleted || !r.body.conversation || !closed.has(r.body.terminal)) continue;
    const place = workspaces.get(r.body.workspace);
    const workspace = place?.name ?? r.body.workspace;
    const replaced = replacedRun(r.body);
    found.push({
      id: r.body.id,
      terminal: r.body.terminal,
      model: modelName(r.body),
      ...providerOf(r.body),
      ...ranOf(r.body),
      name: r.body.name || workspace,
      workspace,
      workspaceId: r.body.workspace,
      ...(place?.deleted ? { archived: true as const } : {}),
      ...(r.body.review ? { review: true as const } : {}),
      state: r.body.state,
      ...(r.body.since == null ? {} : { since: r.body.since }),
      ...(r.body.run ? { run: r.body.run, ...(place ? { project: place.project } : {}), ...(replaced ? { replaced } : {}) } : {}),
      owner: r.owner,
      version: r.version,
    });
  }
  settledCache.set(records, found);
  return found;
}

export function settledSessions(records: AnyRecord[], now: number): SettledRecord[] {
  return allSettled(records).filter((s) => {
    const until = settledUntil(s);
    return until === undefined || now < until;
  });
}

const settledView = ({ id, terminal, provider, model, ranModel, name, workspace, workspaceId, archived, state, since, run, project, replaced }: SettledRecord): SettledSession => ({ id, terminal, ...providerOf({ provider }), model, ...(ranModel ? { ranModel } : {}), name, workspace, workspaceId, ...(archived ? { archived } : {}), state, ...(since === undefined ? {} : { since }), ...(run ? { run } : {}), ...(project === undefined ? {} : { project }), ...(replaced ? { replaced } : {}) });

export interface WorkspaceView {
  id: string;
  name: string;
  branch: string | null;
  base: string;
  project: string;
  projectId: string;
  sessions: SessionView[];
  shells: ShellView[];
  reviewers?: ReviewerView[];
  setup?: string | null;
  ended?: EndedSession;
  factory?: FactoryRun;
  statusUnknown?: true;
}
export function workspaceIn(machines: MachineView[], id: string): { machine: MachineView; workspace: WorkspaceView } | undefined {
  for (const machine of machines) {
    const workspace = machine.workspaces.find((w) => w.id === id);
    if (workspace) return { machine, workspace };
  }
  return undefined;
}

export interface MachineView {
  id: string;
  name: string;
  listed: boolean;
  address?: string;
  limits?: Limits;
  ownLimits?: Limits;
  paused?: boolean;
  rank?: number;
  acting?: boolean;
  status: MachineStatus;
  sample: SampleFacts | null;
  workspaces: WorkspaceView[];
  settled?: SettledSession[];
}

export type SampleFacts = Pick<MachineSample, "version" | "update_ready" | "update_refused">;

export const sampleFacts = ({ version, update_ready, update_refused }: MachineSample): SampleFacts => ({ version, update_ready, update_refused });

export const offlineNamed = (name: string, offline: boolean): string => (offline ? `${name} (offline)` : name);

export const offlineCount = (machines: readonly Pick<MachineView, "status">[]): number => machines.filter((m) => m.status === "offline").length;

export const rankedMachines = <M extends Pick<MachineView, "rank">>(machines: readonly M[]): M[] => machines.filter((m) => m.rank !== undefined).sort((a, b) => a.rank! - b.rank!);

export const inCoordinatorOrder = <M extends Pick<MachineView, "rank">>(machines: readonly M[]): M[] => [...rankedMachines(machines), ...machines.filter((m) => m.rank === undefined)];

export const waitingReleases = (machines: readonly MachineView[]): { machine: MachineView; tag: string }[] =>
  machines.flatMap((m) => (m.listed && m.sample?.update_ready ? [{ machine: m, tag: m.sample.update_ready }] : []));

export const waitingCliUpdates = (machines: readonly MachineView[], held: Record<string, MachineHeld>): { machine: MachineView; update: CliUpdate }[] =>
  machines.flatMap((m) => (m.listed ? (held[m.id]?.cli_updates ?? []).filter((u) => u.provider !== "unknown").map((update) => ({ machine: m, update })) : []));

export const sameFacts = (a: SampleFacts, b: SampleFacts): boolean => a.version === b.version && a.update_ready === b.update_ready && a.update_refused === b.update_refused;

export type HeldSample = { version: number; body: MachineSample };

export type LatestSamples = Record<string, HeldSample>;

export const newerSample = (held: { version: number } | undefined, next: { version: number }): boolean => !held || next.version > held.version;

export type LiveMachine = Omit<MachineView, "sample"> & { sample: MachineSample | null };

function newestSamples(records: AnyRecord[], latest: LatestSamples = {}): Map<string, HeldSample> {
  const newest = new Map<string, HeldSample>();
  for (const r of records) {
    if (r.kind === "machine_sample" && newerSample(newest.get(r.owner), r)) newest.set(r.owner, r);
  }
  for (const [owner, s] of Object.entries(latest)) {
    if (newerSample(newest.get(owner), s)) newest.set(owner, s);
  }
  return newest;
}

export function liveMachines(machines: MachineView[], records: AnyRecord[], latest: LatestSamples = {}): LiveMachine[] {
  const newest = newestSamples(records, latest);
  return machines.map((m) => ({ ...m, sample: newest.get(m.id)?.body ?? null }));
}

export const machineName =
  (machines: MachineView[], settings: SharedSettings) =>
  (id: string): string =>
    machines.find((m) => m.id === id)?.name ?? settings.machines.find((m) => m.id === id)?.name ?? id;

export function coordinatorOrder(priority: string[], listed: string[]): string[] {
  const held = new Set(listed);
  const first = priority.filter((id, i) => held.has(id) && priority.indexOf(id) === i);
  const rest = listed.filter((id) => !first.includes(id)).sort();
  return [...first, ...rest];
}

function actingMachine(priority: string[], online: string[]): string | undefined {
  return priority.find((id) => online.includes(id)) ?? [...online].sort()[0] ?? priority[0];
}

export const CHECKER = "checker";

export const reviewerName = ({ persona, panel }: Pick<ReviewSession, "persona" | "panel">): string => (persona === CHECKER ? "Checker" : (panel?.find((p) => p.id === persona)?.name ?? persona));

export function fleet(
  records: AnyRecord[],
  settings: SharedSettings,
  briefs: Briefs = {},
  online?: string[],
  here?: string,
  daemon: { status?: Record<string, MachineStatus>; acting?: string; now?: number } = {},
): MachineView[] {
  const machineNames = new Map<string, string>();
  const machineAddresses = new Map<string, string>();
  const listed: string[] = [];
  for (const m of settings.machines) {
    listed.push(m.id);
    machineNames.set(m.id, m.name);
    machineAddresses.set(m.id, m.address);
  }
  const projectNames = new Map<string, string>();
  for (const p of settings.projects) projectNames.set(p.id, p.name);

  const otherSet = new Set<string>();
  const samplesByOwner = new Map<string, HeldSample>();
  const closed = new Set<string>();
  const opened = new Map<string, number>();
  const liveSessions: { id: string; workspace: string; provider?: Provider; model: string; ran_model?: string; state: SessionState; terminal: string; name?: string | null; since?: number | null; conversation?: string; run?: string; review?: ReviewSession; version: number }[] = [];
  const liveTerminals: { workspace: string; view: Omit<ShellView, "name"> }[] = [];
  const workspacesByOwner = new Map<string, { id: string; name: string; branch: string | null; base: string; project: string; projectId: string; setup: string | null }[]>();

  for (const r of records) {
    switch (r.kind) {
      case "machine_sample": {
        if (!machineNames.has(r.owner)) otherSet.add(r.owner);
        if (newerSample(samplesByOwner.get(r.owner), r)) samplesByOwner.set(r.owner, r);
        break;
      }
      case "session": {
        if (!r.deleted) liveSessions.push({ ...r.body, version: r.version });
        break;
      }
      case "terminal": {
        if (r.deleted) {
          closed.add(r.body.id);
        } else {
          opened.set(r.body.id, r.version);
          liveTerminals.push({
            workspace: r.body.workspace,
            view: { id: r.body.id, state: r.body.state, exitCode: r.body.exit_code },
          });
        }
        break;
      }
      case "workspace": {
        if (!r.deleted) {
          if (r.owner === here && !machineNames.has(here)) otherSet.add(here);
          let list = workspacesByOwner.get(r.owner);
          if (!list) {
            list = [];
            workspacesByOwner.set(r.owner, list);
          }
          list.push({
            id: r.body.id,
            name: workspaceName(r.body),
            branch: r.body.branch === "" ? null : r.body.branch,
            base: r.body.base,
            project: projectNames.get(r.body.project) ?? r.body.project,
            projectId: r.body.project,
            setup: r.body.setup ?? null,
          });
        }
        break;
      }
    }
  }

  const referenced = new Set<string>();
  const sessionsByWorkspace = new Map<string, typeof liveSessions>();
  const reviewersIn = new Map<string, ((typeof liveSessions)[number] & { review: ReviewSession })[]>();
  const endedIn = new Map<string, (typeof liveSessions)[number]>();
  for (const s of liveSessions) {
    if (closed.has(s.terminal)) {
      if (s.review || (s.conversation && s.run === undefined)) continue;
      const newest = endedIn.get(s.workspace);
      if (!newest || s.version > newest.version) endedIn.set(s.workspace, s);
      continue;
    }
    referenced.add(s.terminal);
    if (s.review) {
      const { review } = s;
      reviewersIn.set(s.workspace, [...(reviewersIn.get(s.workspace) ?? []), { ...s, review }]);
      continue;
    }
    let list = sessionsByWorkspace.get(s.workspace);
    if (!list) {
      list = [];
      sessionsByWorkspace.set(s.workspace, list);
    }
    list.push(s);
  }

  const shellsOf = new Map<string, Omit<ShellView, "name">[]>();
  for (const t of liveTerminals) {
    if (referenced.has(t.view.id)) continue;
    let shells = shellsOf.get(t.workspace);
    if (!shells) {
      shells = [];
      shellsOf.set(t.workspace, shells);
    }
    shells.push(t.view);
  }

  const byOpening = <T>(list: T[], terminal: (t: T) => string) =>
    [...list].sort((a, b) => (opened.get(terminal(a)) ?? Infinity) - (opened.get(terminal(b)) ?? Infinity));

  const onlineSet = online ? new Set(online) : undefined;
  const sampleOf = (id: string): SampleFacts | null => {
    const held = samplesByOwner.get(id);
    return held ? sampleFacts(held.body) : null;
  };
  const others = [...otherSet].sort();
  const ranks = new Map(coordinatorOrder(settings.priority, listed).map((id, i) => [id, i]));
  const acting = daemon.acting ?? (online ? actingMachine(settings.priority, online) : undefined);
  const shown = (id: string) => !(settings.machines.length > 0 && !machineNames.has(id) && id !== here);
  const now = daemon.now ?? Date.now();
  const settledBy = new Map<string, SettledRecord[]>();
  for (const s of settledSessions(records, now)) {
    if (s.review || !sessionEnded(s.state)) continue;
    const list = settledBy.get(s.owner) ?? [];
    list.push(s);
    settledBy.set(s.owner, list);
  }
  return [...listed, ...others].map((id) => ({
    id,
    name: machineNames.get(id) ?? shortId(id),
    listed: machineNames.has(id),
    address: machineAddresses.get(id),
    limits: limitsInEffect(settings.limits[id], settings.fleet_limits),
    ownLimits: settings.limits[id],
    paused: settings.paused?.includes(id) || undefined,
    rank: ranks.get(id),
    acting: acting === undefined ? undefined : id === acting,
    status: daemon.status?.[id] ?? (onlineSet ? (onlineSet.has(id) ? "online" : "offline") : "unknown"),
    sample: sampleOf(id),
    settled: (shown(id) ? (settledBy.get(id) ?? []) : []).sort((a, b) => b.version - a.version).map(settledView),
    workspaces: (shown(id) ? (workspacesByOwner.get(id) ?? []) : []).map((w) => {
      const mine = byOpening(sessionsByWorkspace.get(w.id) ?? [], (s) => s.terminal);
      const sessionNames = numbered(mine.map(modelName));
      const shells = byOpening(shellsOf.get(w.id) ?? [], (t) => t.id);
      const shellNames = numbered(shells.map((t) => shellWord(w, t.id)));
      const viewed = (s: (typeof liveSessions)[number], name: string): SessionView => ({
        id: s.id,
        model: modelName(s),
        ...providerOf(s),
        ...ranOf(s),
        name,
        state: s.state,
        terminal: s.terminal,
        title: s.name || (briefs[s.id]?.title ?? undefined),
        ...(s.name && { named: s.name }),
        now: briefs[s.id]?.now ?? undefined,
        said: briefs[s.id]?.said,
        since: s.since ?? undefined,
      });
      const reviewers = byOpening(reviewersIn.get(w.id) ?? [], (s) => s.terminal).map((s) => ({ ...viewed(s, reviewerName(s.review)), review: s.review }));
      return {
        ...w,
        sessions: mine.map((s, i) => viewed(s, sessionNames[i])),
        shells: shells.map((t, i) => ({ ...t, name: shellNames[i] })),
        ...(reviewers.length > 0 && { reviewers }),
        ...endedOf(endedIn.get(w.id)),
      };
    }),
  }));
}

export interface FactoryRun {
  run: string;
  issue?: IssueKey;
  url?: string;
  title?: string;
  held?: HeldUp["kind"];
  heldSince?: number;
  reason?: string;
  step?: string;
  gateTries?: number;
  gating?: boolean;
  prUrl?: string;
  gate?: true;
  unlisted?: true;
}

export const QUIET = quietText(STUCK_AFTER_SECONDS);

export function quietText(seconds: number): string {
  return `Quiet ${Math.floor(seconds / 60)}+ min`;
}

export function factoryRuns(statuses: Record<string, FactoryStatus> | undefined): (workspace: WorkspaceView) => FactoryRun | undefined {
  const named = new Map<string, FactoryRun>();
  const live = new Map<string, FactoryRun>();
  for (const status of Object.values(statuses ?? {})) {
    const runs: { workspaces: string[]; parts?: RunParts; stands: Omit<FactoryRun, "issue" | "url"> }[] = [
      ...status.runs.map((r) => ({ workspaces: r.workspaces, parts: runParts(r), stands: { run: r.run, ...(r.title && { title: r.title }), step: r.step, ...(r.gate_retries_used > 0 && { gateTries: r.gate_retries_used }), ...(r.gating && { gating: true }), ...(r.pr_url && { prUrl: r.pr_url }) } })),
      ...status.held_up.map((h) => ({ workspaces: h.workspaces ?? [], parts: runParts(h), stands: { run: h.run, ...(h.title && { title: h.title }), held: h.kind, ...(h.held_since !== undefined && { heldSince: h.held_since }), reason: h.reason, ...(h.pr_url && { prUrl: h.pr_url }) } })),
    ];
    for (const { workspaces, parts, stands } of runs) {
      const url = parts && issueUrl(parts);
      const mark: FactoryRun = { ...stands, ...(parts && { issue: parts.issue }), ...(url && { url }) };
      for (const workspace of workspaces) named.set(`${status.project}/${workspace}`, mark);
      if (parts && !stands.held) live.set(`${status.project}/${runWorkspace(parts)}`, { ...mark, unlisted: true });
    }
  }
  return (workspace) => {
    const shadow = shadowWorkspace(workspace.name);
    if (shadow) return live.get(`${workspace.projectId}/${shadow.run}`);
    const listed = named.get(`${workspace.projectId}/${workspace.id}`);
    if (listed) return !listed.held && gateWorkspace(workspace.name) ? { ...listed, gate: true } : listed;
    const gated = gateWorkspace(workspace.name);
    const run = gated && live.get(`${workspace.projectId}/${gated.run}`);
    return run && { ...run, gate: true };
  };
}

const shellWord = (workspace: Pick<WorkspaceView, "name" | "setup">, terminal: string): string => (gateWorkspace(workspace.name) ? "gate" : terminal === workspace.setup ? "setup" : "shell");

export const gateUnsaid = (run: FactoryRun): boolean => atBuildingStep(run) && !run.gating && run.prUrl === undefined;

export const tendedByFactory = (run: FactoryRun | undefined): boolean => run !== undefined && !run.held;

export const builtByFactory = (run: FactoryRun | undefined): boolean => tendedByFactory(run) && !run?.unlisted;

export const factoryLetsGo = (workspace: WorkspaceView): boolean => !builtByFactory(workspace.factory) && !workspace.statusUnknown;

export const needsYouIn = (glyph: Glyph, run: FactoryRun | undefined): boolean => needsYou.includes(glyph) && !tendedByFactory(run);

export type BuildSessionHeld = "stuck" | "unknown" | "gone";

export function buildSessionHeld(statuses: Record<string, FactoryStatus> | undefined): (run: string, project: string | undefined) => BuildSessionHeld {
  const stuck = new Set(Object.values(statuses ?? {}).flatMap((status) => status.held_up.filter((h) => h.kind === "stuck").map((h) => h.run)));
  return (run, project) => {
    if (stuck.has(run)) return "stuck";
    return project !== undefined && statuses?.[project] !== undefined ? "gone" : "unknown";
  };
}

export function buildSessionLetGo(statuses: Record<string, FactoryStatus> | undefined): (s: Pick<SettledSession, "run" | "project" | "replaced">) => boolean {
  const held = buildSessionHeld(statuses);
  return ({ run, project, replaced }) => run !== undefined && held(run, project) === "gone" && (replaced === undefined || held(replaced, project) === "gone");
}

function listedSettled(machines: MachineView[], statuses: Record<string, FactoryStatus> | undefined): MachineView[] {
  if (!machines.some((m) => m.settled?.some((s) => s.run !== undefined))) return machines;
  const held = buildSessionHeld(statuses);
  const letGo = buildSessionLetGo(statuses);
  const texts = new Map(Object.values(statuses ?? {}).flatMap((status) => status.held_up.map((h) => [h.run, stuckBuildText(h)] as const)));
  const marked = ({ replaced, ...s }: SettledSession): SettledSession => {
    const run = [s.run, replaced].find((of) => of !== undefined && held(of, s.project) === "stuck");
    return run === undefined ? s : { ...s, run, stuck: texts.get(run) };
  };
  return machines.map((machine) => (machine.settled ? { ...machine, settled: machine.settled.filter((s) => !letGo(s)).map(marked) } : machine));
}

export function withFactory(all: MachineView[], statuses: Record<string, FactoryStatus> | undefined, factories: Record<string, ProjectFactory> = {}): MachineView[] {
  const machines = listedSettled(all, statuses);
  if (!statuses) return machines;
  const runOf = factoryRuns(statuses);
  const marked = machines.map((machine) => ({
    ...machine,
    workspaces: machine.workspaces.map((workspace) => {
      const factory = runOf(workspace);
      if (factory) return { ...workspace, factory };
      return workspace.projectId in statuses || !factories[workspace.projectId]?.on ? workspace : { ...workspace, statusUnknown: true as const };
    }),
  }));
  const reachable = marked.filter((m) => m.status !== "offline").flatMap((m) => m.workspaces);
  const gated = new Set(reachable.flatMap((w) => (w.factory && gateWorkspace(w.name) && gateUnsaid(w.factory) ? [w.factory.run] : [])));
  if (gated.size === 0) return marked;
  const atGate = (run: FactoryRun) => (gateUnsaid(run) && gated.has(run.run) ? { ...run, gating: true } : run);
  return marked.map((machine) => ({ ...machine, workspaces: machine.workspaces.map((w) => (w.factory ? { ...w, factory: atGate(w.factory) } : w)) }));
}

export function branchOf(workspace: { branch: string | null; base?: string }): string {
  return workspace.branch ?? (workspace.base ?? "").slice(0, 7);
}

export interface Located {
  machine: MachineView;
  workspace: WorkspaceView;
  session?: string;
  relay?: true;
  name: string;
  title?: string;
  label: string;
  fullLabel: string;
  glyph: Glyph;
}

const locatedCache = new WeakMap<MachineView[], Map<string, Located>>();

function locatedMap(machines: MachineView[]): Map<string, Located> {
  const cached = locatedCache.get(machines);
  if (cached) return cached;
  const map = new Map<string, Located>();
  for (const machine of machines) {
    for (const workspace of machine.workspaces) {
      for (const row of rows(workspace)) {
        if (!map.has(row.terminal)) {
          map.set(row.terminal, {
            machine,
            workspace,
            session: row.session,
            name: row.name,
            title: row.title,
            label: row.label,
            fullLabel: row.fullLabel,
            glyph: row.glyph,
          });
        }
      }
      for (const s of workspace.reviewers ?? []) {
        const label = sessionLabel[s.state];
        map.set(s.terminal, { machine, workspace, session: s.id, name: s.name, title: s.title, label, fullLabel: label, glyph: sessionGlyph[s.state] });
      }
    }
  }
  locatedCache.set(machines, map);
  return map;
}

export function locate(machines: MachineView[], id: string, sessions?: HostSession[], manual?: ManualWorkspace[], records?: AnyRecord[]): Located | undefined {
  const direct = locatedMap(machines).get(id);
  if (direct) return direct;
  const relay = newestHostSession(sessions, id);
  const owner = relay && machines.find((m) => m.id === relay.owner);
  if (!relay || !owner) return locateDirector(machines, id, records);
  const known = owner.workspaces.find((w) => w.id === relay.workspace);
  const made = manual?.find((w) => w.workspace === relay.workspace);
  const workspace: WorkspaceView = known ?? { id: relay.workspace, name: made?.name ?? relay.workspace, branch: made?.branch ?? null, base: "", project: made?.project ?? relay.project, projectId: relay.project, sessions: [], shells: [] };
  const label = sessionLabel[relay.state];
  return { machine: owner, workspace, session: relay.session, relay: true, name: workspace.name, label, fullLabel: label, glyph: sessionGlyph[relay.state] };
}

function locateDirector(machines: MachineView[], id: string, records: AnyRecord[] | undefined): Located | undefined {
  for (const record of records ?? []) {
    if (record.kind !== "session" || record.deleted || record.body.terminal !== id || !record.body.director_thread) continue;
    const machine = machines.find((m) => m.id === record.owner);
    if (!machine) continue;
    const workspace: WorkspaceView = { id: record.body.workspace, name: "Director", branch: null, base: "", project: "Fleet", projectId: "", sessions: [], shells: [] };
    const label = sessionLabel[record.body.state];
    return { machine, workspace, session: record.body.id, relay: true, name: workspace.name, label, fullLabel: label, glyph: sessionGlyph[record.body.state] };
  }
  return undefined;
}

export function numbered(names: string[]): string[] {
  const totals = new Map<string, number>();
  for (const name of names) totals.set(name, (totals.get(name) ?? 0) + 1);
  const seen = new Map<string, number>();
  return names.map((name) => {
    if ((totals.get(name) ?? 0) <= 1) return name;
    const n = (seen.get(name) ?? 0) + 1;
    seen.set(name, n);
    return `${name} ${n}`;
  });
}

export interface Row {
  terminal: string;
  session?: string;
  ranModel?: string;
  name: string;
  title?: string;
  now?: Step;
  said?: string;
  label: string;
  since?: number;
  fullLabel: string;
  stated?: string;
  glyph: Glyph;
}

const rests: Glyph[] = ["ready", "done"];

const atRest = (glyph: Glyph): boolean => glyph === "done" || glyph === "failed" || glyph === "ready";

const rowsCache = new WeakMap<WorkspaceView, Row[]>();

export function rows(workspace: WorkspaceView): Row[] {
  const cached = rowsCache.get(workspace);
  if (cached) return cached;
  const run = workspace.factory;
  const stage = run && runStage(run);
  const staged = (glyph: Glyph): boolean => !!run && !!stage && atRest(glyph);
  const told = (label: string, glyph: Glyph, owned: string): Pick<Row, "label" | "fullLabel" | "stated"> => {
    if (!run || !stage || !staged(glyph)) return { label, fullLabel: label };
    if (glyph === "ready" && run.held === undefined) return { label: stage.label, fullLabel: `${label} — ${stage.full}. ${owned}`, stated: `${label} — ${stage.full}` };
    return { label: stage.label, fullLabel: glyph === "failed" ? `${label} — ${stage.full}` : stage.full };
  };
  const built: Row[] = [
    ...workspace.sessions.map((s) => {
      const glyph = sessionGlyph[s.state];
      return { terminal: s.terminal, session: s.id, ...(s.ranModel ? { ranModel: s.ranModel } : {}), name: s.name, title: s.title, since: staged(glyph) ? undefined : s.since, now: busy.includes(glyph) ? s.now : undefined, said: rests.includes(glyph) ? s.said : undefined, ...told(sessionLabelIn(s.state, workspace.factory), glyph, "The factory runs this session and archives its workspace when the run moves on."), glyph };
    }),
    ...workspace.shells.map((t) => {
      const glyph = terminalGlyph(t.state, t.exitCode);
      return { terminal: t.id, name: t.name, ...told(terminalLabel(t.state, t.exitCode), glyph, `The factory archives this workspace, and this ${shellWord(workspace, t.id)} with it, when the run moves on.`), glyph };
    }),
  ];
  rowsCache.set(workspace, built);
  return built;
}

const LABEL_ROOM = 32;

function cut(text: string, room: number): string {
  if (text.length <= room) return text;
  const head = text.slice(0, room - 1);
  const space = head.lastIndexOf(" ");
  return `${(space > room / 2 ? head.slice(0, space) : head).trimEnd()}…`;
}

export function runStage(run: FactoryRun): { label: string; full: string } | undefined {
  if (run.held) {
    const kind = run.held === "stuck" ? "Stuck" : "Needs info";
    const why = run.reason?.trim() ?? "";
    if (!why) return { label: kind, full: kind };
    const head = `${kind} · `;
    return { label: head + cut(why.split("\n")[0].trim(), LABEL_ROOM - head.length), full: head + why };
  }
  if (!run.step) return undefined;
  const step = inReview(run) ? "Waiting for merge" : `${run.step.charAt(0).toUpperCase()}${run.step.slice(1).replaceAll("-", " ")}`;
  if (run.gating || run.gate) {
    const label = run.gating && run.gateTries && atBuildingStep(run) ? `Gate · attempt ${run.gateTries + 1}` : "Gate";
    return { label, full: label };
  }
  const label = run.gateTries && atBuildingStep(run) ? `${step} · gate attempt ${run.gateTries + 1}` : step;
  return { label, full: label };
}

export function sessionLabelIn(state: SessionState, run: FactoryRun | undefined): string {
  return tendedByFactory(run) && sessionGlyph[state] === "stuck" ? QUIET : sessionLabel[state];
}

export function needingRows(workspace: WorkspaceView, sorted: Row[] = byUrgency(rows(workspace))): Row[] {
  return sorted.filter((r) => needsYouIn(r.glyph, workspace.factory));
}

export function byUrgency(list: Row[]): Row[] {
  return [...list].sort((a, b) => urgency.indexOf(a.glyph) - urgency.indexOf(b.glyph));
}

export function shortId(id: string): string {
  return /^[0-9a-f]{8}-[0-9a-f]{4}-/i.test(id) ? id.slice(0, 8) : id;
}
