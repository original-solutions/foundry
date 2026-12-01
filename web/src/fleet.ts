import type { AnyRecord, Capabilities, FactoryStatus, HeldUp, MachineStatus, RunParts, MachineHeld, ProjectFactory, Briefs, Limits, MachineSample, SessionState, SharedSettings, Step, TerminalState, UiMessage } from "./api";
import { issueUrl, runParts } from "./factory";
import { busy, needsYou, sessionLabel, sessionGlyph, terminalLabel, terminalGlyph, urgency, type Glyph } from "./labels";

export interface FleetState {
  records: AnyRecord[];
  settings: SharedSettings;
  /** True once a full state has arrived, so a missing record means it is not there. */
  synced: boolean;
  /** Every machine the daemon serving the page hears, itself included, when its state carries it. */
  online?: string[];
  /** The last status the socket sent for each project's factory, by project id. */
  factory?: Record<string, FactoryStatus>;
  /** What each machine reports it holds, by machine id. Empty before the daemon sends it. */
  held: Record<string, MachineHeld>;
  /** What each machine's open link lets it take, by machine id. Empty before the daemon sends it. */
  capabilities: Record<string, Capabilities>;
  /** Each machine's status as the daemon says it, when its state carries them. */
  status?: Record<string, MachineStatus>;
  /** The machine that holds the coordinator role, when the daemon says. */
  acting?: string;
}

export const emptyState: FleetState = {
  records: [],
  settings: { seq: 0, machines: [], priority: [], projects: [], limits: {} },
  synced: false,
  held: {},
  capabilities: {},
};

/** A machine sample is one per owner; every other record is one per kind and body id. */
const key = (record: AnyRecord) => (record.kind === "machine_sample" ? `sample:${record.owner}` : `${record.kind}:${record.body.id}`);

/** Whether copy `next` of a record replaces copy `held`: the daemon's `Record::supersedes`, run on its cases (`supersede_cases.json`). */
export const supersedes = (next: { owner: string; version: number }, held: { owner: string; version: number }): boolean => next.owner === held.owner && next.version > held.version;

/** Folds one message from the events socket into the state. */
export function apply(state: FleetState, message: UiMessage): FleetState {
  switch (message.type) {
    case "state":
      // The daemon sends the whole state again when a project's status is no longer believed, then
      // each status still believed, so what was held is dropped here.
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
    case "settings":
      return { ...state, settings: message.settings, acting: message.acting ?? state.acting };
    case "record": {
      const next = message.record;
      const nextKey = key(next);
      const at = state.records.findIndex((r) => key(r) === nextKey);
      if (at < 0) return { ...state, records: [...state.records, next] };
      if (!supersedes(next, state.records[at])) return state;
      const records = state.records.slice();
      records[at] = next;
      return { ...state, records };
    }
    default:
      // A message type this page does not know is left out, so a newer daemon cannot break it.
      return state;
  }
}

/**
 * Whether terminal `id` is listed as running and not deleted, or `undefined` before the first
 * full state, when nothing is known yet.
 */
export function terminalRunning(state: FleetState, id: string): boolean | undefined {
  if (!state.synced) return undefined;
  return state.records.some((r) => r.kind === "terminal" && r.body.id === id && !r.deleted && r.body.state === "running");
}

export interface SessionView {
  id: string;
  model: string;
  /** What every screen calls it: its model, numbered when its workspace has another of that model. */
  name: string;
  state: SessionState;
  terminal: string;
  /** The name it was given, on any machine, else its first prompt, when this machine's daemon has its brief. */
  title?: string;
  /** The newest step of its turn. */
  now?: Step;
  /** What Claude said when its last turn ended. */
  said?: string;
}
export interface ShellView {
  id: string;
  /** "shell", numbered when its workspace has more than one. */
  name: string;
  state: TerminalState;
  exitCode: number | null;
}
export interface WorkspaceView {
  id: string;
  name: string;
  /** Null for a workspace on a commit, whose commit is its `base`. */
  branch: string | null;
  /** The branch or commit it started from. */
  base: string;
  /** Its project's name. */
  project: string;
  projectId: string;
  sessions: SessionView[];
  shells: ShellView[];
  /** The factory run it belongs to, once `withFactory` has read the believed statuses. */
  factory?: FactoryRun;
  /**
   * Its project's factory is on, but no believed status of it is here: none has arrived since the
   * fleet was last sent whole (a resend drops them all until they follow). Whether a run tends it
   * is then not known. Off, no status will follow, so it is known that none does.
   */
  statusUnknown?: true;
}
export interface MachineView {
  id: string;
  name: string;
  /** Whether the machine list holds it: only a listed machine can be renamed. */
  listed: boolean;
  /** The address the machine list holds for it; none for a machine it does not list. */
  address?: string;
  /** The limits the settings hold for it, if any. */
  limits?: Limits;
  /** Its place (from 0) in the coordinator order, for a listed machine only. */
  rank?: number;
  /** Whether it holds the coordinator role; only marked when the state said which machines are online. */
  acting?: boolean;
  status: MachineStatus;
  sample: MachineSample | null;
  workspaces: WorkspaceView[];
}

