import type { AnyRecord, Capabilities, FactoryStatus, HeldUp, HostSession, MachineStatus, ManualWorkspace, RunParts, MachineHeld, ProjectFactory, Briefs, Limits, MachineSample, SessionState, SharedSettings, Step, TerminalState, UiMessage } from "./api";
import { STUCK_AFTER_SECONDS } from "./generated/limits";
import { gateWorkspace, issueUrl, runParts, runWorkspace } from "./factory";
import { busy, needsYou, sessionEnded, sessionLabel, sessionGlyph, terminalLabel, terminalGlyph, urgency, type Glyph } from "./labels";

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
}

export const emptyState: FleetState = {
  records: [],
  settings: { seq: 0, machines: [], priority: [], projects: [], limits: {}, stamps: {}, seen: {}, overwritten: {}, numbered: {} },
  synced: false,
  held: {},
  capabilities: {},
};

const key = (record: AnyRecord) => (record.kind === "machine_sample" ? `sample:${record.owner}` : `${record.kind}:${record.body.id}`);

const recordIndexCache = new WeakMap<AnyRecord[], Map<string, number>>();

function recordIndex(records: AnyRecord[]): Map<string, number> {
  const cached = recordIndexCache.get(records);
  if (cached) return cached;
  const map = new Map<string, number>();
  for (let i = 0; i < records.length; i += 1) {
    map.set(key(records[i]), i);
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
      };
    case "held":
      return { ...state, held: { ...state.held, [message.machine]: message.held } };
    case "factory_status":
      return { ...state, factory: { ...state.factory, [message.status.project]: message.status } };
    case "host_records":
      return { ...state, hostSessions: message.sessions, hostWorkspaces: message.workspaces };
    case "settings":
      return { ...state, settings: message.settings, acting: message.acting ?? state.acting };
    case "record": {
      const next = message.record;
      const nextKey = key(next);
      const index = recordIndex(state.records);
      const at = index.get(nextKey);
      if (at === undefined) {
        const records = [...state.records, next];
        const nextIndex = new Map(index);
        nextIndex.set(nextKey, records.length - 1);
        recordIndexCache.set(records, nextIndex);
        return { ...state, records };
      }
      if (!supersedes(next, state.records[at])) return state;
      const records = state.records.slice();
      records[at] = next;
      recordIndexCache.set(records, new Map(index));
      return { ...state, records };
    }
    default:
      return state;
  }
}

export function applyBatch(state: FleetState, messages: UiMessage[]): FleetState {
  if (messages.length === 0) return state;
  if (messages.length === 1) return apply(state, messages[0]);

  let current = state;
  let records: AnyRecord[] | undefined;
  let index: Map<string, number> | undefined;
  let held: Record<string, MachineHeld> | undefined;
  let factory: Record<string, FactoryStatus> | undefined;
  let settings = state.settings;
  let acting = state.acting;
  let hostSessions = state.hostSessions;
  let hostWorkspaces = state.hostWorkspaces;
  let changed = false;

  const resetTo = (next: FleetState) => {
    current = next;
    records = undefined;
    index = undefined;
    held = undefined;
    factory = undefined;
    settings = next.settings;
    acting = next.acting;
    hostSessions = next.hostSessions;
    hostWorkspaces = next.hostWorkspaces;
    changed = true;
  };

  for (const message of messages) {
    switch (message.type) {
      case "state":
        resetTo(apply(current, message));
        break;
      case "held":
        if (!held) held = { ...current.held };
        held[message.machine] = message.held;
        changed = true;
        break;
      case "factory_status":
        if (!factory) factory = { ...current.factory };
        factory[message.status.project] = message.status;
        changed = true;
        break;
      case "host_records":
        hostSessions = message.sessions;
        hostWorkspaces = message.workspaces;
        changed = true;
        break;
      case "settings":
        settings = message.settings;
        acting = message.acting ?? acting;
        changed = true;
        break;
      case "record": {
        const next = message.record;
        const nextKey = key(next);
        const activeRecords = records ?? current.records;
        const activeIndex = index ?? recordIndex(activeRecords);
        const at = activeIndex.get(nextKey);
        if (at === undefined) {
          if (!records) {
            records = current.records.slice();
            index = new Map(activeIndex);
          }
          index!.set(nextKey, records.length);
          records.push(next);
          changed = true;
        } else if (supersedes(next, activeRecords[at])) {
          if (!records) {
            records = current.records.slice();
            index = new Map(activeIndex);
          }
          records[at] = next;
          changed = true;
        }
        break;
      }
      default:
        break;
    }
  }

  if (!changed) return state;
  if (records && index) recordIndexCache.set(records, index);
  return {
    ...current,
    records: records ?? current.records,
    settings,
    acting,
    held: held ?? current.held,
    factory: factory ?? current.factory,
    hostSessions,
    hostWorkspaces,
  };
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
  model: string;
  name: string;
  state: SessionState;
  terminal: string;
  title?: string;
  now?: Step;
  said?: string;
  since?: number;
}
export interface ShellView {
  id: string;
  name: string;
  state: TerminalState;
  exitCode: number | null;
}
export interface EndedSession {
  model: string;
  state: SessionState;
  since?: number;
}

function endedOf(s: { model: string; state: SessionState; since?: number | null } | undefined): { ended?: EndedSession } {
  return s ? { ended: { model: s.model, state: s.state, ...(s.since == null ? {} : { since: s.since }) } } : {};
}

export interface WorkspaceView {
  id: string;
  name: string;
  branch: string | null;
  base: string;
  project: string;
  projectId: string;
  sessions: SessionView[];
  shells: ShellView[];
  ended?: EndedSession;
  factory?: FactoryRun;
  statusUnknown?: true;
}
export interface MachineView {
  id: string;
  name: string;
  listed: boolean;
  address?: string;
  limits?: Limits;
  rank?: number;
  acting?: boolean;
  status: MachineStatus;
  sample: MachineSample | null;
  workspaces: WorkspaceView[];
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

export function fleet(
  records: AnyRecord[],
  settings: SharedSettings,
  briefs: Briefs = {},
  online?: string[],
  here?: string,
  daemon: { status?: Record<string, MachineStatus>; acting?: string } = {},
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
  const samplesByOwner = new Map<string, { version: number; body: MachineSample }>();
  const closed = new Set<string>();
  const opened = new Map<string, number>();
  const liveSessions: { id: string; workspace: string; model: string; state: SessionState; terminal: string; name?: string | null; since?: number | null; version: number }[] = [];
  const liveTerminals: { workspace: string; view: Omit<ShellView, "name"> }[] = [];
  const workspacesByOwner = new Map<string, { id: string; name: string; branch: string | null; base: string; project: string; projectId: string }[]>();

  for (const r of records) {
    switch (r.kind) {
      case "machine_sample": {
        if (!machineNames.has(r.owner)) otherSet.add(r.owner);
        const prev = samplesByOwner.get(r.owner);
        if (!prev || r.version > prev.version) samplesByOwner.set(r.owner, r);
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
            name: r.body.name,
            branch: r.body.branch === "" ? null : r.body.branch,
            base: r.body.base,
            project: projectNames.get(r.body.project) ?? r.body.project,
            projectId: r.body.project,
          });
        }
        break;
      }
    }
  }

  const referenced = new Set<string>();
  const sessionsByWorkspace = new Map<string, typeof liveSessions>();
  const endedIn = new Map<string, (typeof liveSessions)[number]>();
  for (const s of liveSessions) {
    if (closed.has(s.terminal)) {
      const newest = endedIn.get(s.workspace);
      if (!newest || s.version > newest.version) endedIn.set(s.workspace, s);
      continue;
    }
    referenced.add(s.terminal);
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
  const others = [...otherSet].sort();
  const ranks = new Map(coordinatorOrder(settings.priority, listed).map((id, i) => [id, i]));
  const acting = daemon.acting ?? (online ? actingMachine(settings.priority, online) : undefined);
  return [...listed, ...others].map((id) => ({
    id,
    name: machineNames.get(id) ?? shortId(id),
    listed: machineNames.has(id),
    address: machineAddresses.get(id),
    limits: settings.limits[id],
    rank: ranks.get(id),
    acting: acting === undefined ? undefined : id === acting,
    status: daemon.status?.[id] ?? (onlineSet ? (onlineSet.has(id) ? "online" : "offline") : "unknown"),
    sample: samplesByOwner.get(id)?.body ?? null,
    workspaces: (settings.machines.length > 0 && !machineNames.has(id) && id !== here ? [] : (workspacesByOwner.get(id) ?? [])).map((w) => {
      const mine = byOpening(sessionsByWorkspace.get(w.id) ?? [], (s) => s.terminal);
      const sessionNames = numbered(mine.map((s) => s.model));
      const shells = byOpening(shellsOf.get(w.id) ?? [], (t) => t.id);
      const shellNames = numbered(shells.map(() => shellWord(w.name)));
      return {
        ...w,
        sessions: mine.map((s, i) => ({
          id: s.id,
          model: s.model,
          name: sessionNames[i],
          state: s.state,
          terminal: s.terminal,
          title: s.name || (briefs[s.id]?.title ?? undefined),
          now: briefs[s.id]?.now ?? undefined,
          said: briefs[s.id]?.said,
          since: s.since ?? undefined,
        })),
        shells: shells.map((t, i) => ({ ...t, name: shellNames[i] })),
        ...endedOf(endedIn.get(w.id)),
      };
    }),
  }));
}