/**
 * The listed machines in the order they take the coordinator role: the ids of `priority` that
 * `listed` holds, each once, then the other listed machines by id.
 */
export function coordinatorOrder(priority: string[], listed: string[]): string[] {
  const held = new Set(listed);
  const first = priority.filter((id, i) => held.has(id) && priority.indexOf(id) === i);
  const rest = listed.filter((id) => !first.includes(id)).sort();
  return [...first, ...rest];
}

/** The machine that holds the coordinator role, for a daemon built before it said which: the first of `priority` online, else the lowest online id, else the first of `priority`. */
function actingMachine(priority: string[], online: string[]): string | undefined {
  return priority.find((id) => online.includes(id)) ?? [...online].sort()[0] ?? priority[0];
}

/**
 * The model the sidebar, the board and the machines board share. `briefs` name sessions by what
 * they were asked. A machine's status and whether it acts are the daemon's (`daemon`); for a machine
 * its statuses do not name, or from a daemon built before it sent them, a machine is online when
 * `online`, the machines the daemon hears, holds it, offline when not, and unknown without the set. Once the machine list holds a machine, a machine it does not hold (a removed one)
 * has no workspaces, so none of its workspaces, terminals or sessions show anywhere; its card
 * stays, named by id with its last sample. Its records stay in the state. While the list is empty
 * (a lone machine that has not listed itself yet) nothing is hidden. The exception is `here`, the
 * machine serving the page: its own records are always listed, under a card of its own, whatever
 * the list holds, so a removed machine's UI still reaches its own sessions.
 */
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
  // A session whose terminal was closed has ended for good: its record stays, failed, behind it.
  const closed = new Set<string>();
  // A fresh state sends records by version, so a session that just changed comes last. A
  // running terminal's record is written when it opens and again only when it exits, so its
  // version keeps the order terminals opened in across reloads.
  const opened = new Map<string, number>();
  const liveSessions: { id: string; workspace: string; model: string; state: SessionState; terminal: string; name?: string | null }[] = [];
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
        if (!r.deleted) liveSessions.push(r.body);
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
  for (const s of liveSessions) {
    if (closed.has(s.terminal)) continue;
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
    status: daemon.status?.[id] ?? (online ? (online.includes(id) ? "online" : "offline") : "unknown"),
    sample: samplesByOwner.get(id)?.body ?? null,
    workspaces: (settings.machines.length > 0 && !machineNames.has(id) && id !== here ? [] : (workspacesByOwner.get(id) ?? [])).map((w) => {
      const mine = byOpening(sessionsByWorkspace.get(w.id) ?? [], (s) => s.terminal);
      const sessionNames = numbered(mine.map((s) => s.model));
      const shells = byOpening(shellsOf.get(w.id) ?? [], (t) => t.id);
      const shellNames = numbered(shells.map(() => "shell"));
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
        })),
        shells: shells.map((t, i) => ({ ...t, name: shellNames[i] })),
      };
    }),
  }));
}

/**
 * The factory run a workspace belongs to: its id, its issue where the id names one, and where it
 * stands: held up for a person (`held`, with the daemon's `reason`), else live at `step` with the
 * gate tries closed so far (`gateTries`, when there are any): the daemon's `gate_retries_used`,
 * which counts a try that passed as well as one sent back.
 */
export interface FactoryRun {
  run: string;
  issue?: number;
  url?: string;
  held?: HeldUp["kind"];
  reason?: string;
  step?: string;
  gateTries?: number;
  /** A `building` run whose pull request waits on its gate: its status says so, or, from an older daemon that does not say, a gate workspace of it is on a machine that is not offline. */
  gating?: boolean;
  /** The pull request its session reported, when its status names it. */
  prUrl?: string;
  /**
   * The mark of a gate workspace of the run, given by its name (a status does not list its gate
   * workspaces). It places the workspace with its run, but it is not the workspace the factory
   * builds in, so nothing holds it back from an archive (`factoryLetsGo`, the archive dialog).
   */
  gate?: true;
}

/**
 * What a factory session P1 marks stuck says instead: it is quiet, for at least P1's stuck
 * threshold. A fixed text, so it reads the same on every machine and after a reload.
 */
export const QUIET = "Quiet 10+ min";

/**
 * The factory run each workspace belongs to, as the believed statuses name it: a live run's
 * workspaces, and a held-up run's. A status names only workspaces of its own project.
 */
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
      // A status does not list a run's gate workspaces; their names do (`fac/<issue>-<attempt>-g<k>`, P2's "A run").
      if (parts && !stands.held) gates.set(`${status.project}/fac/${parts.issue}-${parts.attempt}`, { ...mark, gate: true });
    }
  }
  return (workspace) => {
    const listed = named.get(`${workspace.projectId}/${workspace.id}`);
    if (listed) return listed;
    const run = GATE_NAME.exec(workspace.name)?.[1];
    return run === undefined ? undefined : gates.get(`${workspace.projectId}/${run}`);
  };
}

/** A gate workspace's name, with the build's name before its `-g<k>`. */
const GATE_NAME = /^(fac\/\d+-\d+)-g\d+$/;

/**
 * Whether a building run's status leaves unsaid whether it is at its gate: only an older daemon's
 * does. A newer one names the run's pull request (`prUrl`) from the session's report, before any
 * gate of the run starts, and from then on says whether it is at its gate.
 */
const gateUnsaid = (run: FactoryRun): boolean => run.step === "building" && !run.gating && run.prUrl === undefined;

/** Whether the factory tends a workspace: its run is live, not held up for a person, so nothing in it needs you (G14). */
export const tendedByFactory = (run: FactoryRun | undefined): boolean => run !== undefined && !run.held;

/** Whether a live run builds in a workspace: it tends it, and it is one its status lists, not a gate workspace of the run. */
export const builtByFactory = (run: FactoryRun | undefined): boolean => tendedByFactory(run) && !run?.gate;

/**
 * Whether archiving `workspace` without asking first leaves the factory alone: no live run builds
 * in it (`builtByFactory`; a run's gate workspace is the factory's to archive too, but never
 * held back, as before it carried its run's mark), and its project's factory status has arrived (no `statusUnknown`), so that is known. A live
 * run's workspace can be empty between its sessions while the factory still builds in it; a
 * held-up run's is kept only for a person to look at, and its next attempt starts a new workspace
 * from what is on `origin` (factory/runs/start.rs, `resume_from`), never from the old worktree. The
 * archive is unforced, so uncommitted or unpushed work is kept, and so is a workspace a factory
 * session still runs in, a held-up run's included (the owner answers 409 with `factory_sessions`).
 * Letting a held-up run's workspace go once its session has ended is a decision (PR #433: the
 * stuck reason lives on in the issue's comment and the run's events), not an oversight. The machine's sweep and a single Archive's no-dialog path
 * (`archivesAtOnce`) both ask here.
 */
export const factoryLetsGo = (workspace: WorkspaceView): boolean => !builtByFactory(workspace.factory) && !workspace.statusUnknown;

/**
 * Whether a terminal showing `glyph` in a workspace of factory run `run` needs you: it waits, is
 * stuck or failed, and no live run tends it. Every view that counts, sorts or raises what needs you
 * asks here, so they all agree with the board.
 */
export const needsYouIn = (glyph: Glyph, run: FactoryRun | undefined): boolean => needsYou.includes(glyph) && !tendedByFactory(run);