export interface FactoryRun {
  run: string;
  issue?: number;
  url?: string;
  held?: HeldUp["kind"];
  reason?: string;
  step?: string;
  gateTries?: number;
  gating?: boolean;
  prUrl?: string;
  gate?: true;
}

export const QUIET = quietText(STUCK_AFTER_SECONDS);

export function quietText(seconds: number): string {
  return `Quiet ${Math.floor(seconds / 60)}+ min`;
}

export function factoryRuns(statuses: Record<string, FactoryStatus> | undefined): (workspace: WorkspaceView) => FactoryRun | undefined {
  const named = new Map<string, FactoryRun>();
  const gates = new Map<string, FactoryRun>();
  for (const status of Object.values(statuses ?? {})) {
    const runs: { workspaces: string[]; parts?: RunParts; stands: Omit<FactoryRun, "issue" | "url"> }[] = [
      ...status.runs.map((r) => ({ workspaces: r.workspaces, parts: runParts(r), stands: { run: r.run, step: r.step, ...(r.gate_retries_used > 0 && { gateTries: r.gate_retries_used }), ...(r.gating && { gating: true }), ...(r.pr_url && { prUrl: r.pr_url }) } })),
      ...status.held_up.map((h) => ({ workspaces: h.workspaces ?? [], parts: runParts(h), stands: { run: h.run, held: h.kind, reason: h.reason, ...(h.pr_url && { prUrl: h.pr_url }) } })),
    ];
    for (const { workspaces, parts, stands } of runs) {
      const mark: FactoryRun = { ...stands, ...(parts && { issue: parts.issue, url: issueUrl(parts) }) };
      for (const workspace of workspaces) named.set(`${status.project}/${workspace}`, mark);
      if (parts && !stands.held) gates.set(`${status.project}/${runWorkspace(parts)}`, { ...mark, gate: true });
    }
  }
  return (workspace) => {
    const listed = named.get(`${workspace.projectId}/${workspace.id}`);
    if (listed) return listed;
    const run = gateWorkspace(workspace.name)?.run;
    return run === undefined ? undefined : gates.get(`${workspace.projectId}/${run}`);
  };
}

const shellWord = (workspace: string): string => (gateWorkspace(workspace) ? "gate" : "shell");

const gateUnsaid = (run: FactoryRun): boolean => run.step === "building" && !run.gating && run.prUrl === undefined;

export const tendedByFactory = (run: FactoryRun | undefined): boolean => run !== undefined && !run.held;

export const builtByFactory = (run: FactoryRun | undefined): boolean => tendedByFactory(run) && !run?.gate;