/**
 * The fleet with each workspace a believed status names marked with its factory run, so every
 * view that lists its terminals (`rows`) reads them the same way, and each whose project's
 * factory is on (`factories`) with no status here marked `statusUnknown`. Without statuses, the
 * fleet as is.
 */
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
  // An older daemon's building run with a gate workspace on a machine that is not offline is at its gate. A gate
  // workspace on an offline machine can be one left behind by a gate that was sent back, which waits for its machine to archive it.
  const reachable = marked.filter((m) => m.status !== "offline").flatMap((m) => m.workspaces);
  const gated = new Set(reachable.flatMap((w) => (w.factory && GATE_NAME.test(w.name) && gateUnsaid(w.factory) ? [w.factory.run] : [])));
  if (gated.size === 0) return marked;
  const atGate = (run: FactoryRun) => (gateUnsaid(run) && gated.has(run.run) ? { ...run, gating: true } : run);
  return marked.map((machine) => ({ ...machine, workspaces: machine.workspaces.map((w) => (w.factory ? { ...w, factory: atGate(w.factory) } : w)) }));
}

/** What a workspace shows as its branch: its branch, or the first 7 characters of its commit when it is on one. */
export function branchOf(workspace: { branch: string | null; base?: string }): string {
  return workspace.branch ?? (workspace.base ?? "").slice(0, 7);
}

/** Where terminal `id` sits in the fleet, with the name and state the sidebar gives it. */
export interface Located {
  machine: MachineView;
  workspace: WorkspaceView;
  /** The session it runs, when it is a session's terminal. */
  session?: string;
  name: string;
  /** A session's name, else its first prompt. */
  title?: string;
  label: string;
  /** The label uncut: all of a factory run's reason where `label` cuts it, else `label`. */
  fullLabel: string;
  glyph: Glyph;
}

export function locate(machines: MachineView[], id: string): Located | undefined {
  for (const machine of machines) {
    for (const workspace of machine.workspaces) {
      const row = rows(workspace).find((r) => r.terminal === id);
      if (row) return { machine, workspace, session: row.session, name: row.name, title: row.title, label: row.label, fullLabel: row.fullLabel, glyph: row.glyph };
    }
  }
  return undefined;
}

/** Each name as given, or with its number among its kind ("opus 1", "opus 2") when the list has more than one. */
function numbered(names: string[]): string[] {
  const seen = new Map<string, number>();
  return names.map((name) => {
    const n = (seen.get(name) ?? 0) + 1;
    seen.set(name, n);
    return names.indexOf(name) === names.lastIndexOf(name) ? name : `${name} ${n}`;
  });
}

/** One terminal of a workspace as the sidebar lists it. */
export interface Row {
  terminal: string;
  /** The session it runs, when it is a session's terminal. */
  session?: string;
  name: string;
  /** A session's name, else its first prompt, which tells two sessions of one model apart. */
  title?: string;
  /** What a session is doing, only while it is `busy`: in the middle of a turn. */
  now?: Step;
  /** What Claude said when its last turn ended, only once the session rests: idle or finished. */
  said?: string;
  label: string;
  /** The label uncut: all of a factory run's reason where `label` cuts it, else `label`. Shown on hover by `StateLabel`. */
  fullLabel: string;
  glyph: Glyph;
}

/** A session that has stopped for now or for good, so what it last said is its news. */
const rests: Glyph[] = ["ready", "done"];

/**
 * A terminal with nothing of its own to say in a factory run's workspace, so it says the run's
 * stage instead: one that has ended, and one that waits for its next prompt too: in a held-up run
 * none comes until you act, and in a live run the factory still has the session and archives its
 * workspace when the run moves on, so "Ready" must not read as done. So "Ended" never stands for a
 * run that is stuck. A terminal that works, asks or is quiet keeps its own state.
 * A failed one shows the stage too, as decided in #394; its uncut words (`fullLabel`, which a
 * screen reader, the tooltip and the jump palette's search read) still lead with its own state.
 * Whether the run is held up or live is `told`'s to read, in `rows`.
 */
const atRest = (glyph: Glyph): boolean => glyph === "done" || glyph === "failed" || glyph === "ready";