export const factoryLetsGo = (workspace: WorkspaceView): boolean => !builtByFactory(workspace.factory) && !workspace.statusUnknown;

export const needsYouIn = (glyph: Glyph, run: FactoryRun | undefined): boolean => needsYou.includes(glyph) && !tendedByFactory(run);

export function withFactory(machines: MachineView[], statuses: Record<string, FactoryStatus> | undefined, factories: Record<string, ProjectFactory> = {}): MachineView[] {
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
    }
  }
  locatedCache.set(machines, map);
  return map;
}

export function locate(machines: MachineView[], id: string, sessions?: HostSession[], manual?: ManualWorkspace[]): Located | undefined {
  const direct = locatedMap(machines).get(id);
  if (direct) return direct;
  const relay = newestHostSession(sessions, id);
  const owner = relay && machines.find((m) => m.id === relay.owner);
  if (!relay || !owner) return undefined;
  const known = owner.workspaces.find((w) => w.id === relay.workspace);
  const made = manual?.find((w) => w.workspace === relay.workspace);
  const workspace: WorkspaceView = known ?? { id: relay.workspace, name: made?.name ?? relay.workspace, branch: made?.branch ?? null, base: "", project: made?.project ?? relay.project, projectId: relay.project, sessions: [], shells: [] };
  const label = sessionLabel[relay.state];
  return { machine: owner, workspace, session: relay.session, relay: true, name: workspace.name, label, fullLabel: label, glyph: sessionGlyph[relay.state] };
}

function numbered(names: string[]): string[] {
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
  name: string;
  title?: string;
  now?: Step;
  said?: string;
  label: string;
  since?: number;
  fullLabel: string;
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
  const told = (label: string, glyph: Glyph, owned: string): Pick<Row, "label" | "fullLabel"> => {
    if (!run || !stage || !staged(glyph)) return { label, fullLabel: label };
    const live = glyph === "ready" && run.held === undefined;
    const fullLabel = live ? `${label} — ${stage.full}. ${owned}` : glyph === "failed" ? `${label} — ${stage.full}` : stage.full;
    return { label: stage.label, fullLabel };
  };
  const built: Row[] = [
    ...workspace.sessions.map((s) => {
      const glyph = sessionGlyph[s.state];
      return { terminal: s.terminal, session: s.id, name: s.name, title: s.title, since: staged(glyph) ? undefined : s.since, now: busy.includes(glyph) ? s.now : undefined, said: rests.includes(glyph) ? s.said : undefined, ...told(sessionLabelIn(s.state, workspace.factory), glyph, "The factory runs this session and archives its workspace when the run moves on."), glyph };
    }),
    ...workspace.shells.map((t) => {
      const glyph = terminalGlyph(t.state, t.exitCode);
      return { terminal: t.id, name: t.name, ...told(terminalLabel(t.state, t.exitCode), glyph, `The factory archives this workspace, and this ${shellWord(workspace.name)} with it, when the run moves on.`), glyph };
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

const stepWords: Record<string, string> = { "pr-open": "Waiting for merge" };

export function runStage(run: FactoryRun): { label: string; full: string } | undefined {
  if (run.held) {
    const kind = run.held === "stuck" ? "Stuck" : "Needs info";
    const why = run.reason?.trim() ?? "";
    if (!why) return { label: kind, full: kind };
    const head = `${kind} · `;
    return { label: head + cut(why.split("\n")[0].trim(), LABEL_ROOM - head.length), full: head + why };
  }
  if (!run.step) return undefined;
  const step = stepWords[run.step] ?? `${run.step.charAt(0).toUpperCase()}${run.step.slice(1).replaceAll("-", " ")}`;
  if (run.gating) {
    const label = run.gateTries ? `Gate · attempt ${run.gateTries + 1}` : "Gate";
    return { label, full: label };
  }
  const label = run.gateTries && run.step === "building" ? `${step} · gate attempt ${run.gateTries + 1}` : step;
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

function shortId(id: string): string {
  return /^[0-9a-f]{8}-[0-9a-f]{4}-/i.test(id) ? id.slice(0, 8) : id;
}