/** A workspace's terminals in sidebar order: its sessions, then its shells. */
export function rows(workspace: WorkspaceView): Row[] {
  const run = workspace.factory;
  const stage = run && runStage(run);
  /** `owned` says, for a ready terminal in a live run, what the factory does with it. */
  const told = (label: string, glyph: Glyph, owned: string): Pick<Row, "label" | "fullLabel"> => {
    if (!run || !stage || !atRest(glyph)) return { label, fullLabel: label };
    // A ready terminal in a live run leads with its own state, then says the factory has it.
    const live = glyph === "ready" && run.held === undefined;
    const fullLabel = live ? `${label} — ${stage.full}. ${owned}` : glyph === "failed" ? `${label} — ${stage.full}` : stage.full;
    return { label: stage.label, fullLabel };
  };
  return [
    ...workspace.sessions.map((s) => {
      const glyph = sessionGlyph[s.state];
      return { terminal: s.terminal, session: s.id, name: s.name, title: s.title, now: busy.includes(glyph) ? s.now : undefined, said: rests.includes(glyph) ? s.said : undefined, ...told(sessionLabelIn(s.state, workspace.factory), glyph, "The factory runs this session and archives its workspace when the run moves on."), glyph };
    }),
    ...workspace.shells.map((t) => {
      const glyph = terminalGlyph(t.state, t.exitCode);
      return { terminal: t.id, name: t.name, ...told(terminalLabel(t.state, t.exitCode), glyph, "The factory archives this workspace, and this shell with it, when the run moves on."), glyph };
    }),
  ];
}

/**
 * The longest a factory run's label gets, its reason cut at a word to fit: beside a terminal's
 * name on a sidebar row, the narrowest place a label shows. The rest shows on hover.
 */
const LABEL_ROOM = 32;

/** `text` cut to `room` characters, at a word where one ends in its second half, ending in "…". */
function cut(text: string, room: number): string {
  if (text.length <= room) return text;
  const head = text.slice(0, room - 1);
  const space = head.lastIndexOf(" ");
  return `${(space > room / 2 ? head.slice(0, space) : head).trimEnd()}…`;
}

/** A live run's steps as the daemon names them (its issue's `factory:` label, or `claimed`), in words. */
const stepWords: Record<string, string> = { "pr-open": "Ready for review" };

/**
 * Where factory run `run` stands, in the words every view shows on its workspace's terminals at
 * rest (`rows`): "Stuck · gate red: make check fails on main", "Needs info · …", "Building",
 * "Building · gate attempt 2", "Gate · attempt 2", "Ready for review". A held-up run's label carries its reason's first line, cut
 * to fit `LABEL_ROOM`; `full` has all of it. Nothing for a run whose stage is not known.
 */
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
  // The tries closed so far, passed or sent back, so a building run is on the next; past building the count says nothing.
  if (run.gating) {
    const label = run.gateTries ? `Gate · attempt ${run.gateTries + 1}` : "Gate";
    return { label, full: label };
  }
  const label = run.gateTries && run.step === "building" ? `${step} · gate attempt ${run.gateTries + 1}` : step;
  return { label, full: label };
}

/**
 * A session's label in a workspace of factory run `run`. A live run's stuck session is quiet, since
 * the factory watches it; in a held-up run, which waits on a person, it stays stuck. Every view
 * that names a session's state reads it here. It keeps P1's stuck glyph on purpose: that is P1's
 * true state, and the label says why it is not urgent. A tended run's waiting session keeps its
 * label too: the factory answers it.
 */
export function sessionLabelIn(state: SessionState, run: FactoryRun | undefined): string {
  return tendedByFactory(run) && sessionGlyph[state] === "stuck" ? QUIET : sessionLabel[state];
}

/**
 * The terminals of `workspace` that need you, most urgent first: those `needsYouIn` says do, and
 * no others. A held-up run none of whose terminals does has none; it is on the Factory view. The
 * board's needs-you lane, the tab's count and the next-up strip all go by it. A caller that holds the
 * workspace's rows already sorted (a board card's) passes them as `sorted`, so they are not sorted again.
 */
export function needingRows(workspace: WorkspaceView, sorted: Row[] = byUrgency(rows(workspace))): Row[] {
  return sorted.filter((r) => needsYouIn(r.glyph, workspace.factory));
}

/** `rows` with what needs a person first, then what is busy, then the rest; ties keep their order. */
export function byUrgency(list: Row[]): Row[] {
  return [...list].sort((a, b) => urgency.indexOf(a.glyph) - urgency.indexOf(b.glyph));
}

/** A machine id to show when settings give no name: a UUID's first block, else the id. */
function shortId(id: string): string {
  return /^[0-9a-f]{8}-[0-9a-f]{4}-/i.test(id) ? id.slice(0, 8) : id;
}
